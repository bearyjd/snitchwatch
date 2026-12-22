# Per-app traffic accounting research

The current Traffic page shows the daemon’s last reported connection and rule
totals. The OpenSnitch feed’s `by_executable` map counts connections. The
vendored connection message lacks byte fields, and the bridge translator supplies
zero placeholders for those fields. These sources cannot distinguish a quiet
application from an application whose byte usage is unknown.
[Pinned OpenSnitch protocol](https://github.com/bearyjd/opensnitch/blob/a1353848ba1b660320e90cefea782c3fba272c00/proto/ui.proto) ·
[Bridge translator](../crates/snitchwatch-bridge/src/translator/upstream.rs)

Systemd can account IP traffic on sockets created by processes in a unit.
The unit and its invocation identify the owner and measurement lifetime.
Several executables can share a unit. Socket activation can also attribute
traffic to the socket unit. The values describe IP traffic and can exceed the
application payload because of TCP/IP overhead. Upstream systemd currently
documents IP accounting for system services only. Expect an unavailable result
from a stock user manager. The optional experiment can check whether a host
provides user-unit support through a downstream implementation.
[systemd.resource-control](https://www.freedesktop.org/software/systemd/man/latest/systemd.resource-control.html#IPAccounting=)

## Run the optional host probe

From a source checkout on a normal Linux desktop with Python 3 and an active
systemd user manager, run as your regular user.

```sh
python3 scripts/traffic-accounting-probe.py
```

The script uses a uniquely named transient user service with `IPAccounting=yes`.
It reads properties only from that unit. First, the parent sends and receives
16 KiB over its own loopback sockets while the unit is idle. Both unit counters
must stay unchanged in the same invocation. The worker then sends 256 KiB to a local
TCP listener and receives 64 KiB back. Both endpoints verify their payload.
Success requires both measured deltas to cover the corresponding payload and a
restart to produce a new invocation with both counters back at zero. The script
uses only `127.0.0.1`. It stops the service on exit, gives it a 60-second runtime
limit and uses temporary files for coordination. It requires no elevated
privileges or persistent configuration changes.
[systemd-run](https://www.freedesktop.org/software/systemd/man/latest/systemd-run.html)

An unavailable result exits with status 2. A missing property, an unset counter,
an invocation change, unexpected counter movement during the idle control, or a
delta below the known payload all prevent a successful measurement.

## Evidence and next steps

The offline fixtures pass for both directions, the idle control, missing counters
and invocation resets. The development sandbox blocked the loopback bind and access to the user
service manager. A live run on a host with user-unit support is pending. The
experiment stays within the user manager. A passing run would validate one
isolated user unit on that host. Reliable per-app usage would still
require evidence for ordinary desktop launchers, shared units, child processes,
socket activation and counter discontinuities across restarts.

```sh
python3 -m unittest discover -s scripts -p test_traffic_accounting_probe.py
```
