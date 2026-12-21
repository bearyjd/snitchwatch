# Blocklist load warning (#178)

Expose the daemon’s aggregate memory-budget and other load failures on
Blocklists using the existing diagnostics report. Keep Daemon Health’s detail
and the meaning of “Rule installed”. The daemon accepts a rule and loads its
list contents separately. The aggregate report provides no per-list attribution.

- Add a plain-text property to the daemon health model and bind it at the
  Blocklists page. Clear it on zero counts, legacy reports, and bridge session
  loss.
- Exercise the real QML model and page with positive counts, recovery, and an
  older report. While the warning is active, send a same-count rule action
  update and verify that it changes the rule without clearing the warning.
- Run the GUI suite and Clippy. Use the Runbook checks for the matching Tower
  image and daemon.
