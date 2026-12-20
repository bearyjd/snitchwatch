//! Explicit, local-only IP research preparation. QML must display the returned
//! preview before calling confirm, and only dispatch the URL returned by confirm.
//! Bind with attachConnections(connectionsModel); a guarded native reference
//! reads the same authoritative row-details path as the connection inspector.

// The cxx extern shim drops doc comments, so its documented contract is invisible to clippy.
#![allow(clippy::missing_safety_doc)]

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::QString;
use serde_json::{json, Value};

use crate::ip_research::providers::{
    validate_custom_template, Availability, ProviderCategory, ProviderDefinition, PROVIDERS,
};
use crate::ip_research::target::{classify_ip, CanonicalIp};
use crate::ip_research::url_builder::{build_lookup, PreparedLookup};
use crate::settings::{CustomProviderDefinition, IpResearchSettings};
use crate::settings_controller::{
    ip_research_fresh_snapshot, ip_research_snapshot, mutate_ip_research,
};

#[cfg(test)]
#[path = "ip_research_native_test.rs"]
mod native;
#[cfg(test)]
use crate::test_common;

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!(<QtCore/QObject>);
        include!("ip_research_source.h");
        #[namespace = "snitchwatch"]
        type ResearchSource;
        /// # Safety
        /// `object` must be null or a live QObject on the current Qt thread.
        #[namespace = "snitchwatch"]
        #[rust_name = "new_research_source"]
        unsafe fn newResearchSource(object: *mut QObject) -> UniquePtr<ResearchSource>;
        fn details(self: &ResearchSource, id: &QString) -> QString;
        fn session(self: &ResearchSource) -> QString;
        fn readable(self: &ResearchSource) -> bool;
        fn revision(self: &ResearchSource) -> u64;
        fn flush(self: Pin<&mut ResearchSource>);
        fn watch(self: Pin<&mut ResearchSource>, id: &QString);
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        type IpResearchModel = super::IpResearchModelRust;

        /// QML passes the ConnectionsModel object, never an indicator string.
        /// # Safety
        /// `source` must be null or a live QObject on the current Qt thread.
        #[qinvokable]
        #[cxx_name = "attachConnections"]
        unsafe fn attach_connections(self: Pin<&mut IpResearchModel>, source: *mut QObject);
        #[qinvokable]
        #[cxx_name = "researchTargetFor"]
        fn research_target_for(self: &IpResearchModel, row_id: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "providersFor"]
        fn providers_for(self: &IpResearchModel, row_id: &QString) -> QString;
        #[qinvokable]
        fn prepare(
            self: Pin<&mut IpResearchModel>,
            row_id: &QString,
            provider_id: &QString,
        ) -> QString;
        #[qinvokable]
        fn confirm(self: Pin<&mut IpResearchModel>, preparation_id: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "setProviderEnabled"]
        fn set_provider_enabled(
            self: Pin<&mut IpResearchModel>,
            provider_id: &QString,
            enabled: bool,
        ) -> QString;
        /// JSON CustomProviderDefinition; duplicate IDs are rejected.
        /// New definitions are disabled until enabled explicitly.
        #[qinvokable]
        #[cxx_name = "addCustomProvider"]
        fn add_custom_provider(
            self: Pin<&mut IpResearchModel>,
            definition_json: &QString,
        ) -> QString;
        #[qinvokable]
        #[cxx_name = "removeCustomProvider"]
        fn remove_custom_provider(
            self: Pin<&mut IpResearchModel>,
            provider_id: &QString,
        ) -> QString;
    }
}

pub struct IpResearchModelRust {
    source: cxx::UniquePtr<qobject::ResearchSource>,
    state: ResearchState,
}

impl Default for IpResearchModelRust {
    fn default() -> Self {
        Self {
            source: cxx::UniquePtr::null(),
            state: ResearchState::default(),
        }
    }
}

const CONCRETE_CONNECTION: &str =
    "Research unavailable: choose a concrete connection, not a program, domain, or host header.";
const SESSION_UNAVAILABLE: &str =
    "Research unavailable: the connection session is no longer current.";

#[derive(Clone, Debug, Eq, PartialEq)]
struct RowTarget {
    row_id: String,
    session: String,
    ip: CanonicalIp,
    source_revision: u64,
}

impl RowTarget {
    fn from_details(row_id: &str, session: &str, details: &str) -> Result<Self, String> {
        let details: Value = serde_json::from_str(details).map_err(|_| CONCRETE_CONNECTION)?;
        let raw = details
            .get("dstIp")
            .and_then(Value::as_str)
            .ok_or(CONCRETE_CONNECTION)?;
        let ip = classify_ip(raw).map_err(|reason| reason.to_string())?;
        // The row must contain a canonical literal, never a display label or a
        // mapped/ambiguous spelling. Classification still applies IPv4 policy
        // before this comparison, so mapped special-use IPs cannot bypass it.
        if ip.to_string() != raw {
            return Err("Research unavailable: choose a canonical public IP address.".into());
        }
        Ok(Self {
            row_id: row_id.into(),
            session: session.into(),
            ip,
            source_revision: 0,
        })
    }
}

