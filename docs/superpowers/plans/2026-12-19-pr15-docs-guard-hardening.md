# PR 15 docs guard hardening (review leftovers from #469)

Branch: `fix/pr15-docs-guard-hardening`, from `origin/main`.
Scope: documentation and doc-guard tests only. **No product behaviour change, no wire change, no capability string, no packaging or image change.** The opt-in consent wording is untouched.

## Goal

Close the MEDIUM (and the cheap LOW) findings of the review of #469 (`docs/history-packaging-runbook`, head `3e7fa1ee`) against `crates/snitchwatch-bridge/tests/packaging_shape/history_docs.rs` and the two docs it guards.

## Findings and the fix for each

1. **rm guard is dead for the dangerous variants.** It only looked at lines starting with `sudo rm`, and its `ends_with(SYSTEM_STATE_DIR)` arm could never fire because the line had to contain `.../history` first.
   Fix: a tokenising scanner (`rm_violations`) that joins `\` continuations, splits on `&&`, `||`, `;` and `|`, finds every `rm`/`rmdir`/`unlink` command word (plain, `sudo`, `/usr/bin/rm`, inside `sh -c '...'`), drops options (up to `--`), and requires at least one path and **every** path to equal the history directory exactly (one trailing `/` allowed, quotes stripped). `..`, `*`, `.`, a second path, the state directory, or no path at all is a violation. Proven by in-memory mutation tests, one per dangerous variant.
   Ordering is now checked on the code block that holds the `rm`: stop, then `is-active` naming all three units, then `rm`, then `start` naming both sockets, then a post-start `is-active`.
2. **"Literal still exists in the code" read test helpers.** The exclude list was hand-maintained.
   Fix: production files are the ones **reachable from `history/mod.rs` through `mod`/`#[path]` declarations that are not `#[cfg(test)]`-gated** (walked recursively; the rule is the compiler's own, so a new helper that is only declared under `cfg(test)` is excluded with no list to edit). A trailing inline `#[cfg(test)] mod x {` block in a production file is cut off. Proven by in-memory mutation tests (a stale literal in a cfg(test) helper, in a cfg(test)-gated nested module, and in an inline test module must not count). Limitation: text after an inline `#[cfg(test)] mod x {` is dropped, which can only make the guard fail loudly, never pass falsely.
3. **Garbled runbook step 3, no post-stop reconnect check.** Reword the RUNBOOK uninstall item into three verifiable checks (GUI path; manual path; after the start), and add to the manual recipe a post-start `systemctl is-active` on both sockets plus the daemon-reconnect check (service reads `active` once the daemon dials in, GUI reconnects, history page reads off; if the service stays inactive use step 4 of "Missing socket, and console recovery"). Not run on a real host; the docs say so.
4. **Citations and prose pins.** `sqlite_file.rs` and `history/control_files.rs`/`control_lock.rs` are cited with their real repo paths, and a guard requires every backticked `*.rs` path in the section to exist. The doc must mention each `SIDECARS` suffix (derived from `control_files.rs`). Prose pins are dropped ("all users' history", "read, enable, disable, clear and delete", "comes back off", "no per-user unit", "Remove the Flatpak", "removing the Flatpak GUI does not stop recording"). The uninstall order is anchored on the numbered list items (1 contains `Disable recording`, 2 contains `Delete history`, 3 contains `flatpak uninstall`), not on the first occurrence of a phrase.
5. LOW: the plan `2026-12-19-history-pr15-docs.md` carries the date of the day it was written (2026-12-19); the reviewer's "later than today" came from a 12-18 clock. No change.

## Files

- `crates/snitchwatch-bridge/tests/packaging_shape/history_doc_scan.rs` (new): pure scanners and their mutation tests.
- `crates/snitchwatch-bridge/tests/packaging_shape/history_docs.rs`: use the scanners, loosen prose pins.
- `crates/snitchwatch-bridge/tests/packaging_shape/main.rs`: register the module.
- `docs/packaging/system-bridge-integration.md`, `docs/RUNBOOK.md`: wording and paths.

## Tests first

The new module lands first with weak stand-ins that behave like the old guard, so the mutation tests fail; then the real scanners. The doc-dependent tests (full `.rs` paths, post-start check, runbook step) fail against the unchanged docs before the docs are fixed.

## Risks

- `rm` scanning is textual. It does not model shell quoting beyond trimming quotes, nor `find -delete`, `mv` or `rsync --delete`. A flagged false positive is fixed by writing the command in the plain form; a miss needs a command form not listed above.
- The reachability rule depends on `mod` lines being one per line, as rustfmt writes them.

## Wire and capability impact

None.
