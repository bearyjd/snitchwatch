//! [`Notice`] on a private D-Bus bus (its own `dbus-daemon`, socket under
//! the worktree's `target/t`): a fake notification server, our listener,
//! and another client that tries to click for us; one test also puts
//! `xdg-dbus-proxy` in between, as the Flatpak does. When `dbus-daemon` or
//! `xdg-dbus-proxy` isn't installed these are skipped, loudly, except on CI
//! (the `CI` variable is set), where they fail; the unit tests of
//! [`classify`] run everywhere.

use super::*;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const KEYS: [&str; 3] = ["allow-once", "deny", "review"];
const ACTIONS: [(&str, &str); 2] = [("allow-once", "Allow once"), ("deny", "Deny")];

/// A `dbus-daemon` of our own, killed on drop.
pub(crate) struct PrivateBus {
    daemon: Child,
    address: String,
    _dir: tempfile::TempDir,
}

impl PrivateBus {
    /// `None` (skip) when `dbus-daemon` isn't installed, except on CI.
    pub(crate) fn start() -> Option<Self> {
        let Some(daemon_bin) = ["/usr/bin/dbus-daemon", "/bin/dbus-daemon"]
            .into_iter()
            .find(|path| std::path::Path::new(path).is_file())
        else {
            assert!(
                std::env::var_os("CI").is_none(),
                "no dbus-daemon on CI: the private-bus tests of notification signals must run"
            );
            eprintln!("SKIPPED: no dbus-daemon, so no private-bus test of notification signals");
            return None;
        };
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/t");
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::Builder::new()
            .prefix("bus")
            .tempdir_in(base.canonicalize().unwrap())
            .unwrap();
        let socket = dir.path().join("bus");
        let config = dir.path().join("bus.conf");
        std::fs::write(
            &config,
            format!(
                "<busconfig>\n  <type>session</type>\n  <listen>unix:path={}</listen>\n  \
                 <auth>EXTERNAL</auth>\n  <policy context=\"default\">\n    \
                 <allow send_destination=\"*\" eavesdrop=\"true\"/>\n    \
                 <allow eavesdrop=\"true\"/>\n    <allow own=\"*\"/>\n  </policy>\n</busconfig>\n",
                socket.display()
            ),
        )
        .unwrap();
        // To a file, not a pipe nobody reads, so a chatty daemon never blocks.
        let log = dir.path().join("stderr");
        let mut daemon = Command::new(daemon_bin)
            .arg(format!("--config-file={}", config.display()))
            .arg("--nofork")
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        // The socket file appears at bind, before the daemon listens: wait
        // until it takes a connection, or a loaded machine sees "refused"
        // (#110).
        let deadline = Instant::now() + Duration::from_secs(10);
        while std::os::unix::net::UnixStream::connect(&socket).is_err() {
            let exited = daemon.try_wait().unwrap();
            if exited.is_some() || Instant::now() >= deadline {
                let _ = daemon.kill();
                let _ = daemon.wait();
                panic!(
                    "dbus-daemon didn't start ({exited:?}): {}",
                    std::fs::read_to_string(&log).unwrap_or_default()
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Some(Self {
            daemon,
            address: format!("unix:path={}", socket.display()),
            _dir: dir,
        })
    }

    /// The bus' address, for code that connects itself
    /// (`crate::single_instance`'s tests).
    pub(crate) fn address(&self) -> &str {
        &self.address
    }

    pub(crate) async fn connect(&self) -> Connection {
        zbus::connection::Builder::address(self.address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap()
    }

    /// A fake notification server. It takes the name with zbus' default
    /// flags, so a later one replaces it.
    pub(crate) async fn notification_server(&self) -> Connection {
        self.serve(FakeServer::default()).await
    }

    /// A fake notification server that never answers `CloseNotification`,
    /// and how many of those it has received.
    pub(crate) async fn notification_server_stuck_on_close(&self) -> (Connection, Arc<AtomicU32>) {
        let close_calls = Arc::new(AtomicU32::new(0));
        let server = self
            .serve(FakeServer {
                stuck_on_close: true,
                close_calls: close_calls.clone(),
                ..FakeServer::default()
            })
            .await;
        (server, close_calls)
    }

    async fn serve(&self, server: FakeServer) -> Connection {
        zbus::connection::Builder::address(self.address.as_str())
            .unwrap()
            .name(SERVER)
            .unwrap()
            .serve_at(PATH, server)
            .unwrap()
            .build()
            .await
            .unwrap()
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// `xdg-dbus-proxy` in front of a [`PrivateBus`], filtering as `flatpak run`
/// does for an app with `--talk-name=org.freedesktop.Notifications`: the
/// way the Flatpak GUI reaches the notification server. Killed on drop.
pub(crate) struct FlatpakProxy {
    proxy: Child,
    address: String,
    _dir: tempfile::TempDir,
}

impl FlatpakProxy {
    /// `None` (skip) when `xdg-dbus-proxy` isn't installed, except on CI
    /// (the `CI` variable is set), where it fails, as [`PrivateBus::start`].
    pub(crate) fn start(bus: &PrivateBus) -> Option<Self> {
        let Some(proxy_bin) = ["/usr/bin/xdg-dbus-proxy", "/bin/xdg-dbus-proxy"]
            .into_iter()
            .find(|path| std::path::Path::new(path).is_file())
        else {
            assert!(
                std::env::var_os("CI").is_none(),
                "no xdg-dbus-proxy on CI: the test through the Flatpak's filter must run"
            );
            eprintln!("SKIPPED: no xdg-dbus-proxy, so no test through the Flatpak's filter");
            return None;
        };
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/t");
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::Builder::new()
            .prefix("proxy")
            .tempdir_in(base.canonicalize().unwrap())
            .unwrap();
        let socket = dir.path().join("bus");
        let log = dir.path().join("log");
        let mut proxy = Command::new(proxy_bin)
            .arg(&bus.address)
            .arg(&socket)
            .args([
                "--filter",
                "--talk=org.freedesktop.Notifications",
                "--talk=org.kde.StatusNotifierWatcher",
                "--own=org.snitchwatch.Snitchwatch.*",
            ])
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !socket.exists() {
            let exited = proxy.try_wait().unwrap();
            if exited.is_some() || Instant::now() >= deadline {
                let _ = proxy.kill();
                let _ = proxy.wait();
                panic!(
                    "xdg-dbus-proxy didn't start ({exited:?}): {}",
                    std::fs::read_to_string(&log).unwrap_or_default()
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Some(Self {
            proxy,
            address: format!("unix:path={}", socket.display()),
            _dir: dir,
        })
    }

    /// A client connection through the proxy, as the sandboxed GUI has.
    pub(crate) async fn connect(&self) -> Connection {
        zbus::connection::Builder::address(self.address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap()
    }
}

impl Drop for FlatpakProxy {
    fn drop(&mut self) {
        let _ = self.proxy.kill();
        let _ = self.proxy.wait();
    }
}

/// Answers `Notify` with id 7, counts the calls and closes it gets, and
/// keeps the last call's app name, hints and timeout.
#[derive(Default)]
struct FakeServer {
    notified: u32,
    closed: Vec<u32>,
    last: Option<Notified>,
    /// Never answer `CloseNotification` (it then holds the interface).
    stuck_on_close: bool,
    /// Counts `CloseNotification` calls received, readable without the
    /// interface (which a stuck close holds).
    close_calls: Arc<AtomicU32>,
}

/// What one `Notify` carried besides its text and actions.
#[derive(Debug, Clone)]
pub(crate) struct Notified {
    pub(crate) app_name: String,
    pub(crate) hints: HashMap<String, zbus::zvariant::OwnedValue>,
    pub(crate) expire_timeout: i32,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl FakeServer {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &mut self,
        app_name: String,
        _replaces_id: u32,
        _app_icon: String,
        _summary: String,
        _body: String,
        _actions: Vec<String>,
        hints: HashMap<String, zbus::zvariant::OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        self.notified += 1;
        self.last = Some(Notified {
            app_name,
            hints,
            expire_timeout,
        });
        7
    }

    async fn close_notification(&mut self, id: u32) {
        self.closed.push(id);
        self.close_calls.fetch_add(1, Ordering::SeqCst);
        if self.stuck_on_close {
            std::future::pending::<()>().await;
        }
    }
}

/// How many `Notify` calls fake `server` has answered.
pub(crate) async fn notified(server: &Connection) -> u32 {
    let fake = server
        .object_server()
        .interface::<_, FakeServer>(PATH)
        .await
        .unwrap();
    let count = fake.get().await.notified;
    count
}

/// The ids fake `server` was asked to close.
pub(crate) async fn closed(server: &Connection) -> Vec<u32> {
    let fake = server
        .object_server()
        .interface::<_, FakeServer>(PATH)
        .await
        .unwrap();
    let ids = fake.get().await.closed.clone();
    ids
}

/// What the last `Notify` fake `server` answered carried.
pub(crate) async fn last_notified(server: &Connection) -> Option<Notified> {
    let fake = server
        .object_server()
        .interface::<_, FakeServer>(PATH)
        .await
        .unwrap();
    let last = fake.get().await.last.clone();
    last
}

/// The server closes notification 7, for `reason`, broadcast as Plasma does.
pub(crate) async fn server_closes(server: &Connection, reason: u32) {
    server
        .emit_signal(
            None::<BusName<'_>>,
            PATH,
            INTERFACE,
            "NotificationClosed",
            &(7u32, reason),
        )
        .await
        .unwrap();
}

/// The server's click on notification 7's `key`, broadcast as Plasma does.
pub(crate) async fn server_clicks(server: &Connection, key: &str) {
    action(server, None, key).await;
}

async fn action(from: &Connection, to: Option<&UniqueName<'_>>, key: &str) {
    let to = to.map(|name| BusName::from(name.to_owned()));
    from.emit_signal(to, PATH, INTERFACE, "ActionInvoked", &(7u32, key))
        .await
        .unwrap();
}

/// Returns once the bus has routed everything `conn` sent before: the bus
/// handles one connection's messages in order, so it answers this call
/// only after it has passed on the earlier signals.
async fn routed(conn: &Connection) {
    zbus::fdo::DBusProxy::new(conn)
        .await
        .unwrap()
        .get_id()
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_notification_servers_click_counts() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let server = bus.notification_server().await;
    let listener = bus.connect().await;
    let attacker = bus.connect().await;

    let mut notice = Notice::show(&listener, "summary", "body", &ACTIONS)
        .await
        .unwrap();
    let us = listener.unique_name().unwrap().to_owned();
    // Another client clicks for us: broadcast, then sent to us directly.
    action(&attacker, None, "allow-once").await;
    action(&attacker, Some(&us), "allow-once").await;
    // Those reach us first, so a filter that let them through would fail.
    routed(&attacker).await;
    // The server, with a key that isn't ours, then with ours, sent to us
    // the way a server answering the `Notify` caller does.
    action(&server, Some(&us), "default").await;
    action(&server, Some(&us), "deny").await;
    let end = tokio::time::timeout(
        Duration::from_secs(5),
        notice.wait(&KEYS, std::future::pending()),
    )
    .await
    .expect("the server's targeted click never arrived");
    assert_eq!(end, WaitEnd::Action("deny"));

    // A server that broadcasts its signals is heard too.
    let mut notice = Notice::show(&listener, "summary", "body", &ACTIONS)
        .await
        .unwrap();
    action(&attacker, None, "deny").await;
    routed(&attacker).await;
    action(&server, None, "allow-once").await;
    let end = tokio::time::timeout(
        Duration::from_secs(5),
        notice.wait(&KEYS, std::future::pending()),
    )
    .await
    .expect("the server's broadcast click never arrived");
    assert_eq!(end, WaitEnd::Action("allow-once"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_goes_away_voids_the_notice() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let server = bus.notification_server().await;
    let listener = bus.connect().await;
    let mut notice = Notice::show(&listener, "summary", "body", &ACTIONS)
        .await
        .unwrap();
    server.release_name(SERVER).await.unwrap();

    let end = tokio::time::timeout(
        Duration::from_secs(5),
        notice.wait(&KEYS, std::future::pending()),
    )
    .await
    .expect("the owner change never arrived");
    assert_eq!(end, WaitEnd::ServerChanged);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_ends_the_wait() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let _server = bus.notification_server().await;
    let listener = bus.connect().await;
    let mut notice = Notice::show(&listener, "summary", "body", &ACTIONS)
        .await
        .unwrap();
    assert_eq!(notice.wait(&KEYS, async {}).await, WaitEnd::Stopped);
    notice.close().await;
}

/// The server is started on demand: it takes the name after `show` began
/// hearing owner changes, so that change (`""` to the server) is already
/// queued when `wait` starts. It isn't the server we showed on going away,
/// so the server's click still counts.
#[tokio::test(flavor = "multi_thread")]
async fn an_on_demand_servers_click_counts() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let listener = bus.connect().await;
    let dbus = DBusProxy::new(&listener).await.unwrap();
    let owner_changes = hear_owner_changes(&dbus).await.unwrap();
    let server = bus.notification_server().await;
    let mut notice =
        Notice::show_heard(&listener, &dbus, owner_changes, "s", "b", &ACTIONS, || true)
            .await
            .unwrap()
            .unwrap();
    let us = listener.unique_name().unwrap().to_owned();
    action(&server, Some(&us), "allow-once").await;
    let end = tokio::time::timeout(
        Duration::from_secs(5),
        notice.wait(&KEYS, std::future::pending()),
    )
    .await
    .expect("the on-demand server's click never arrived");
    assert_eq!(end, WaitEnd::Action("allow-once"));
}

/// After that first owner change, another server taking the name over
/// from ours does void the notice: neither server's click counts after it,
/// and the notice is closed on the server that showed it, not the new one
/// (whose notification 7 is somebody else's).
#[tokio::test(flavor = "multi_thread")]
async fn a_later_takeover_voids_an_on_demand_notice() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let listener = bus.connect().await;
    let dbus = DBusProxy::new(&listener).await.unwrap();
    let owner_changes = hear_owner_changes(&dbus).await.unwrap();
    let ours = bus.notification_server().await;
    let mut notice =
        Notice::show_heard(&listener, &dbus, owner_changes, "s", "b", &ACTIONS, || true)
            .await
            .unwrap()
            .unwrap();
    let newer = bus.notification_server().await;
    let us = listener.unique_name().unwrap().to_owned();
    action(&ours, Some(&us), "allow-once").await;
    action(&newer, Some(&us), "allow-once").await;
    // Both clicks are on their way, queued behind the takeover.
    routed(&ours).await;
    routed(&newer).await;
    let end = tokio::time::timeout(
        Duration::from_secs(5),
        notice.wait(&KEYS, std::future::pending()),
    )
    .await
    .expect("the takeover never arrived");
    assert_eq!(end, WaitEnd::ServerChanged);

    notice.close().await;
    assert_eq!(closed(&ours).await, [7]);
    assert_eq!(closed(&newer).await, Vec::<u32>::new());
}

/// Plasma (6.4 and later, checked against 6.7.4's `Server::invokeAction`)
/// answers a click with three broadcast signals: `ActivationToken`, then
/// `ActionInvoked`, then, for a notice that isn't resident,
/// `NotificationClosed(id, 3)`. Through the Flatpak's filtering proxy
/// (r11: `--talk-name=org.freedesktop.Notifications`), the click counts.
#[tokio::test(flavor = "multi_thread")]
async fn plasmas_click_counts_through_the_flatpak_proxy() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let server = bus.notification_server().await;
    let Some(proxy) = FlatpakProxy::start(&bus) else {
        return;
    };
    let listener = proxy.connect().await;
    let mut notice = Notice::show(&listener, "summary", "body", &ACTIONS)
        .await
        .unwrap();
    server
        .emit_signal(
            None::<BusName<'_>>,
            PATH,
            INTERFACE,
            "ActivationToken",
            &(7u32, "token"),
        )
        .await
        .unwrap();
    server_clicks(&server, "allow-once").await;
    server_closes(&server, 3).await;
    let end = tokio::time::timeout(
        Duration::from_secs(5),
        notice.wait(&KEYS, std::future::pending()),
    )
    .await
    .expect("Plasma's click never arrived through the proxy");
    assert_eq!(end, WaitEnd::Action("allow-once"));
}

/// A notice that expired is still answerable: a server can keep it (in a
/// history) and send its click later. Plasma 6.3 and older, and dunst,
/// say `NotificationClosed(id, 1)` when the popup times out.
#[tokio::test(flavor = "multi_thread")]
async fn a_click_after_the_notice_expired_still_counts() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let server = bus.notification_server().await;
    let listener = bus.connect().await;
    let mut notice = Notice::show(&listener, "summary", "body", &ACTIONS)
        .await
        .unwrap();
    server_closes(&server, EXPIRED).await;
    routed(&server).await;
    server_clicks(&server, "allow-once").await;
    let end = tokio::time::timeout(
        Duration::from_secs(5),
        notice.wait(&KEYS, std::future::pending()),
    )
    .await
    .expect("the click after expiry never counted");
    assert_eq!(end, WaitEnd::Action("allow-once"));
}

/// The user dismissing the notice, or any close but expiry, ends the wait:
/// a click queued behind it doesn't count.
#[tokio::test(flavor = "multi_thread")]
async fn a_dismissed_notice_ends_the_wait() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let server = bus.notification_server().await;
    let listener = bus.connect().await;
    for reason in [2, 3, 4] {
        let mut notice = Notice::show(&listener, "summary", "body", &ACTIONS)
            .await
            .unwrap();
        server_closes(&server, reason).await;
        server_clicks(&server, "allow-once").await;
        routed(&server).await;
        let end = tokio::time::timeout(
            Duration::from_secs(5),
            notice.wait(&KEYS, std::future::pending()),
        )
        .await
        .expect("the close never arrived");
        assert_eq!(end, WaitEnd::Closed(reason));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notification_can_be_deferred_at_the_final_send_gate() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let server = bus.notification_server().await;
    let listener = bus.connect().await;
    let deferred = Notice::show_if(&listener, "summary", "body", &ACTIONS, || false)
        .await
        .unwrap();
    assert!(deferred.is_none());
    assert_eq!(notified(&server).await, 0);

    let allowed = Notice::show_if(&listener, "summary", "body", &ACTIONS, || true)
        .await
        .unwrap();
    assert!(allowed.is_some());
    assert_eq!(notified(&server).await, 1);
}

/// `Notify` names the app, asks the server to keep the notice (resident),
/// names its desktop entry, and leaves the timeout to the server.
#[tokio::test(flavor = "multi_thread")]
async fn notify_carries_the_resident_and_desktop_entry_hints() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let server = bus.notification_server().await;
    let listener = bus.connect().await;
    let _notice = Notice::show(&listener, "summary", "body", &ACTIONS)
        .await
        .unwrap();
    let notified = last_notified(&server).await.expect("Notify was called");
    assert_eq!(notified.app_name, "Snitchwatch");
    assert_eq!(notified.expire_timeout, -1);
    assert!(
        bool::try_from(&notified.hints["resident"]).unwrap(),
        "{notified:?}"
    );
    assert_eq!(
        <&str>::try_from(&notified.hints["desktop-entry"]).unwrap(),
        "org.snitchwatch.Snitchwatch"
    );
    assert_eq!(notified.hints.len(), 2, "{notified:?}");
}

/// #116 L3: a notice still shown when the GUI quits is closed on its server;
/// one already closed (by its caller or by the server) isn't closed twice.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_closes_the_notices_still_open_and_only_those() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let server = bus.notification_server().await;
    let listener = bus.connect().await;
    let still_open = Notice::show(&listener, "s", "b", &ACTIONS).await.unwrap();
    let closed_by_us = Notice::show(&listener, "s", "b", &ACTIONS).await.unwrap();
    closed_by_us.close().await;
    assert_eq!(closed(&server).await, [7], "its own close");

    super::close_open_where(|conn| same_connection(conn, &listener)).await;
    assert_eq!(closed(&server).await, [7, 7], "one more close, not two");
    drop(still_open);

    super::close_open_where(|conn| same_connection(conn, &listener)).await;
    assert_eq!(closed(&server).await, [7, 7], "nothing left to close");
}

/// #116 L3: a notice the server itself closed (dismissed) is no longer on
/// the server, so shutdown doesn't close it again.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_leaves_a_notice_the_server_already_closed() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let server = bus.notification_server().await;
    let listener = bus.connect().await;
    let mut notice = Notice::show(&listener, "s", "b", &ACTIONS).await.unwrap();
    server_closes(&server, 2).await;
    routed(&server).await;
    let end = tokio::time::timeout(
        Duration::from_secs(5),
        notice.wait(&KEYS, std::future::pending()),
    )
    .await
    .expect("the close never arrived");
    assert_eq!(end, WaitEnd::Closed(2));

    super::close_open_where(|conn| same_connection(conn, &listener)).await;
    assert!(closed(&server).await.is_empty(), "closed a second time");
}