struct Preparation {
    id: u64,
    generation: u64,
    row: RowTarget,
    lookup: PreparedLookup,
}

#[derive(Default)]
struct ResearchState {
    next_id: u64,
    pending: Option<Preparation>,
}

fn with_provider<T>(
    settings: &IpResearchSettings,
    id: &str,
    use_provider: impl FnOnce(&ProviderDefinition<'_>) -> T,
) -> Option<T> {
    if let Some(provider) = PROVIDERS.iter().find(|provider| provider.id == id) {
        return Some(use_provider(provider));
    }
    let custom = settings
        .custom_definitions
        .iter()
        .find(|provider| provider.id == id)?;
    let origin = validate_custom_template(&custom.template)
        .ok()?
        .initial_origin;
    Some(use_provider(&ProviderDefinition {
        id: &custom.id,
        display_name: &custom.name,
        category: ProviderCategory::Network,
        template: &custom.template,
        allowed_initial_origin: &origin,
        default_enabled: false,
        supports_ipv4: custom.supports_ipv4,
        // No browser IPv6 route is verified in this MVP, including custom
        // definitions imported from settings or supplied through QML.
        supports_ipv6: false,
        homepage_url: &origin,
        terms_url: None,
        privacy_url: None,
        evidence_urls: &[],
        verified_at: "",
        auth_note: "Custom / unverified",
        availability: Availability::NeedsAcceptance,
        disclosure_note: "Custom / unverified. Sends this IP to this provider in your browser. Your browser may identify you, and the website may contact other services.",
        is_intermediary: false,
    }))
}

fn provider_ids(settings: &IpResearchSettings) -> impl Iterator<Item = &str> {
    PROVIDERS.iter().map(|provider| provider.id).chain(
        settings
            .custom_definitions
            .iter()
            .map(|provider| provider.id.as_str()),
    )
}

fn enabled(settings: &IpResearchSettings, id: &str) -> bool {
    settings
        .enabled_provider_ids
        .iter()
        .any(|enabled| enabled == id)
}

const UNVERIFIED_ROUTE: &str = "Provider route not yet verified.";

fn can_launch(provider: &ProviderDefinition<'_>) -> bool {
    provider.availability == Availability::Verified
        || !PROVIDERS.iter().any(|builtin| builtin.id == provider.id)
}

fn failure(reason: impl AsRef<str>) -> Value {
    json!({"ok": false, "eligible": false, "url": "", "reason": reason.as_ref()})
}

fn target_result(row: Result<RowTarget, String>, settings: &IpResearchSettings) -> Value {
    let row = match row {
        Ok(row) => row,
        Err(reason) => return failure(reason),
    };
    let available = provider_ids(settings).any(|id| {
        with_provider(settings, id, |provider| {
            build_lookup(provider, row.ip).is_ok()
        })
        .unwrap_or(false)
    });
    json!({
        "eligible": available, "ip": row.ip.to_string(),
        "reason": if available { "" } else { "Research unavailable: no provider supports this address family; IPv6 browser routes are unverified." }
    })
}

fn providers_result(row: Result<RowTarget, String>, settings: &IpResearchSettings) -> Value {
    let entries: Vec<_> = provider_ids(settings).filter_map(|id| with_provider(settings, id, |provider| {
        let availability = row.as_ref().map_err(Clone::clone).and_then(|row| build_lookup(provider, row.ip).map_err(|error| error.to_string()));
        json!({
            "id": provider.id, "name": provider.display_name,
            "enabled": enabled(settings, id), "intermediary": provider.is_intermediary,
            "available": availability.is_ok(), "reason": availability.err().unwrap_or_default(),
            "ipv4": provider.supports_ipv4, "ipv6": provider.supports_ipv6,
            "custom": !PROVIDERS.iter().any(|builtin| builtin.id == id)
        })
    })).collect();
    json!(entries)
}

impl ResearchState {
    fn prepare(
        &mut self,
        row: Result<RowTarget, String>,
        provider_id: &str,
        settings: &IpResearchSettings,
        generation: u64,
    ) -> Value {
        self.pending = None;
        let row = match row {
            Ok(row) => row,
            Err(reason) => return failure(reason),
        };
        if !enabled(settings, provider_id) {
            return failure("Research unavailable: enable this provider in settings first.");
        }
        let Some(result) = with_provider(settings, provider_id, |provider| {
            build_lookup(provider, row.ip).map(|lookup| {
                (
                    lookup,
                    provider.display_name.to_owned(),
                    provider.is_intermediary,
                    provider.disclosure_note.to_owned(),
                    can_launch(provider),
                )
            })
        }) else {
            return failure("Research unavailable: unknown or invalid provider.");
        };
        let (lookup, name, intermediary, disclosure, can_launch) = match result {
            Ok(lookup) => lookup,
            Err(error) => return failure(error.to_string()),
        };
        let Some(id) = self.next_id.checked_add(1) else {
            return failure(
                "Research unavailable: restart the application before preparing another lookup.",
            );
        };
        self.next_id = id;
        let preview = json!({
            "ok": true, "preparationId": id.to_string(), "providerId": provider_id,
            "name": name, "intermediary": intermediary, "disclosure": disclosure,
            "providerHost": lookup.initial_origin.strip_prefix("https://").unwrap_or(""),
            "initialOrigin": lookup.initial_origin, "url": lookup.exact_url,
            "whatIsSent": lookup.indicator, "reason": "",
            "canLaunch": can_launch,
            "launchBlockedReason": if can_launch { "" } else { UNVERIFIED_ROUTE }
        });
        self.pending = Some(Preparation {
            id,
            generation,
            row,
            lookup,
        });
        preview
    }

    fn confirm(
        &mut self,
        id: &str,
        row: Result<RowTarget, String>,
        settings: &IpResearchSettings,
        generation: u64,
    ) -> Value {
        // Single use, including a failed confirmation. Every retry needs a new preview.
        let Some(prepared) = self.pending.take() else {
            return failure("Research unavailable: prepare and preview this lookup first.");
        };
        if id != prepared.id.to_string() {
            return failure("Research unavailable: this preview has expired.");
        }
        if generation != prepared.generation {
            return failure("Research unavailable: provider settings changed; preview again.");
        }
        if !enabled(settings, &prepared.lookup.provider_id) {
            return failure("Research unavailable: this provider is disabled.");
        }
        let row = match row {
            Ok(row) => row,
            Err(reason) => return failure(reason),
        };
        if row != prepared.row {
            return failure(
                "Research unavailable: the connection or its IP changed; select it again.",
            );
        }
        let current = with_provider(settings, &prepared.lookup.provider_id, |provider| {
            (can_launch(provider), build_lookup(provider, row.ip))
        });
        if let Some((false, _)) = current {
            return failure(UNVERIFIED_ROUTE);
        }
        if current != Some((true, Ok(prepared.lookup.clone()))) {
            return failure("Research unavailable: provider definition changed; preview again.");
        }
        json!({"ok": true, "url": prepared.lookup.exact_url, "reason": ""})
    }
}

fn as_qstring(value: Value) -> QString {
    QString::from(&value.to_string())
}

impl qobject::IpResearchModel {
    unsafe fn attach_connections(mut self: Pin<&mut Self>, source: *mut qobject::QObject) {
        // SAFETY: Qt supplies a live QObject (or null), and the native helper
        // immediately stores a QPointer; Rust never dereferences the raw pointer.
        let guarded = unsafe { qobject::new_research_source(source) };
        let mut rust = self.as_mut().rust_mut();
        rust.state.pending = None;
        rust.source = guarded;
    }

    fn row_target(&self, row_id: &str) -> Result<RowTarget, String> {
        let source = self
            .source
            .as_ref()
            .filter(|source| source.readable())
            .ok_or(CONCRETE_CONNECTION)?;
        let session = source.session().to_string();
        if session.is_empty() && !crate::demo::enabled() {
            return Err(SESSION_UNAVAILABLE.into());
        }
        let mut row = RowTarget::from_details(
            row_id,
            &session,
            &source.details(&QString::from(row_id)).to_string(),
        )?;
        if !session.is_empty() && !row_id.starts_with(&session) {
            return Err(SESSION_UNAVAILABLE.into());
        }
        row.source_revision = source.revision();
        Ok(row)
    }

    fn research_target_for(&self, row_id: &QString) -> QString {
        let (settings, _) = ip_research_snapshot();
        as_qstring(target_result(
            self.row_target(&row_id.to_string()),
            &settings,
        ))
    }

    fn providers_for(&self, row_id: &QString) -> QString {
        let (settings, _) = ip_research_snapshot();
        as_qstring(providers_result(
            self.row_target(&row_id.to_string()),
            &settings,
        ))
    }

    fn prepare(mut self: Pin<&mut Self>, row_id: &QString, provider_id: &QString) -> QString {
        if !self.source.is_null() {
            self.as_mut().rust_mut().source.pin_mut().watch(row_id);
        }
        let row = self.row_target(&row_id.to_string());
        let (settings, generation) = ip_research_fresh_snapshot();
        as_qstring(self.as_mut().rust_mut().state.prepare(
            row,
            &provider_id.to_string(),
            &settings,
            generation,
        ))
    }

    fn confirm(mut self: Pin<&mut Self>, preparation_id: &QString) -> QString {
        if !self.source.is_null() {
            self.as_mut().rust_mut().source.pin_mut().flush();
        }
        let row_id = self
            .state
            .pending
            .as_ref()
            .map(|prepared| prepared.row.row_id.clone())
            .unwrap_or_default();
        let row = self.row_target(&row_id);
        let (settings, generation) = ip_research_fresh_snapshot();
        as_qstring(self.as_mut().rust_mut().state.confirm(
            &preparation_id.to_string(),
            row,
            &settings,
            generation,
        ))
    }

    fn set_provider_enabled(mut self: Pin<&mut Self>, provider_id: &QString, on: bool) -> QString {
        self.as_mut().rust_mut().state.pending = None;
        let id = provider_id.to_string();
        mutation_result(mutate_ip_research(move |settings| {
            set_enabled(settings, &id, on)
        }))
    }

    fn add_custom_provider(mut self: Pin<&mut Self>, definition_json: &QString) -> QString {
        self.as_mut().rust_mut().state.pending = None;
        let Ok(definition) =
            serde_json::from_str::<CustomProviderDefinition>(&definition_json.to_string())
        else {
            return as_qstring(failure("Invalid custom provider definition."));
        };
        mutation_result(mutate_ip_research(move |settings| {
            add_definition(settings, definition)
        }))
    }

    fn remove_custom_provider(mut self: Pin<&mut Self>, provider_id: &QString) -> QString {
        self.as_mut().rust_mut().state.pending = None;
        let id = provider_id.to_string();
        mutation_result(mutate_ip_research(move |settings| {
            if !settings
                .custom_definitions
                .iter()
                .any(|custom| custom.id == id)
            {
                return Err("Unknown custom research provider.".into());
            }
            settings.custom_definitions.retain(|custom| custom.id != id);
            settings
                .enabled_provider_ids
                .retain(|enabled| enabled != &id);
            Ok(())
        }))
    }
}

fn set_enabled(settings: &mut IpResearchSettings, id: &str, on: bool) -> Result<(), String> {
    if with_provider(settings, id, |provider| {
        !on || (provider.availability != Availability::Unavailable
            && (provider.supports_ipv4 || provider.supports_ipv6))
    }) != Some(true)
    {
        return Err("Unknown or unavailable research provider.".into());
    }
    settings
        .enabled_provider_ids
        .retain(|enabled| enabled != id);
    if on {
        settings.enabled_provider_ids.push(id.to_owned());
    }
    Ok(())
}

fn add_definition(
    settings: &mut IpResearchSettings,
    definition: CustomProviderDefinition,
) -> Result<(), String> {
    if provider_ids(settings).any(|id| id == definition.id) {
        return Err("A research provider with this ID already exists.".into());
    }
    let mut candidate = settings.clone();
    candidate
        .enabled_provider_ids
        .retain(|id| id != &definition.id);
    candidate.custom_definitions.push(definition.clone());
    let checked = candidate.sanitized();
    if !checked.custom_definitions.contains(&definition) {
        return Err("Invalid custom provider definition or provider limit reached.".into());
    }
    *settings = checked;
    Ok(())
}

fn mutation_result(result: Result<(IpResearchSettings, u64), String>) -> QString {
    as_qstring(match result {
        Ok((_, generation)) => {
            json!({"ok": true, "generation": generation.to_string(), "reason": ""})
        }
        Err(reason) => failure(reason),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(ip: &str) -> Result<RowTarget, String> {
        RowTarget::from_details(
            "7:1",
            "7:",
            &json!({"dstIp": ip, "dstHost": "display.example"}).to_string(),
        )
    }

    const CUSTOM_PROVIDER: &str = "probe-browser";

    fn settings() -> IpResearchSettings {
        IpResearchSettings {
            enabled_provider_ids: vec![CUSTOM_PROVIDER.into()],
            custom_definitions: vec![CustomProviderDefinition {
                id: CUSTOM_PROVIDER.into(),
                name: "Probe browser".into(),
                template: "https://research.example.com/ip/{ip}".into(),
                supports_ipv4: true,
                supports_ipv6: false,
            }],
            ..Default::default()
        }
    }

    fn prepare(state: &mut ResearchState, settings: &IpResearchSettings) -> Value {
        state.prepare(row("8.8.8.8"), CUSTOM_PROVIDER, settings, 1)
    }

    #[test]
    fn duplicate_add_preserves_the_enabled_original() {
        let original = CustomProviderDefinition {
            id: "office".into(),
            name: "Office".into(),
            template: "https://office.example.com/ip/{ip}".into(),
            supports_ipv4: true,
            supports_ipv6: false,
        };
        let mut settings = IpResearchSettings::default();
        add_definition(&mut settings, original.clone()).unwrap();
        set_enabled(&mut settings, "office", true).unwrap();
        let before = settings.clone();
        let replacement = CustomProviderDefinition {
            name: "Different office".into(),
            template: "https://different.example.com/ip/{ip}".into(),
            ..original
        };
        assert!(add_definition(&mut settings, replacement).is_err());
        assert_eq!(settings, before);
    }

    #[test]
    fn unsupported_custom_provider_can_be_disabled_but_not_enabled() {
        let mut settings = IpResearchSettings {
            custom_definitions: vec![CustomProviderDefinition {
                id: "v6-only".into(),
                name: "IPv6 report".into(),
                template: "https://report.example.com/ip/{ip}".into(),
                supports_ipv4: false,
                supports_ipv6: true,
            }],
            enabled_provider_ids: vec!["v6-only".into()],
            ..Default::default()
        };
        set_enabled(&mut settings, "v6-only", false).unwrap();
        assert!(settings.enabled_provider_ids.is_empty());
        assert!(set_enabled(&mut settings, "v6-only", true).is_err());
        assert!(settings.enabled_provider_ids.is_empty());
    }

    #[test]
    fn ip_research_native_binding_preserves_unrelated_resets_and_tracks_target_lifetime() {
        let _lock = crate::learned::TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        test_common::init_headless_qt_env();
        std::env::remove_var(crate::demo::ENV_DEMO);
        let _app = cxx_qt_lib::QGuiApplication::new();
        let mut connections = native::ffi::new_connections();
        let mut model = native::ffi::new_model(connections.pin_mut());
        let apply = |connections: Pin<&mut crate::connections_model::qobject::ConnectionsModel>,
                     session,
                     action,
                     id,
                     ip| {
            crate::connections_model::apply_research_test_message(
                connections,
                session,
                serde_json::from_value(json!({
                    "action": action, "ids": [id], "rows": [{
                        "id": id, "process": id, "processPath": format!("/usr/bin/{id}"),
                        "dstHost": "display.example", "dstIp": ip, "dstPort": 443,
                        "protocol": "tcp", "direction": "outgoing", "action": "allow",
                        "bytesSent": 0, "bytesReceived": 0, "startedAtMs": 1
                    }]
                }))
                .unwrap(),
            );
        };
        apply(
            connections.pin_mut(),
            Some(7),
            "insertConnectionRows",
            "7:1",
            "8.8.8.8",
        );
        assert_eq!(model.row_target("7:1").unwrap().ip.to_string(), "8.8.8.8");
        for id in [
            "program:/usr/bin/7:1",
            "domain:example",
            "host:8.8.8.8",
            "missing",
        ] {
            assert_eq!(model.row_target(id).unwrap_err(), CONCRETE_CONNECTION);
        }
        assert!(native::ffi::off_thread_refused(
            model.source.as_ref().unwrap()
        ));
        assert!(native::ffi::wrong_source().row_target("7:1").is_err());

        let settings_path = crate::paths::settings_path();
        let saved = crate::settings::read_settings(&settings_path);
        struct RestoreSettings(std::path::PathBuf, crate::settings::Settings);
        impl Drop for RestoreSettings {
            fn drop(&mut self) {
                crate::settings::write_settings(&self.0, &self.1).unwrap();
                std::env::remove_var(crate::demo::ENV_DEMO);
            }
        }
        let _restore = RestoreSettings(settings_path.clone(), saved.clone());
        crate::settings::write_settings(
            &settings_path,
            &crate::settings::Settings {
                ip_research: settings(),
                ..saved
            },
        )
        .unwrap();
        let preview = |model: Pin<&mut qobject::IpResearchModel>| -> Value {
            let result = model.prepare(&QString::from("7:1"), &QString::from(CUSTOM_PROVIDER));
            let value: Value = serde_json::from_str(&result.to_string()).unwrap();
            assert_eq!(value["ok"], true, "{value}");
            value
        };
        let confirm = |model: Pin<&mut qobject::IpResearchModel>, preview: &Value| -> Value {
            serde_json::from_str(
                &model
                    .confirm(&QString::from(preview["preparationId"].as_str().unwrap()))
                    .to_string(),
            )
            .unwrap()
        };
        let prepared = preview(model.pin_mut());
        let revision = model.row_target("7:1").unwrap().source_revision;
        // Default grouped mode resets on every incoming message.
        assert!(*connections.grouped());
        apply(
            connections.pin_mut(),
            Some(7),
            "insertConnectionRows",
            "7:2",
            "1.1.1.1",
        );
        apply(
            connections.pin_mut(),
            Some(7),
            "updateConnectionRows",
            "7:2",
            "9.9.9.9",
        );
        native::ffi::projection_changes(connections.pin_mut());
        assert_eq!(model.row_target("7:1").unwrap().source_revision, revision);
        let result = confirm(model.pin_mut(), &prepared);
        assert_eq!(result["ok"], true);
        assert_eq!(result["url"], prepared["url"]);

        for replacement in ["removed", "changed", "replaced", "session"] {
            let prepared = preview(model.pin_mut());
            let revision = model.row_target("7:1").unwrap().source_revision;
            match replacement {
                "removed" => {
                    apply(
                        connections.pin_mut(),
                        Some(7),
                        "removeConnectionRows",
                        "7:1",
                        "8.8.8.8",
                    );
                    assert!(model.row_target("7:1").is_err());
                    apply(
                        connections.pin_mut(),
                        Some(7),
                        "insertConnectionRows",
                        "7:1",
                        "8.8.8.8",
                    );
                }
                "replaced" => {
                    apply(
                        connections.pin_mut(),
                        Some(7),
                        "insertConnectionRows",
                        "7:1",
                        "8.8.8.8",
                    );
                }
                "changed" => {
                    apply(
                        connections.pin_mut(),
                        Some(7),
                        "updateConnectionRows",
                        "7:1",
                        "1.1.1.1",
                    );
                    apply(
                        connections.pin_mut(),
                        Some(7),
                        "updateConnectionRows",
                        "7:1",
                        "8.8.8.8",
                    );
                }
                _ => {
                    apply(
                        connections.pin_mut(),
                        Some(8),
                        "updateConnectionRows",
                        "7:2",
                        "9.9.9.9",
                    );
                    assert_eq!(model.row_target("7:1").unwrap_err(), SESSION_UNAVAILABLE);
                    apply(
                        connections.pin_mut(),
                        Some(7),
                        "updateConnectionRows",
                        "7:2",
                        "9.9.9.9",
                    );
                }
            }
            assert!(model.row_target("7:1").unwrap().source_revision > revision);
            let result = confirm(model.pin_mut(), &prepared);
            assert_eq!(result["ok"], false, "{replacement}: {result}");
            assert_eq!(result["url"], "");
        }
        // Exercise the actual grouped buffer, without a timer or live bridge.
        // Both preparation and flush use the same explicit fixture session.
        std::env::set_var(crate::demo::ENV_DEMO, "1");
        apply(
            connections.pin_mut(),
            None,
            "updateConnectionRows",
            "7:2",
            "9.9.9.9",
        );
        for change in ["unrelated", "removed", "snapshot"] {
            let snapshot = change == "snapshot";
            // Match production prepare: capture the current fixture session,
            // not the authenticated session watched by the preceding cases.
            model
                .pin_mut()
                .rust_mut()
                .source
                .pin_mut()
                .watch(&QString::from("7:1"));
            let row = model.row_target("7:1").unwrap();
            let mut pending = ResearchState::default();
            let captured = pending.prepare(Ok(row.clone()), CUSTOM_PROVIDER, &settings(), 0);
            let prepared =
                model
                    .pin_mut()
                    .rust_mut()
                    .state
                    .prepare(Ok(row), CUSTOM_PROVIDER, &settings(), 0);
            assert_eq!(captured["ok"], true, "{captured}");
            assert_eq!(prepared["ok"], true, "{prepared}");
            let revision = model.row_target("7:1").unwrap().source_revision;
            crate::connections_model::buffer_research_test_message(
                connections.pin_mut(),
                if snapshot {
                    snitchwatch_bridge::ws_messages::ServerMessage::ClearConnectionRows
                } else {
                    snitchwatch_bridge::ws_messages::ServerMessage::RemoveConnectionRows {
                        ids: vec![if change == "unrelated" { "7:2" } else { "7:1" }.into()],
                    }
                },
            );
            if snapshot {
                crate::connections_model::buffer_research_test_message(
                    connections.pin_mut(),
                    serde_json::from_value(json!({"action": "insertConnectionRows", "rows": [{
                        "id": "7:1", "process": "7:1", "processPath": "/usr/bin/7:1",
                        "dstHost": "display.example", "dstIp": "8.8.8.8", "dstPort": 443,
                        "protocol": "tcp", "direction": "outgoing", "action": "allow",
                        "bytesSent": 0, "bytesReceived": 0, "startedAtMs": 1
                    }]}))
                    .unwrap(),
                );
            }
            // It still exists in the stale projection before confirmation.
            assert_eq!(model.row_target("7:1").unwrap().source_revision, revision);
            let rejected = confirm(model.pin_mut(), &prepared);
            assert_eq!(rejected["ok"], false);
            assert_eq!(rejected["url"], "");
            let rejected = pending.confirm(
                captured["preparationId"].as_str().unwrap(),
                model.row_target("7:1"),
                &settings(),
                0,
            );
            if change == "unrelated" {
                assert!(model.row_target("7:2").is_err(), "control delta must flush");
                assert_eq!(model.row_target("7:1").unwrap().source_revision, revision);
                assert_eq!(
                    rejected["ok"], true,
                    "unrelated grouped reset preserves preview"
                );
                assert_eq!(rejected["url"], captured["url"]);
                continue;
            }
            assert_eq!(
                rejected["ok"], false,
                "same settings must still reject stale row"
            );
            assert_eq!(rejected["url"], "");
            if snapshot {
                assert_eq!(model.row_target("7:1").unwrap().ip.to_string(), "8.8.8.8");
                assert!(model.row_target("7:1").unwrap().source_revision > revision);
            } else {
                assert!(
                    model.row_target("7:1").is_err(),
                    "confirmation must flush removal"
                );
                apply(
                    connections.pin_mut(),
                    None,
                    "insertConnectionRows",
                    "7:1",
                    "8.8.8.8",
                );
            }
        }
        std::env::remove_var(crate::demo::ENV_DEMO);
        apply(
            connections.pin_mut(),
            Some(7),
            "updateConnectionRows",
            "7:1",
            "8.8.8.8",
        );

        // A stored row with another session prefix must not become eligible.
        apply(
            connections.pin_mut(),
            Some(7),
            "insertConnectionRows",
            "8:1",
            "1.1.1.1",
        );
        assert_eq!(model.row_target("8:1").unwrap_err(), SESSION_UNAVAILABLE);
        apply(
            connections.pin_mut(),
            None,
            "updateConnectionRows",
            "7:2",
            "9.9.9.9",
        );
        assert_eq!(model.row_target("7:1").unwrap_err(), SESSION_UNAVAILABLE);
        std::env::set_var(crate::demo::ENV_DEMO, "1");
        assert_eq!(model.row_target("7:1").unwrap().ip.to_string(), "8.8.8.8");
        std::env::remove_var(crate::demo::ENV_DEMO);
        apply(
            connections.pin_mut(),
            Some(7),
            "updateConnectionRows",
            "7:2",
            "9.9.9.9",
        );
        let prepared = preview(model.pin_mut());
        drop(connections);
        assert!(model.row_target("7:1").is_err());
        assert_eq!(confirm(model.pin_mut(), &prepared)["url"], "");
    }

    #[test]
    fn ip_research_eligibility_is_from_concrete_stored_ip_only() {
        let settings = settings();
        assert_eq!(target_result(row("8.8.8.8"), &settings)["eligible"], true);
        for group in [
            "program:/usr/bin/app",
            "domain:example.com",
            "host:8.8.8.8",
            "missing",
        ] {
            let result = target_result(RowTarget::from_details(group, "7:", "{}"), &settings);
            assert_eq!(result["eligible"], false);
            assert!(result["reason"]
                .as_str()
                .unwrap()
                .contains("concrete connection"));
        }
        for ip in [
            "10.0.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "100.64.0.1",
            "224.0.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "192.0.2.1",
            "198.18.0.1",
            "240.0.0.1",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:0808:0808::1",
            "2001::1",
            "fe80::1%eth0",
            "008.8.8.8",
            "dns.google",
        ] {
            assert_eq!(target_result(row(ip), &settings)["eligible"], false, "{ip}");
        }
        // A public display hostname is not substituted for a private dstIp.
        assert!(row("10.0.0.1").is_err());
        let ipv6 = target_result(row("2606:4700::1111"), &settings);
        assert_eq!(ipv6["eligible"], false);
        assert!(ipv6["reason"].as_str().unwrap().contains("IPv6"));
        for provider in providers_result(row("2606:4700::1111"), &settings)
            .as_array()
            .unwrap()
        {
            assert_eq!(provider["available"], false);
            assert_eq!(provider["ipv6"], false);
        }
    }

    #[test]
    fn ip_research_verified_builtins_confirm_exact_initial_url_once() {
        for (provider_id, host) in [
            ("hurricane-electric", "bgp.he.net"),
            ("rdap-org", "rdap.org"),
        ] {
            let settings = IpResearchSettings {
                enabled_provider_ids: vec![provider_id.into()],
                ..Default::default()
            };
            let mut state = ResearchState::default();
            let preview = state.prepare(row("8.8.8.8"), provider_id, &settings, 1);
            assert_eq!(preview["ok"], true, "{provider_id}: {preview}");
            assert_eq!(preview["canLaunch"], true);
            assert_eq!(preview["launchBlockedReason"], "");
            assert_eq!(preview["providerHost"], host);
            assert_eq!(preview["url"], format!("https://{host}/ip/8.8.8.8"));
            let id = preview["preparationId"].as_str().unwrap();
            let confirmed = state.confirm(id, row("8.8.8.8"), &settings, 1);
            assert_eq!(confirmed["ok"], true);
            assert_eq!(confirmed["url"], preview["url"]);
            assert_eq!(state.confirm(id, row("8.8.8.8"), &settings, 1)["url"], "");
        }
    }

    #[test]
    fn ip_research_unverified_builtins_allow_preview_but_refuse_launch() {
        for provider in PROVIDERS
            .iter()
            .filter(|provider| provider.availability == Availability::NeedsAcceptance)
        {
            let settings = IpResearchSettings {
                enabled_provider_ids: vec![provider.id.into()],
                ..Default::default()
            };
            let mut state = ResearchState::default();
            let preview = state.prepare(row("8.8.8.8"), provider.id, &settings, 1);
            assert_eq!(preview["ok"], true, "{}: {preview}", provider.id);
            assert_eq!(preview["canLaunch"], false);
            assert_eq!(preview["launchBlockedReason"], UNVERIFIED_ROUTE);
            assert!(!preview["url"].as_str().unwrap().is_empty());
            let confirmed = state.confirm(
                preview["preparationId"].as_str().unwrap(),
                row("8.8.8.8"),
                &settings,
                1,
            );
            assert_eq!(confirmed["ok"], false);
            assert_eq!(confirmed["reason"], UNVERIFIED_ROUTE);
            assert_eq!(confirmed["url"], "");
        }
    }

    #[test]
    fn ip_research_prepare_confirm_returns_exact_preview_url_once() {
        let mut state = ResearchState::default();
        let settings = settings();
        let preview = prepare(&mut state, &settings);
        assert_eq!(preview["ok"], true);
        assert_eq!(preview["providerHost"], "research.example.com");
        assert_eq!(preview["canLaunch"], true);
        assert_eq!(preview["whatIsSent"], "8.8.8.8");
        let id = preview["preparationId"].as_str().unwrap();
        let confirmed = state.confirm(id, row("8.8.8.8"), &settings, 1);
        assert_eq!(confirmed["ok"], true);
        assert_eq!(confirmed["url"], preview["url"]);
        assert_eq!(state.confirm(id, row("8.8.8.8"), &settings, 1)["url"], "");
        let second = prepare(&mut state, &settings);
        assert!(
            second["preparationId"]
                .as_str()
                .unwrap()
                .parse::<u64>()
                .unwrap()
                > id.parse::<u64>().unwrap()
        );
    }

    #[test]
    fn ip_research_confirm_refuses_removed_changed_or_replaced_session_rows() {
        let mut reinserted = row("8.8.8.8").unwrap();
        reinserted.source_revision = 1;
        for changed in [
            Err(CONCRETE_CONNECTION.into()),
            row("1.1.1.1"),
            RowTarget::from_details("8:1", "8:", r#"{"dstIp":"8.8.8.8"}"#),
            Err(SESSION_UNAVAILABLE.into()),
            Ok(reinserted),
        ] {
            let mut state = ResearchState::default();
            let settings = settings();
            let preview = prepare(&mut state, &settings);
            let result = state.confirm(
                preview["preparationId"].as_str().unwrap(),
                changed,
                &settings,
                1,
            );
            assert_eq!(result["ok"], false);
            assert_eq!(result["url"], "");
        }
    }

    #[test]
    fn ip_research_confirm_refuses_disabled_provider_and_old_generation() {
        for (enabled_ids, generation) in [(vec![], 1), (vec![CUSTOM_PROVIDER.into()], 2)] {
            let mut state = ResearchState::default();
            let mut settings = settings();
            let preview = prepare(&mut state, &settings);
            settings.enabled_provider_ids = enabled_ids;
            let result = state.confirm(
                preview["preparationId"].as_str().unwrap(),
                row("8.8.8.8"),
                &settings,
                generation,
            );
            assert_eq!(result["url"], "");
        }
    }

    #[test]
    fn ip_research_custom_template_edit_invalidates_preview_even_without_generation_change() {
        let mut settings = IpResearchSettings {
            enabled_provider_ids: vec!["custom-report".into()],
            custom_definitions: vec![CustomProviderDefinition {
                id: "custom-report".into(),
                name: "Custom report".into(),
                template: "https://reports.example.com/ip/{ip}".into(),
                supports_ipv4: true,
                supports_ipv6: false,
            }],
            ..Default::default()
        };
        for generation in [1, 2] {
            settings.custom_definitions[0].template = "https://reports.example.com/ip/{ip}".into();
            let mut state = ResearchState::default();
            let preview = state.prepare(row("8.8.8.8"), "custom-report", &settings, generation);
            assert_eq!(preview["ok"], true);
            settings.custom_definitions[0].template =
                "https://reports.example.com/report/{ip}".into();
            let result = state.confirm(
                preview["preparationId"].as_str().unwrap(),
                row("8.8.8.8"),
                &settings,
                generation,
            );
            assert_eq!(result["url"], "");
            assert_eq!(result["ok"], false);
            assert_eq!(
                result["reason"],
                "Research unavailable: provider definition changed; preview again."
            );
        }
    }

    #[test]
    fn ip_research_custom_ipv6_capability_cannot_bypass_mvp_unavailability() {
        let settings = IpResearchSettings {
            enabled_provider_ids: vec!["custom-report".into()],
            custom_definitions: vec![serde_json::from_value(json!({
                "id": "custom-report", "name": "Custom report",
                "template": "https://reports.example.com/ip/{ip}",
                "supports_ipv4": true, "supports_ipv6": true
            }))
            .unwrap()],
            ..Default::default()
        }
        .sanitized();
        assert!(settings.custom_definitions[0].supports_ipv6);
        let target = target_result(row("2606:4700::1111"), &settings);
        assert_eq!(target["eligible"], false);
        assert!(target["reason"].as_str().unwrap().contains("IPv6"));
        for provider in providers_result(row("2606:4700::1111"), &settings)
            .as_array()
            .unwrap()
        {
            assert_eq!(provider["ipv6"], false);
            assert_eq!(provider["available"], false);
        }
        let mut state = ResearchState::default();
        let preview = state.prepare(row("2606:4700::1111"), "custom-report", &settings, 1);
        assert_eq!(preview["ok"], false);
        assert_eq!(preview["url"], "");
        assert_eq!(
            state.confirm("1", row("2606:4700::1111"), &settings, 1)["url"],
            ""
        );
        assert_eq!(
            state.prepare(row("8.8.8.8"), "custom-report", &settings, 1)["ok"],
            true
        );
    }

    #[test]
    fn ip_research_default_off_unknown_provider_and_stale_preparation_fail_closed() {
        let mut state = ResearchState::default();
        assert_eq!(
            state.prepare(
                row("8.8.8.8"),
                "hurricane-electric",
                &IpResearchSettings::default(),
                0
            )["url"],
            ""
        );
        let mut settings = settings();
        settings.enabled_provider_ids.push("unknown".into());
        assert_eq!(
            state.prepare(row("8.8.8.8"), "unknown", &settings, 0)["url"],
            ""
        );
        let first = prepare(&mut state, &settings);
        let second = prepare(&mut state, &settings);
        assert_ne!(first["preparationId"], second["preparationId"]);
        assert_eq!(
            state.confirm(
                first["preparationId"].as_str().unwrap(),
                row("8.8.8.8"),
                &settings,
                1
            )["url"],
            ""
        );
        state.next_id = u64::MAX;
        assert_eq!(prepare(&mut state, &settings)["url"], "");
    }
}
