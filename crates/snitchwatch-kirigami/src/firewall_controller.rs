//! Asynchronous Qt adapter for the desktop user's firewalld connection.

use std::{future::Future, pin::Pin, sync::OnceLock, time::Duration};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use serde::Serialize;
use tokio::runtime::{Builder, Runtime};

use crate::host_firewall::{
    self, Change, Entry, FirewallError, Operation, Preview, Scope, Snapshot,
};

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(bool, busy)]
        #[qproperty(QString, live_json, cxx_name = "liveJson")]
        #[qproperty(QString, saved_json, cxx_name = "savedJson")]
        #[qproperty(QString, live_error, cxx_name = "liveError")]
        #[qproperty(QString, saved_error, cxx_name = "savedError")]
        #[qproperty(bool, saved_stale, cxx_name = "savedStale")]
        #[qproperty(QString, preview_json, cxx_name = "previewJson")]
        #[qproperty(QString, change_message, cxx_name = "changeMessage")]
        #[qproperty(bool, change_failed, cxx_name = "changeFailed")]
        type FirewallController = super::FirewallControllerRust;

        #[qinvokable]
        fn start(self: Pin<&mut FirewallController>);

        #[qinvokable]
        fn refresh(self: Pin<&mut FirewallController>);

        #[qinvokable]
        #[cxx_name = "refreshSaved"]
        fn refresh_saved(self: Pin<&mut FirewallController>);

        #[qinvokable]
        #[cxx_name = "reviewChange"]
        fn review_change(
            self: Pin<&mut FirewallController>,
            scope: &QString,
            zone: &QString,
            operation: &QString,
            kind: &QString,
            item: &QString,
            protocol: &QString,
        );

        #[qinvokable]
        #[cxx_name = "discardPreview"]
        fn discard_preview(self: Pin<&mut FirewallController>);

        #[qinvokable]
        #[cxx_name = "applyChange"]
        fn apply_change(self: Pin<&mut FirewallController>);

        #[qsignal]
        #[cxx_name = "refreshRequested"]
        fn refresh_requested(self: Pin<&mut FirewallController>);
    }

    impl cxx_qt::Threading for FirewallController {}
}

#[derive(Default)]
pub struct FirewallControllerRust {
    busy: bool,
    live_json: QString,
    saved_json: QString,
    live_error: QString,
    saved_error: QString,
    saved_stale: bool,
    saved_revision: u64,
    preview_json: QString,
    change_message: QString,
    change_failed: bool,
    preview: Option<Preview>,
    refresh_pending: bool,
    watcher: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for FirewallControllerRust {
    fn drop(&mut self) {
        if let Some(watcher) = self.watcher.take() {
            watcher.abort();
        }
    }
}

fn runtime() -> Result<&'static Runtime, &'static str> {
    // Host firewall inspection is independent of the OpenSnitch bridge.
    static RUNTIME: OnceLock<Result<Runtime, std::io::Error>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .thread_name("host-firewall")
                .build()
        })
        .as_ref()
        .map_err(|_| "Could not start the host firewall worker.")
}

fn encode(value: &impl Serialize) -> QString {
    QString::from(serde_json::to_string(value).expect("firewall views use JSON-compatible types"))
}

