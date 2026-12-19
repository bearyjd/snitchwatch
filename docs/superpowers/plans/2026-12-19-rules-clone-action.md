# Rules: clone rule action (R02)

## Goal

A Clone action on the Rules page opens the rule editor prefilled from an
existing rule, under a new unique name, with nothing saved. Saving goes
through the existing editor path (`RuleEditorController.submit` -> the
editor's own checks -> `AddRule`); cancelling creates nothing.

## Design

- `rules/duplicate.rs` (Qt-free): `unique_copy_name(source, taken)` and
  `cloneable_in(store, name)`.
  - Name: `<base>-copy`, then `<base>-copy-2`, `-3`... The base is the
    source name without a trailing `-copy` / `-copy-N`, so cloning a copy
    does not stack suffixes. A name counts as taken ignoring ASCII case.
    The base is cut on a char boundary so the result stays within
    `MAX_RULE_NAME_BYTES` and passes `validate_rule_name`.
  - `cloneable_in` returns the existing `editor_view::Editable` for the
    cached rule, with `rule.name` replaced by the unique name. It is
    cloneable exactly when Edit is (same `from_wire` / read-only gate); the
    refusal text starts "Clone isn't available for this rule: ".
- `RulesModel.cloneableRuleJson(name)` exposes it (read-only, like
  `editableRuleJson`).
- `RuleEditorController.startClone(json)`: like `load`, but `editingName`
  stays empty and `old` is `None`, so Save sends `AddRule` (not
  `UpdateRule`) and the draft is checked as a new rule. No message is sent
  by opening it.
- QML: `RuleEditorSheet.startClone` (title "Clone rule"),
  `RulesPage.cloneRule(name)`, a "Clone..." button in the rule inspector
  (reached by Enter or the Menu key, Tab-focusable) and a "Clone..." item
  in the row's right-click menu (`RowCopyMenu` gains an optional extra item).

## Tests (written first)

- `rules/duplicate_tests.rs`: name uniqueness (taken, gaps, case, copy of
  a copy, 200-byte names, multibyte names, always valid and unreserved);
  prefill fidelity (list operator with exact/pattern/network, case flags,
  duration, action, precedence, nolog, description, enabled round-trip
  through `RuleDraft::from_wire`); not cloneable for read-only / hash
  rules; unknown name; the store is not changed.
- `tests/rule_editor_sheet_qml.rs`: Clone opens the sheet with an empty
  `editingName`, a new name, the same conditions; Save would be `AddRule`;
  cancelling leaves the rule list and statusText untouched.
- `tests/rules_inspector_qml.rs` (or the sheet probe): the inspector's Clone
  button exists, is enabled for an editable rule and disabled otherwise.

## Risks

- The bridge does not reject an `AddRule` for an existing name (the daemon
  overwrites by name). Uniqueness is against the cached list, which the
  bridge keeps live; a rule added in the instant before Save could be
  overwritten. Closing that needs a bridge-side check: out of scope here.
- Read-only / non-expressible rules are not cloneable (same gate as Edit).

## Wire and capability impact

None. `AddRule` is unchanged; no new message, no capability string.
