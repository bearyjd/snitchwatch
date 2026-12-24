# GUI socket resilience

Status: in progress, 2026-12-23. Component A, bridge only.

## Problem

- `WsServer::accept` returns on the first accept error, for example when the
  process has no free file descriptor for a moment. The error is logged, the
  process keeps running, and `Restart=on-failure` never applies: no GUI can
  connect again until someone restarts the service.
- A connection that never finishes the WebSocket upgrade or the token
  handshake is kept for as long as its peer likes, and nothing limits how many
  there are.

## Change

1. A connection has `HANDSHAKE_TIMEOUT` (5 s) for the upgrade and again for
   the token. Two timers, because the upgraded socket lives in its own task.
   An authenticated session has no time limit.
2. At most `MAX_UNAUTHENTICATED` (64) connections may be waiting. The slot is
   held from accept until the token is accepted or the connection ends, so
   authenticated sessions never use one. Above that the kernel queues. One
   user may hold half of them; more from that user are closed at once.
3. Accept errors that pass (descriptors, memory, an aborted peer) are logged
   and retried after a pause, on the GUI's and the daemon's listener. Any other
   error still ends the server.
4. If the GUI or the daemon server ends without a shutdown request, the bridge
   saves its state and exits non-zero, so systemd restarts it. A stuck save
   or other blocking work can delay that exit by 8 s at most. The daemon server ends
   only once its open connections have, which the daemon does on GOAWAY.

## Not changed

Socket modes, the token, the protocol, `StartLimitIntervalSec=0`, and
descriptor limits in the unit.

## Tests

Timeouts, slot release and the cap with short real limits; a separate test
binary for descriptor exhaustion (`setrlimit` is process-wide); the exit path
in `snitchwatch-bridge-cli`.