impl qobject::FirewallController {
    fn start(mut self: Pin<&mut Self>) {
        if !crate::demo::enabled() && self.rust().watcher.is_none() {
            if let Ok(runtime) = runtime() {
                let thread = self.qt_thread();
                let watcher = runtime.spawn(async move {
                    loop {
                        let result = host_firewall::watch_changes(|| {
                            let _ = thread.queue(|object| object.firewalld_changed());
                        })
                        .await;
                        if result.is_err()
                            && thread.queue(|object| object.firewalld_changed()).is_err()
                        {
                            break;
                        }
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                });
                self.as_mut().rust_mut().watcher = Some(watcher);
            }
        }
        self.refresh();
    }

    fn refresh(mut self: Pin<&mut Self>) {
        if *self.busy() {
            self.as_mut().rust_mut().refresh_pending = true;
            return;
        }
        self.as_mut().clear_preview_for_refresh();
        if crate::demo::enabled() {
            self.set_live_error(QString::from("Host firewall is unavailable in demo mode."));
            return;
        }
        self.run(host_firewall::snapshot(Scope::Live), |object, result| {
            object.show_snapshot(Scope::Live, result);
        });
    }

    // Firewalld can require administrative authorization even for Saved reads.
    fn refresh_saved(mut self: Pin<&mut Self>) {
        if *self.busy() {
            return;
        }
        self.as_mut().clear_preview_for_refresh();
        if crate::demo::enabled() {
            self.set_saved_error(QString::from("Host firewall is unavailable in demo mode."));
            return;
        }
        // Keep the old snapshot stale until a read succeeds. Notifications that
        // arrive during the read can invalidate its result as well.
        let revision = self.rust().saved_revision;
        self.run(
            host_firewall::snapshot(Scope::Saved),
            move |mut object, result| {
                let loaded = result.is_ok();
                object.as_mut().show_snapshot(Scope::Saved, result);
                if loaded {
                    let stale = object.rust().saved_revision != revision;
                    object.set_saved_stale(stale);
                }
            },
        );
    }

    fn mark_saved_stale(mut self: Pin<&mut Self>) {
        let revision = self.rust().saved_revision.wrapping_add(1);
        self.as_mut().rust_mut().saved_revision = revision;
        self.set_saved_stale(true);
    }

    fn firewalld_changed(mut self: Pin<&mut Self>) {
        self.as_mut().mark_saved_stale();
        self.refresh_requested();
    }

    fn clear_preview_for_refresh(mut self: Pin<&mut Self>) {
        if self.as_mut().clear_preview().is_some() {
            self.show_change(
                "Firewall data refreshed. Review the change again before applying.",
                true,
            );
        }
    }

    fn review_change(
        mut self: Pin<&mut Self>,
        scope: &QString,
        zone: &QString,
        operation: &QString,
        kind: &QString,
        item: &QString,
        protocol: &QString,
    ) {
        if *self.busy() || crate::demo::enabled() {
            return;
        }
        self.as_mut().clear_preview();
        self.as_mut().show_change("", false);
        let Some(change) = parse_change(
            &scope.to_string(),
            zone.to_string(),
            &operation.to_string(),
            &kind.to_string(),
            item.to_string(),
            &protocol.to_string(),
        ) else {
            self.show_change(
                "Choose Live or Saved, a zone, and one service or TCP/UDP port.",
                true,
            );
            return;
        };
        let reviewable = match change.scope {
            Scope::Live => self.live_error().is_empty() && !self.live_json().is_empty(),
            Scope::Saved => {
                !*self.saved_stale()
                    && self.saved_error().is_empty()
                    && !self.saved_json().is_empty()
            }
        };
        if !reviewable {
            self.show_change(
                "Refresh the selected configuration before reviewing a change.",
                true,
            );
            return;
        }
        self.run(
            async move { host_firewall::preview(change).await },
            |mut object, result| match result {
                Ok(preview) => {
                    let json = encode(&preview);
                    object.as_mut().rust_mut().preview = Some(preview);
                    object.set_preview_json(json);
                }
                Err(error) => object.show_change(&error.to_string(), true),
            },
        );
    }

    fn discard_preview(mut self: Pin<&mut Self>) {
        if !*self.busy() {
            self.as_mut().clear_preview();
            self.show_change("", false);
        }
    }

    fn apply_change(mut self: Pin<&mut Self>) {
        if *self.busy() || crate::demo::enabled() {
            return;
        }
        let Some(preview) = self.as_mut().clear_preview() else {
            return;
        };
        self.as_mut().show_change("", false);
        self.run(
            async move { host_firewall::apply(preview).await },
            |mut object, result| {
                match result {
                    Ok(()) => object
                        .as_mut()
                        .show_change("Change verified in firewalld.", false),
                    Err(error) => object.as_mut().show_change(&error.to_string(), true),
                }
                object.as_mut().mark_saved_stale();
                object.rust_mut().refresh_pending = true;
            },
        );
    }

    fn clear_preview(mut self: Pin<&mut Self>) -> Option<Preview> {
        let preview = self.as_mut().rust_mut().preview.take();
        self.set_preview_json(QString::default());
        preview
    }

    fn show_snapshot(self: Pin<&mut Self>, scope: Scope, result: Result<Snapshot, FirewallError>) {
        let mut object = self;
        let error = match result {
            Ok(snapshot) => {
                let json = encode(&snapshot);
                match scope {
                    Scope::Live => object.as_mut().set_live_json(json),
                    Scope::Saved => object.as_mut().set_saved_json(json),
                }
                QString::default()
            }
            Err(error) => QString::from(error.to_string().as_str()),
        };
        match scope {
            Scope::Live => object.set_live_error(error),
            Scope::Saved => object.set_saved_error(error),
        }
    }

    fn show_change(mut self: Pin<&mut Self>, message: &str, failed: bool) {
        self.as_mut().set_change_failed(failed);
        self.set_change_message(QString::from(message));
    }

    fn run<T: Send + 'static>(
        mut self: Pin<&mut Self>,
        task: impl Future<Output = T> + Send + 'static,
        complete: impl FnOnce(Pin<&mut Self>, T) + Send + 'static,
    ) {
        let runtime = match runtime() {
            Ok(runtime) => runtime,
            Err(error) => {
                self.as_mut().set_live_error(QString::from(error));
                self.as_mut().set_saved_error(QString::from(error));
                self.show_change(error, true);
                return;
            }
        };
        self.as_mut().set_busy(true);
        let thread = self.qt_thread();
        runtime.spawn(async move {
            let result = task.await;
            let _ = thread.queue(move |mut object| {
                complete(object.as_mut(), result);
                let refresh_pending =
                    std::mem::take(&mut object.as_mut().rust_mut().refresh_pending);
                object.as_mut().set_busy(false);
                if refresh_pending {
                    object.refresh();
                }
            });
        });
    }
}

fn parse_change(
    scope: &str,
    zone: String,
    operation: &str,
    kind: &str,
    item: String,
    protocol: &str,
) -> Option<Change> {
    let scope = match scope {
        "live" => Scope::Live,
        "saved" => Scope::Saved,
        _ => return None,
    };
    let operation = match operation {
        "add" => Operation::Add,
        "remove" => Operation::Remove,
        _ => return None,
    };
    let item = item.trim();
    if zone.is_empty() || item.is_empty() {
        return None;
    }
    let entry = match kind {
        "service" => Entry::Service(item.to_owned()),
        "port" if matches!(protocol, "tcp" | "udp") => Entry::Port {
            port: item.to_owned(),
            protocol: protocol.to_owned(),
        },
        _ => return None,
    };
    Some(Change {
        scope,
        zone,
        operation,
        entry,
    })
}
