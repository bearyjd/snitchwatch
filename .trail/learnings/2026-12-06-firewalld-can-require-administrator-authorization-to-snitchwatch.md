---
title: Firewalld can require administrator authorization to read Saved settings
author: Snitchwatch
date: 2026-12-06
branch: feat/bazzite-host-firewall
id: l-7a68a5f1
scope: repo
status: active
src: agent
touches:
  - crates/snitchwatch-bridge/tests/packaging_shape/daemon_and_flatpak_configs.rs
  - crates/snitchwatch-kirigami/build.rs
  - crates/snitchwatch-kirigami/qml/GlobalDrawer.qml
  - crates/snitchwatch-kirigami/qml/HostFirewallEdit.qml
  - crates/snitchwatch-kirigami/qml/HostFirewallPage.qml
  - crates/snitchwatch-kirigami/qml/HostFirewallZone.qml
  - crates/snitchwatch-kirigami/qml/main.qml
  - crates/snitchwatch-kirigami/src/firewall_controller.rs
  - crates/snitchwatch-kirigami/src/host_firewall.rs
  - crates/snitchwatch-kirigami/src/host_firewall/tests.rs
---

## Decided

Refresh Live in the background and let users explicitly load Saved. Warn that reading Saved can require administrator authorization. Use the runtime default zone for the current edit context and leave Saved without a default-zone badge.

## Tried and ruled out

Reading both scopes on page entry seemed harmless in a rootless container and under an already authorized host account. An installed Flatpak in an active non-admin Bazzite 44 desktop session showed a PolicyKit dialog immediately. The bus trace tied it to the config object's DefaultZone property access. Testing further showed that config zone, service, and policy inventory methods also request the same action, so replacing only the property lookup cannot prevent surprise prompts.

## Watch out

Firewalld on this guest uses auth_admin_keep for the org.fedoraproject.FirewallD1.config action. Exercise cancellation and explicit denial with a fresh authorization context. Keep the old Saved view stale until a successful read settles, and guard against signals arriving during that read. A test of Live startup must use a regular desktop user who has no cached administrator authorization.

In the code: crates/snitchwatch-kirigami/src/firewall_controller.rs holds the explicit Saved refresh boundary, crates/snitchwatch-kirigami/src/host_firewall.rs reads getDefaultZone from the runtime interface, and crates/snitchwatch-kirigami/qml/HostFirewallPage.qml labels the user-initiated Saved read. Verified with firewalld 2.4.4 on Bazzite Stable F44.20260825.
