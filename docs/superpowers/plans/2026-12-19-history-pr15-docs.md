# History PR 15 (docs half): paths, backup exclusion, multi-user, uninstall order, runbook

Parent plan: `2026-10-28-connection-history-implementation.md`, section "PR 15: packaging, runbook, tower notice".
Branch: `docs/history-packaging-runbook`, from `origin/main`.
Scope: documentation and doc-guard tests only. **No product behaviour change, no wire change, no capability string, no packaging or image change** (the unit already provides the state; see "Check against the unit"). The tower acceptance step on a real host stays a tower step.

## Goal

Document where connection history lives and how to take it out of a system, with every path and claim taken from the code and the shipped unit files, not from the parent plan's text, and add a package-check guard so the docs cannot drift from them.

## Check against the unit (done before writing)

`packaging/system/snitchwatch-system-bridge.service` already has `ProtectSystem=strict`, `StateDirectory=snitchwatch`, `StateDirectoryMode=0700` and exactly one `ReadWritePaths=/run/snitchwatch-auth`. History needs nothing else: `history::locate` resolves `<state dir>/history`, and the system bridge accepts only `/var/lib/snitchwatch` (`SYSTEM_STATE_DIR`), which `StateDirectory=snitchwatch` creates. The socket modes the plan lists are already asserted by `system_package_contract.rs`.

## Where the parent plan's text is out of date (verified against the code)

- "Per-user bridge: there is only a service (no socket units)". Since #35 **no per-user unit ships** (`the_per_user_bridge_unit_is_not_shipped`). A per-user bridge is a manual dev start with `STATE_DIRECTORY` or `SNITCHWATCH_STATE_DIR` set; with neither it has no state directory and history is `unavailable: no persistent state directory`. The docs say this instead.
- Files inside `history/` are more than `history.db` and `settings.json`: `history.lock` (the writer flock, never removed by clear or delete), the delete tombstone `history.db.deleting` and the staged clear store `history.db.new` (both transient), and SQLite sidecars (`-journal` in DELETE mode, `-wal`/`-shm` only as refused strays). The docs list them.
- The backup advice in the opt-in text says "exclude its parent directory". The parent of `history.db` is `history/`; the recipe excludes exactly that and not the whole state directory (blocklists and profiles live beside it).

## Files

- `docs/packaging/system-bridge-integration.md`: new section "Connection history on disk" (paths and `StateDirectory`, file table, backup-exclude recipe, multi-user note, `snitchwatch-ui` boundary, removal and uninstall order for both bridge shapes, what is and is not verified).
- `docs/RUNBOOK.md`: a "History" row in "Runtime layout", a "Connection history: real-host check" section (the tower acceptance checklist), and a "Common issues" row for "removed the GUI, history is still recording".
- `docs/ENV.md`: a note that history has no variable of its own and follows the state directory.
- `crates/snitchwatch-bridge/tests/packaging_shape/history_docs.rs` (new module, registered in `main.rs`): the guard.

## Tests first (all in `just package-check`, via `--test packaging_shape`)

1. Documented paths are derived from `snitchwatch_bridge::history::{SYSTEM_STATE_DIR, DIR_NAME, DB_FILE, SETTINGS_FILE}` and the unit's `StateDirectory=`, and must appear in the integration doc section, the RUNBOOK and ENV.md. Removing or changing a documented path fails.
2. Every documented file name inside `history/` must also appear as a literal in the history source, so a rename in code fails the doc test.
3. Unit contract the docs rely on: exactly one `ReadWritePaths=` (`/run/snitchwatch-auth`), exactly one `StateDirectory=snitchwatch`, mode 0700.
4. Backup recipe: names the history directory in an `--exclude` line, and no `--exclude` line excludes the state directory without `/history`.
5. Multi-user note names the socket group read from the GUI socket unit, and says the store is shared by all users.
6. Uninstall order: disable, then delete, then remove the GUI; the stop command names all three units (each must exist in `packaging/system/`); `systemctl is-active` check; stop precedes any `rm`; every `rm` targets the history directory, never the state directory.
7. RUNBOOK entry exists, names the paths and the 0700/0600 expectation, and keeps the `ReadWritePaths` assertion.

Each guard is mutation-checked once (edit the doc, watch it fail) and the result is stated in the PR.

## Risks

- Docs describing commands nobody ran on a real host. Mitigation: the PR says plainly that the commands are copied from the shipped unit names and the existing recovery recipe, and that nothing was run against a real system bridge.
- A guard that is too textual and blocks harmless edits. Mitigation: assertions are on paths, unit names and a few ordered markers, not prose.

## Wire and capability impact

None. No new capability string, no change to `historyV1` or `historyControlV1`, no change to the opt-in consent text (the docs quote it only by reference).
