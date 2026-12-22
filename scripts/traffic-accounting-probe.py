#!/usr/bin/env python3
"""Optional systemd user-unit IP accounting experiment using only loopback."""
import argparse
from dataclasses import dataclass
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import time
import uuid

SENT = 256 * 1024
RECEIVED = 64 * 1024
CONTROL_BYTES = 16 * 1024
MAX_U64 = (1 << 64) - 1
PROPERTIES = ("IPAccounting", "IPIngressBytes", "IPEgressBytes", "InvocationID")


class Unavailable(Exception):
    """The host did not provide the measurements required by the experiment."""


@dataclass(frozen=True)
class Sample:
    invocation: str
    ingress: int
    egress: int


def sample(output):
    props = dict(line.split("=", 1) for line in output.splitlines() if "=" in line)
    invocation = props.get("InvocationID", "")
    if props.get("IPAccounting") != "yes" or not re.fullmatch(r"[0-9a-f]{32}", invocation):
        raise Unavailable("accounting or unit invocation unavailable")
    if invocation == "0" * 32:
        raise Unavailable("unit invocation unavailable")

    def counter(name):
        raw = props.get(name, "")
        if not re.fullmatch(r"[0-9]{1,20}", raw) or int(raw) >= MAX_U64:
            raise Unavailable(f"{name} unavailable")
        return int(raw)

    return Sample(invocation, counter("IPIngressBytes"), counter("IPEgressBytes"))


def measure(before, after):
    if before.invocation != after.invocation:
        raise Unavailable("unit restarted during the transfer")
    received = after.ingress - before.ingress
    sent = after.egress - before.egress
    if received < RECEIVED or sent < SENT:
        raise Unavailable("counter deltas did not cover both known payloads")
    return received, sent


def check_idle(before, after):
    if before.invocation != after.invocation:
        raise Unavailable("unit restarted during the idle control")
    if before.ingress != after.ingress or before.egress != after.egress:
        raise Unavailable("idle unit counters changed during parent-only loopback traffic")


def check_reset(after, fresh):
    if after.invocation == fresh.invocation:
        raise Unavailable("restart did not produce a new invocation")
    if fresh.ingress or fresh.egress:
        raise Unavailable("fresh idle invocation did not reset both counters to zero")


def systemd(*command):
    env = {**os.environ, "LC_ALL": "C"}
    try:
        return subprocess.run(command, env=env, capture_output=True, text=True,
                              timeout=8, check=True).stdout
    except (FileNotFoundError, subprocess.CalledProcessError, subprocess.TimeoutExpired) as exc:
        detail = (getattr(exc, "stderr", None) or str(exc))
        if isinstance(detail, bytes):
            detail = detail.decode(errors="replace")
        summary = detail.strip().splitlines()
        raise Unavailable(summary[0] if summary else str(exc)) from exc


def wait_for(path):
    deadline = time.monotonic() + 8
    while not path.exists():
        if time.monotonic() >= deadline:
            raise Unavailable("timed out waiting for the loopback worker")
        time.sleep(0.025)


def receive_exact(conn, size, value):
    deadline = time.monotonic() + 4
    remaining = size
    while remaining:
        conn.settimeout(max(0.001, deadline - time.monotonic()))
        chunk = conn.recv(min(remaining, 65536))
        if not chunk or chunk != value * len(chunk) or time.monotonic() >= deadline:
            raise Unavailable("loopback payload verification failed")
        remaining -= len(chunk)
    conn.settimeout(4)


def parent_transfer(listener):
    """Both TCP sockets belong to the parent outside the measured unit."""
    with socket.create_connection(listener.getsockname(), timeout=4) as client:
        server, _ = listener.accept()
        with server:
            client.sendall(b"C" * CONTROL_BYTES)
            receive_exact(server, CONTROL_BYTES, b"C")
            server.sendall(b"D" * CONTROL_BYTES)
            receive_exact(client, CONTROL_BYTES, b"D")


def worker(directory, port):
    (directory / "ready").touch()
    wait_for(directory / "transfer")
    with socket.create_connection(("127.0.0.1", port), timeout=4) as conn:
        conn.sendall(b"S" * SENT)
        receive_exact(conn, RECEIVED, b"R")
    (directory / "done").touch()
    # Keep the accounting unit alive until the parent snapshots it.
    time.sleep(25)


def experiment():
    if os.geteuid() == 0:
        raise Unavailable("run this experiment as a regular desktop user")
    unit = f"snitchwatch-traffic-probe-{uuid.uuid4().hex}.service"

    def snapshot():
        return sample(systemd("systemctl", "--user", "show", "--all",
                              *(f"--property={name}" for name in PROPERTIES), unit))

    with tempfile.TemporaryDirectory(prefix="snitchwatch-traffic-") as tmp:
        directory = Path(tmp)
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen(1)
            listener.settimeout(4)
            try:
                systemd("systemd-run", "--user", "--quiet", "--collect", f"--unit={unit}",
                        "--property=IPAccounting=yes", "--property=RuntimeMaxSec=60s",
                        sys.executable, str(Path(__file__).resolve()),
                        "--worker", tmp, str(listener.getsockname()[1]))
                wait_for(directory / "ready")
                idle_before = snapshot()
                parent_transfer(listener)
                before = snapshot()
                check_idle(idle_before, before)
                (directory / "transfer").touch()
                conn, address = listener.accept()
                with conn:
                    conn.settimeout(4)
                    if address[0] != "127.0.0.1":
                        raise Unavailable("loopback peer verification failed")
                    receive_exact(conn, SENT, b"S")
                    conn.sendall(b"R" * RECEIVED)
                wait_for(directory / "done")
                after = snapshot()
                ingress, egress = measure(before, after)

                for marker in ("ready", "transfer", "done"):
                    (directory / marker).unlink()
                systemd("systemctl", "--user", "restart", unit)
                wait_for(directory / "ready")
                check_reset(after, snapshot())
            finally:
                try:
                    systemd("systemctl", "--user", "stop", unit)
                except Unavailable as error:
                    print(f"Unit stop could not be confirmed ({error}). The unit has a 60-second lifetime limit.",
                          file=sys.stderr)

    print("Idle unit counters stayed unchanged during the parent-only loopback control.")
    print(f"Verified loopback ingress {ingress} bytes and egress {egress} bytes for one user unit.")
    print("Both counters returned to zero on a new invocation of that unit.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", nargs=2, help=argparse.SUPPRESS)
    args = parser.parse_args()
    try:
        if args.worker:
            directory, port = args.worker
            worker(Path(directory), int(port))
        else:
            experiment()
    except (Unavailable, OSError) as error:
        print(f"Unavailable: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
