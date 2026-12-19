//! Clone a rule (R02), without Qt: the copy's unique name, and the cached
//! rule in the editor's input shape under it.
//!
//! Nothing is saved here. The copy opens in the rule editor as a new rule
//! (`RuleEditorController::start_clone`); saving it goes through the
//! editor's own checks and `AddRule`, and cancelling creates nothing.

use serde_json::Value;
use snitchwatch_bridge::rule_name::MAX_RULE_NAME_BYTES;

use super::editor_view::{editable_in, Editable, NOT_EDITABLE};
use super::row_store::RulesStore;

/// Starts every reason Clone is unavailable.
pub const NOT_CLONEABLE: &str = "Clone isn't available for this rule: ";

const COPY: &str = "-copy";

/// `name` without a trailing `-copy` or `-copy-N`, so a copy of a copy is
/// `x-copy-2`, not `x-copy-copy`. A name that is only the suffix keeps it.
fn copy_base(name: &str) -> &str {
    let Some(at) = name.rfind(COPY).filter(|&at| at > 0) else {
        return name;
    };
    match name[at + COPY.len()..].strip_prefix('-') {
        None if at + COPY.len() == name.len() => &name[..at],
        Some(n) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => &name[..at],
        _ => name,
    }
}

/// The first of `<base>-copy`, `<base>-copy-2`, `<base>-copy-3`... that
/// `taken` doesn't claim (ignoring ASCII case) and that isn't `source`
/// itself. At most `MAX_RULE_NAME_BYTES` long: the base is cut on a
/// character boundary to make room for the suffix.
pub fn unique_copy_name(source: &str, taken: &dyn Fn(&str) -> bool) -> String {
    let base = copy_base(source);
    (1u32..)
        .map(|n| {
            let suffix = if n == 1 {
                COPY.to_string()
            } else {
                format!("{COPY}-{n}")
            };
            let mut end = base.len().min(MAX_RULE_NAME_BYTES - suffix.len());
            while !base.is_char_boundary(end) {
                end -= 1;
            }
            format!("{}{suffix}", &base[..end])
        })
        .find(|candidate| !candidate.eq_ignore_ascii_case(source) && !taken(candidate))
        .unwrap_or_default()
}

/// [`editable_in`] for a copy of the cached rule `name`: its wire form
/// under a name no cached rule has, and why it can't be cloned (empty when
/// it can). Cloneable exactly when the rule is editable; the reason says
/// "Clone", not "Edit". `None` for an unknown name. Reads the store only.
pub fn cloneable_in(store: &RulesStore, name: &str) -> Option<Editable> {
    let mut found = editable_in(store, name)?;
    if let Some(reason) = found.not_editable.strip_prefix(NOT_EDITABLE) {
        found.not_editable = format!("{NOT_CLONEABLE}{reason}");
        return Some(found);
    }
    let taken = |candidate: &str| {
        store
            .rules()
            .iter()
            .any(|rule| rule.name.eq_ignore_ascii_case(candidate))
    };
    found.rule["name"] = Value::String(unique_copy_name(name, &taken));
    Some(found)
}
