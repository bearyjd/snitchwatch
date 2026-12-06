//! Typed client for the host firewalld service. Authorization stays with firewalld.

use std::collections::HashMap;
use std::fmt;
use std::time::Duration;

use futures_util::{stream, StreamExt, TryStreamExt};
use serde::Serialize;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};
use zbus::{Connection, Proxy};

const BUS_NAME: &str = "org.fedoraproject.FirewallD1";
const ROOT: &str = "/org/fedoraproject/FirewallD1";
const CONFIG_PATH: &str = "/org/fedoraproject/FirewallD1/config";
const ZONE: &str = "org.fedoraproject.FirewallD1.zone";
const POLICY: &str = "org.fedoraproject.FirewallD1.policy";
const CONFIG: &str = "org.fedoraproject.FirewallD1.config";
const CONFIG_ZONE: &str = "org.fedoraproject.FirewallD1.config.zone";
const CONFIG_SERVICE: &str = "org.fedoraproject.FirewallD1.config.service";
const CONFIG_POLICY: &str = "org.fedoraproject.FirewallD1.config.policy";

type Settings = HashMap<String, OwnedValue>;
type ActiveBindings = HashMap<String, HashMap<String, Vec<String>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    Live,
    Saved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Operation {
    Add,
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Entry {
    Service(String),
    Port { port: String, protocol: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Change {
    pub(crate) scope: Scope,
    pub(crate) zone: String,
    pub(crate) operation: Operation,
    pub(crate) entry: Entry,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Port {
    pub(crate) port: String,
    pub(crate) protocol: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ForwardPort {
    pub(crate) port: String,
    pub(crate) protocol: String,
    pub(crate) to_port: String,
    pub(crate) to_addr: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Zone {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) target: String,
    pub(crate) active: bool,
    pub(crate) masquerade: bool,
    pub(crate) forward: bool,
    pub(crate) interfaces: Vec<String>,
    pub(crate) sources: Vec<String>,
    pub(crate) services: Vec<String>,
    pub(crate) rich_rules: Vec<String>,
    pub(crate) ports: Vec<Port>,
    pub(crate) forward_ports: Vec<ForwardPort>,
    pub(crate) protocols: Vec<String>,
    pub(crate) source_ports: Vec<Port>,
    pub(crate) icmp_blocks: Vec<String>,
    pub(crate) icmp_block_inversion: bool,
    pub(crate) ingress_priority: i32,
    pub(crate) egress_priority: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Service {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) ports: Vec<Port>,
    pub(crate) short: String,
    pub(crate) protocols: Vec<String>,
    pub(crate) source_ports: Vec<Port>,
    pub(crate) includes: Vec<String>,
    pub(crate) destination: HashMap<String, String>,
    pub(crate) helpers: Vec<String>,
    pub(crate) modules: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Policy {
    pub(crate) name: String,
    pub(crate) target: String,
    pub(crate) description: String,
    pub(crate) active: bool,
    pub(crate) ingress_zones: Vec<String>,
    pub(crate) egress_zones: Vec<String>,
    pub(crate) services: Vec<String>,
    pub(crate) rich_rules: Vec<String>,
    pub(crate) ports: Vec<Port>,
    pub(crate) priority: i32,
    pub(crate) forward_ports: Vec<ForwardPort>,
    pub(crate) masquerade: bool,
    pub(crate) disabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Snapshot {
    pub(crate) scope: Scope,
    pub(crate) default_zone: String,
    pub(crate) zones: Vec<Zone>,
    pub(crate) services: Vec<Service>,
    pub(crate) policies: Vec<Policy>,
    pub(crate) policy_available: bool,
    pub(crate) policy_activity_available: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Preview {
    pub(crate) change: Change,
    pub(crate) zone: Zone,
    pub(crate) default_zone: String,
    pub(crate) service: Option<Service>,
    #[serde(skip)]
    owner: String,
    #[serde(skip)]
    saved_path: Option<OwnedObjectPath>,
    pub(crate) live_bindings: Option<HashMap<String, Vec<String>>>,
}

#[derive(Debug)]
pub(crate) enum FirewallError {
    Unavailable(String),
    Denied(String),
    Invalid(&'static str),
    Stale,
    Dbus(zbus::Error),
    Setting {
        key: &'static str,
        source: zbus::zvariant::Error,
    },
    Unverified(Box<Self>),
}

impl fmt::Display for FirewallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(error) => write!(f, "Host firewalld is unavailable ({error})"),
            Self::Denied(error) => write!(f, "Firewalld authorization was denied ({error})"),
            Self::Invalid(reason) => f.write_str(reason),
            Self::Stale => {
                f.write_str("Firewall settings changed. Refresh and preview the edit again.")
            }
            Self::Dbus(error) => write!(f, "Firewalld request failed ({error})"),
            Self::Setting { key, source } => {
                write!(f, "Firewalld returned an invalid {key} value ({source})")
            }
            Self::Unverified(error) => write!(
                f,
                "The firewall edit could not be verified. Refresh before retrying. {error}"
            ),
        }
    }
}

impl std::error::Error for FirewallError {}

impl From<zbus::Error> for FirewallError {
    fn from(error: zbus::Error) -> Self {
        match &error {
            zbus::Error::MethodError(name, _, _) => match name.as_str() {
                "org.freedesktop.DBus.Error.ServiceUnknown"
                | "org.freedesktop.DBus.Error.NameHasNoOwner" => {
                    Self::Unavailable(error.to_string())
                }
                "org.freedesktop.DBus.Error.AccessDenied"
                | "org.freedesktop.DBus.Error.AuthFailed"
                | "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired"
                | "org.fedoraproject.FirewallD1.NotAuthorizedException" => {
                    Self::Denied(error.to_string())
                }
                _ => Self::Dbus(error),
            },
            _ => Self::Dbus(error),
        }
    }
}

async fn system_bus() -> Result<Connection, FirewallError> {
    // Firewalld can wait up to 60 seconds for interactive polkit authorization.
    zbus::connection::Builder::system()
        .map_err(|error| FirewallError::Unavailable(error.to_string()))?
        .method_timeout(Duration::from_secs(65))
        .build()
        .await
        .map_err(|error| FirewallError::Unavailable(error.to_string()))
}

struct Firewalld {
    connection: Connection,
    owner: String,
}

impl Firewalld {
    async fn connect() -> Result<Self, FirewallError> {
        let connection = system_bus().await?;
        let owner = zbus::fdo::DBusProxy::new(&connection)
            .await?
            .get_name_owner(
                zbus::names::BusName::from_static_str(BUS_NAME).map_err(zbus::Error::from)?,
            )
            .await
            .map_err(|error| match error {
                zbus::fdo::Error::NameHasNoOwner(_) | zbus::fdo::Error::ServiceUnknown(_) => {
                    FirewallError::Unavailable(error.to_string())
                }
                zbus::fdo::Error::AccessDenied(_) => FirewallError::Denied(error.to_string()),
                _ => FirewallError::from(zbus::Error::from(error)),
            })?;
        Ok(Self {
            connection,
            owner: owner.to_string(),
        })
    }

    async fn proxy<'a>(
        &'a self,
        path: &'a str,
        interface: &'static str,
    ) -> Result<Proxy<'a>, FirewallError> {
        // Pin every call, including the write, to the daemon instance we inspected.
        Ok(zbus::proxy::Builder::new(&self.connection)
            .destination(self.owner.as_str())?
            .path(path)?
            .interface(interface)?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await?)
    }

    async fn current_default_zone(&self) -> Result<String, FirewallError> {
        Ok(self
            .proxy(ROOT, BUS_NAME)
            .await?
            .call("getDefaultZone", &())
            .await?)
    }

    async fn active_zones(&self) -> Result<ActiveBindings, FirewallError> {
        Ok(self
            .proxy(ROOT, ZONE)
            .await?
            .call("getActiveZones", &())
            .await?)
    }

    async fn configured_path(
        &self,
        method: &'static str,
        name: &str,
    ) -> Result<OwnedObjectPath, FirewallError> {
        Ok(self
            .proxy(CONFIG_PATH, CONFIG)
            .await?
            .call(method, &(name,))
            .await?)
    }

    async fn zone(
        &self,
        scope: Scope,
        name: String,
        active_bindings: Option<&HashMap<String, Vec<String>>>,
        saved_path: Option<&OwnedObjectPath>,
    ) -> Result<Zone, FirewallError> {
        let mut values: Settings = match scope {
            Scope::Live => {
                self.proxy(ROOT, ZONE)
                    .await?
                    .call("getZoneSettings2", &(name.as_str(),))
                    .await?
            }
            Scope::Saved => {
                let path = saved_path.expect("saved zone has a configuration object path");
                self.proxy(path.as_str(), CONFIG_ZONE)
                    .await?
                    .call("getSettings2", &())
                    .await?
            }
        };
        Ok(Zone {
            name,
            active: active_bindings.is_some(),
            description: setting(&mut values, "description")?,
            target: setting(&mut values, "target")?,
            masquerade: setting(&mut values, "masquerade")?,
            forward: setting(&mut values, "forward")?,
            interfaces: setting(&mut values, "interfaces")?,
            sources: setting(&mut values, "sources")?,
            services: setting(&mut values, "services")?,
            rich_rules: setting(&mut values, "rules_str")?,
            ports: ports(&mut values, "ports")?,
            forward_ports: forward_ports(&mut values)?,
            protocols: setting(&mut values, "protocols")?,
            source_ports: ports(&mut values, "source_ports")?,
            icmp_blocks: setting(&mut values, "icmp_blocks")?,
            icmp_block_inversion: setting(&mut values, "icmp_block_inversion")?,
            ingress_priority: setting(&mut values, "ingress_priority")?,
            egress_priority: setting(&mut values, "egress_priority")?,
        })
    }

    async fn service(&self, scope: Scope, name: String) -> Result<Service, FirewallError> {
        let mut values: Settings = match scope {
            Scope::Live => {
                self.proxy(ROOT, BUS_NAME)
                    .await?
                    .call("getServiceSettings2", &(name.as_str(),))
                    .await?
            }
            Scope::Saved => {
                let path = self.configured_path("getServiceByName", &name).await?;
                self.proxy(path.as_str(), CONFIG_SERVICE)
                    .await?
                    .call("getSettings2", &())
                    .await?
            }
        };
        Ok(Service {
            name,
            description: setting(&mut values, "description")?,
            short: setting(&mut values, "short")?,
            ports: ports(&mut values, "ports")?,
            protocols: setting(&mut values, "protocols")?,
            source_ports: ports(&mut values, "source_ports")?,
            includes: setting(&mut values, "includes")?,
            destination: setting(&mut values, "destination")?,
            helpers: setting(&mut values, "helpers")?,
            modules: setting(&mut values, "modules")?,
        })
    }

    async fn policy(
        &self,
        scope: Scope,
        name: String,
        active: bool,
    ) -> Result<Policy, FirewallError> {
        let mut values: Settings = match scope {
            Scope::Live => {
                self.proxy(ROOT, POLICY)
                    .await?
                    .call("getPolicySettings", &(name.as_str(),))
                    .await?
            }
            Scope::Saved => {
                let path = self.configured_path("getPolicyByName", &name).await?;
                self.proxy(path.as_str(), CONFIG_POLICY)
                    .await?
                    .call("getSettings", &())
                    .await?
            }
        };
        Ok(Policy {
            name,
            active,
            target: setting(&mut values, "target")?,
            description: setting(&mut values, "description")?,
            ingress_zones: setting(&mut values, "ingress_zones")?,
            egress_zones: setting(&mut values, "egress_zones")?,
            services: setting(&mut values, "services")?,
            rich_rules: setting(&mut values, "rich_rules")?,
            ports: ports(&mut values, "ports")?,
            priority: setting(&mut values, "priority")?,
            forward_ports: forward_ports(&mut values)?,
            masquerade: setting(&mut values, "masquerade")?,
            disabled: setting(&mut values, "disable")?,
        })
    }

    async fn snapshot(&self, scope: Scope) -> Result<Snapshot, FirewallError> {
        let default_zone = match scope {
            Scope::Live => self.current_default_zone().await?,
            // The config DefaultZone property requires write authorization.
            Scope::Saved => String::new(),
        };
        let active_zones = match scope {
            Scope::Live => self.active_zones().await?,
            Scope::Saved => ActiveBindings::new(),
        };
        let (mut zone_names, mut service_names): (Vec<String>, Vec<String>) = match scope {
            Scope::Live => (
                self.proxy(ROOT, ZONE).await?.call("getZones", &()).await?,
                self.proxy(ROOT, BUS_NAME)
                    .await?
                    .call("listServices", &())
                    .await?,
            ),
            Scope::Saved => {
                let config = self.proxy(CONFIG_PATH, CONFIG).await?;
                (
                    config.call("getZoneNames", &()).await?,
                    config.call("getServiceNames", &()).await?,
                )
            }
        };
        zone_names.sort();
        service_names.sort();
        let zones = stream::iter(zone_names.into_iter().map(|name| {
            let bindings = active_zones.get(&name);
            async move {
                let path = self.saved_zone_path(scope, &name).await?;
                self.zone(scope, name, bindings, path.as_ref()).await
            }
        }))
        .buffered(8)
        .try_collect()
        .await?;
        let services = stream::iter(
            service_names
                .into_iter()
                .map(|name| self.service(scope, name)),
        )
        .buffered(16)
        .try_collect()
        .await?;
        let (policies, policy_available, policy_activity_available) =
            match self.policies(scope).await {
                Ok((policies, activity_available)) => (policies, true, activity_available),
                Err(error) if unsupported_method(&error) => (Vec::new(), false, false),
                Err(error) => return Err(error),
            };
        Ok(Snapshot {
            scope,
            default_zone,
            zones,
            services,
            policies,
            policy_available,
            policy_activity_available,
        })
    }

    async fn policies(&self, scope: Scope) -> Result<(Vec<Policy>, bool), FirewallError> {
        let (mut names, active): (Vec<String>, Option<ActiveBindings>) = match scope {
            Scope::Live => {
                let proxy = self.proxy(ROOT, POLICY).await?;
                let names = proxy.call("getPolicies", &()).await?;
                let active = match proxy.call("getActivePolicies", &()).await {
                    Ok(active) => Some(active),
                    Err(error) => {
                        let error = FirewallError::from(error);
                        if !unsupported_method(&error) {
                            return Err(error);
                        }
                        None
                    }
                };
                (names, active)
            }
            Scope::Saved => {
                let config = self.proxy(CONFIG_PATH, CONFIG).await?;
                (config.call("getPolicyNames", &()).await?, None)
            }
        };
        names.sort();
        let policies = stream::iter(names.into_iter().map(|name| {
            let is_active = active
                .as_ref()
                .is_some_and(|active| active.contains_key(&name));
            self.policy(scope, name, is_active)
        }))
        .buffered(8)
        .try_collect()
        .await?;
        Ok((policies, active.is_some()))
    }

    async fn saved_zone_path(
        &self,
        scope: Scope,
        zone: &str,
    ) -> Result<Option<OwnedObjectPath>, FirewallError> {
        match scope {
            Scope::Live => Ok(None),
            Scope::Saved => Ok(Some(self.configured_path("getZoneByName", zone).await?)),
        }
    }

    async fn preview(&self, change: Change) -> Result<Preview, FirewallError> {
        let live_bindings = self.active_zones().await?.remove(&change.zone);
        let default_zone = self.current_default_zone().await?;
        let saved_path = self.saved_zone_path(change.scope, &change.zone).await?;
        let zone = self
            .zone(
                change.scope,
                change.zone.clone(),
                live_bindings.as_ref(),
                saved_path.as_ref(),
            )
            .await?;
        let service = match &change.entry {
            Entry::Service(name) => Some(self.service(change.scope, name.clone()).await?),
            Entry::Port { .. } => None,
        };
        let preview = Preview {
            change,
            zone,
            default_zone,
            service,
            owner: self.owner.clone(),
            saved_path,
            live_bindings,
        };
        Ok(preview)
    }

    async fn edit(&self, preview: &Preview) -> Result<(), FirewallError> {
        let Change {
            scope,
            zone,
            operation,
            entry,
        } = &preview.change;
        match scope {
            Scope::Live => {
                let proxy = self.proxy(ROOT, ZONE).await?;
                let _: String = match (operation, entry) {
                    (Operation::Add, Entry::Service(service)) => {
                        proxy.call("addService", &(zone, service, 0i32)).await?
                    }
                    (Operation::Remove, Entry::Service(service)) => {
                        proxy.call("removeService", &(zone, service)).await?
                    }
                    (Operation::Add, Entry::Port { port, protocol }) => {
                        proxy.call("addPort", &(zone, port, protocol, 0i32)).await?
                    }
                    (Operation::Remove, Entry::Port { port, protocol }) => {
                        proxy.call("removePort", &(zone, port, protocol)).await?
                    }
                };
            }
            Scope::Saved => {
                let path = preview
                    .saved_path
                    .as_ref()
                    .expect("saved preview has a configuration object path");
                let proxy = self.proxy(path.as_str(), CONFIG_ZONE).await?;
                let _: () = match (operation, entry) {
                    (Operation::Add, Entry::Service(service)) => {
                        proxy.call("addService", &(service,)).await?
                    }
                    (Operation::Remove, Entry::Service(service)) => {
                        proxy.call("removeService", &(service,)).await?
                    }
                    (Operation::Add, Entry::Port { port, protocol }) => {
                        proxy.call("addPort", &(port, protocol)).await?
                    }
                    (Operation::Remove, Entry::Port { port, protocol }) => {
                        proxy.call("removePort", &(port, protocol)).await?
                    }
                };
            }
        }
        Ok(())
    }
}

pub(crate) async fn snapshot(scope: Scope) -> Result<Snapshot, FirewallError> {
    Firewalld::connect().await?.snapshot(scope).await
}

pub(crate) async fn preview(mut change: Change) -> Result<Preview, FirewallError> {
    normalize(&mut change)?;
    let preview = Firewalld::connect().await?.preview(change).await?;
    match (
        preview.change.operation,
        contains(&preview.zone, &preview.change.entry),
    ) {
        (Operation::Add, true) => Err(FirewallError::Invalid(
            "The selected zone already contains this entry.",
        )),
        (Operation::Remove, false) => Err(FirewallError::Invalid(
            "The selected zone does not contain this entry.",
        )),
        _ => Ok(preview),
    }
}

pub(crate) async fn apply(preview: Preview) -> Result<(), FirewallError> {
    let firewalld = Firewalld::connect().await?;
    if firewalld.owner != preview.owner
        || firewalld.preview(preview.change.clone()).await? != preview
    {
        return Err(FirewallError::Stale);
    }
    firewalld.edit(&preview).await.map_err(edit_error)?;
    verify_edit(&firewalld, &preview)
        .await
        .map_err(|error| FirewallError::Unverified(Box::new(error)))
}

async fn verify_edit(firewalld: &Firewalld, preview: &Preview) -> Result<(), FirewallError> {
    let Change { scope, zone, .. } = &preview.change;
    let path = firewalld.saved_zone_path(*scope, zone).await?;
    if path != preview.saved_path {
        return Err(FirewallError::Stale);
    }
    let updated = firewalld
        .zone(*scope, zone.clone(), None, path.as_ref())
        .await?;
    if matches_requested_state(&updated, &preview.change) {
        Ok(())
    } else {
        Err(FirewallError::Stale)
    }
}

fn edit_error(error: FirewallError) -> FirewallError {
    let definite = match &error {
        FirewallError::Denied(_) => true,
        FirewallError::Dbus(zbus::Error::MethodError(name, message, _)) => match name.as_str() {
            "org.fedoraproject.FirewallD1.Exception" => message.as_deref().is_some_and(|message| {
                let code = message.split(':').next().unwrap_or(message);
                matches!(
                    code,
                    "ALREADY_ENABLED"
                        | "NOT_ENABLED"
                        | "INVALID_ZONE"
                        | "INVALID_SERVICE"
                        | "INVALID_PORT"
                        | "INVALID_PROTOCOL"
                        | "PANIC_MODE"
                )
            }),
            "org.freedesktop.DBus.Error.UnknownMethod"
            | "org.freedesktop.DBus.Error.UnknownInterface"
            | "org.freedesktop.DBus.Error.InvalidArgs" => true,
            _ => false,
        },
        _ => false,
    };
    if definite {
        error
    } else {
        FirewallError::Unverified(Box::new(error))
    }
}

fn unsupported_method(error: &FirewallError) -> bool {
    matches!(error, FirewallError::Dbus(zbus::Error::MethodError(name, _, _))
        if matches!(name.as_str(), "org.freedesktop.DBus.Error.UnknownMethod" |
            "org.freedesktop.DBus.Error.UnknownInterface"))
}

pub(crate) async fn watch_changes(mut notify: impl FnMut()) -> Result<(), FirewallError> {
    let connection = system_bus().await?;
    let changes = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(BUS_NAME)?
        .path_namespace(ROOT)?
        .build();
    let ownership = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, BUS_NAME)?
        .build();
    let changes = zbus::MessageStream::for_match_rule(changes, &connection, None).await?;
    let ownership = zbus::MessageStream::for_match_rule(ownership, &connection, None).await?;
    let mut signals = stream::select(changes, ownership);
    notify();
    while let Some(signal) = signals.next().await {
        signal?;
        notify();
    }
    Err(FirewallError::Unavailable(
        "system D-Bus disconnected".to_string(),
    ))
}

fn normalize(change: &mut Change) -> Result<(), FirewallError> {
    if change.zone.trim().is_empty() {
        return Err(FirewallError::Invalid("Select a firewalld zone."));
    }
    match &mut change.entry {
        Entry::Service(service) if service.trim().is_empty() => {
            Err(FirewallError::Invalid("Select a firewalld service."))
        }
        Entry::Service(_) => Ok(()),
        Entry::Port { port, protocol } => {
            let Some((start, end)) = port_bounds(port.trim()) else {
                return Err(FirewallError::Invalid(
                    "Enter a port or an ascending port range from 1 through 65535.",
                ));
            };
            *protocol = protocol.trim().to_ascii_lowercase();
            if !matches!(protocol.as_str(), "tcp" | "udp" | "sctp" | "dccp") {
                return Err(FirewallError::Invalid("Select TCP, UDP, SCTP, or DCCP."));
            }
            *port = if start == end {
                start.to_string()
            } else {
                format!("{start}-{end}")
            };
            Ok(())
        }
    }
}

fn port_bounds(port: &str) -> Option<(u16, u16)> {
    let (start, end) = port.split_once('-').unwrap_or((port, port));
    let start: u16 = start.parse().ok()?;
    let end: u16 = end.parse().ok()?;
    (start > 0 && start <= end).then_some((start, end))
}

fn contains(zone: &Zone, entry: &Entry) -> bool {
    matches_entry(zone, entry, |(low, high), (start, end)| {
        low <= start && end <= high
    })
}

fn matches_requested_state(zone: &Zone, change: &Change) -> bool {
    match change.operation {
        Operation::Add => contains(zone, &change.entry),
        Operation::Remove => !matches_entry(zone, &change.entry, |(low, high), (start, end)| {
            low <= end && start <= high
        }),
    }
}

fn matches_entry(
    zone: &Zone,
    entry: &Entry,
    ports_match: impl Fn((u16, u16), (u16, u16)) -> bool,
) -> bool {
    match entry {
        Entry::Service(service) => zone.services.contains(service),
        Entry::Port { port, protocol } => {
            let Some(requested) = port_bounds(port) else {
                return false;
            };
            // Firewalld coalesces overlapping ranges on add and can split one on remove.
            zone.ports.iter().any(|existing| {
                existing.protocol == *protocol
                    && port_bounds(&existing.port)
                        .is_some_and(|range| ports_match(range, requested))
            })
        }
    }
}

fn setting<T>(values: &mut Settings, key: &'static str) -> Result<T, FirewallError>
where
    T: Default + TryFrom<OwnedValue, Error = zbus::zvariant::Error>,
{
    values
        .remove(key)
        .map(T::try_from)
        .transpose()
        .map(|value| value.unwrap_or_default())
        .map_err(|source| FirewallError::Setting { key, source })
}

fn ports(values: &mut Settings, key: &'static str) -> Result<Vec<Port>, FirewallError> {
    let entries: Vec<(String, String)> = setting(values, key)?;
    Ok(entries
        .into_iter()
        .map(|(port, protocol)| Port { port, protocol })
        .collect())
}

fn forward_ports(values: &mut Settings) -> Result<Vec<ForwardPort>, FirewallError> {
    let entries: Vec<(String, String, String, String)> = setting(values, "forward_ports")?;
    Ok(entries
        .into_iter()
        .map(|(port, protocol, to_port, to_addr)| ForwardPort {
            port,
            protocol,
            to_port,
            to_addr,
        })
        .collect())
}

#[cfg(test)]
mod tests;
