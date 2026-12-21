# Snitchwatch public launch kit

Snitchwatch is a pre-alpha Linux desktop interface for OpenSnitch. The regular
[r16.2 release](https://github.com/bearyjd/snitchwatch/releases/tag/r16.2) covers live
outbound connections, prompts and rules. The [r17 GUI candidate](https://github.com/bearyjd/snitchwatch/releases/tag/r17-candidate)
adds Host Firewall and opt-in features with compatible host services. Its
runtime acceptance is pending. The GUI needs the host bridge and OpenSnitch
daemon. Start with the [project site](https://bearyjd.github.io/snitchwatch/),
[installation guide](packaging/system-bridge-integration.md) or
[release notes](https://github.com/bearyjd/snitchwatch/releases).

## Linux community post

**Title:** Snitchwatch pre-alpha puts Linux outbound connections and firewall decisions in one window

> I’m sharing Snitchwatch, an open-source desktop interface for OpenSnitch.
> You can see which apps are connecting, decide on prompts, and review the
> rules OpenSnitch enforces. The desktop Flatpak connects to a host bridge over
> a local socket and has no network permission.
>
> The download needs a compatible host bridge and OpenSnitch daemon. Our
> documented system setup targets Bazzite and compatible immutable Fedora
> images. If you already run that setup, I’d like to hear whether you can find
> a connection and trace it back to a rule.
>
> [Screenshots and setup](https://bearyjd.github.io/snitchwatch/) · [Early-adopter feedback](https://github.com/bearyjd/snitchwatch/discussions)

## KDE community post

**Title:** Feedback wanted on Snitchwatch’s Kirigami firewall interface

> Snitchwatch is a Kirigami desktop app for inspecting outbound Linux traffic
> and answering OpenSnitch prompts. I’m looking for feedback on keyboard
> navigation, small-window layouts, tray notifications and how easy it is to
> trace a prompt to a rule.
>
> The pre-alpha desktop app ships separately from its OpenSnitch daemon and
> host bridge. The website shows current screenshots, and the release page
> separates the regular bundle from the r17 test candidate.
>
> [Project and screenshots](https://bearyjd.github.io/snitchwatch/) · [KDE feedback welcome](https://github.com/bearyjd/snitchwatch/discussions)

## Bazzite and Universal Blue community post

**Title:** Early testing for the Snitchwatch system bridge and desktop GUI on Bazzite

> Snitchwatch pairs a host OpenSnitch daemon and socket-activated bridge with a
> separate desktop Flatpak. The documented starting point is the Bazzite Tower
> system profile. The packaged configuration defaults to allow.
>
> If you already run the system profile, I’m looking for reports on startup
> after reboot, tray prompts and reconnect when the bridge or daemon restarts.
> Please include the booted image reference and GUI version so we can tell
> which components you tested. The r17 desktop candidate is an opt-in test
> build with runtime acceptance pending.
>
> [Tower readiness and rollback](https://github.com/bearyjd/bazzite-tower/blob/main/docs/RUNBOOK.md#opensnitch--snitchwatch-deployment-status) · [Candidate download](https://github.com/bearyjd/snitchwatch/releases/tag/r17-candidate) · [Feedback](https://github.com/bearyjd/snitchwatch/discussions)

## OpenSnitch upstream note

**Subject:** Snitchwatch desktop frontend and system bridge for OpenSnitch

> Thank you for building OpenSnitch. I’m preparing a pre-alpha introduction to
> Snitchwatch, a Kirigami frontend that uses OpenSnitch for enforcement. Users
> currently install the UI with the Snitchwatch host bridge in our documented
> system profile. The bridge occupies the daemon’s UI connection, so our guide
> explains how to switch from opensnitch-ui.
>
> Tower carries downstream integration work for rule refresh, blocklist load
> status and daemon identity. The upstream instance-ID request remains
> separate. I’d welcome corrections to our integration description and
> feedback on keeping the boundary understandable for both projects.
>
> [Project](https://bearyjd.github.io/snitchwatch/) · [Daemon identity request](https://github.com/evilsocket/opensnitch/issues/1713) · [Integration guide](https://github.com/bearyjd/snitchwatch/blob/main/docs/packaging/system-bridge-integration.md)

## Linux press pitch

**Subject:** Snitchwatch offers a Kirigami desktop for OpenSnitch on Linux

> Snitchwatch is an open-source, pre-alpha Linux desktop app for seeing which
> applications connect outbound and deciding what they may reach. Its KDE
> Kirigami frontend reads activity and prompts from a local bridge, and
> OpenSnitch enforces the rules on the host. The desktop Flatpak has no network
> permission.
>
> The regular GUI bundle and the r17 test candidate are both public on GitHub.
> The documented system setup is aimed at Bazzite and compatible immutable
> Fedora images. I can help identify a reproducible setup if you’d like to
> test it.
>
> [Project and images](https://bearyjd.github.io/snitchwatch/) · [Downloads](https://github.com/bearyjd/snitchwatch/releases) · [Source](https://github.com/bearyjd/snitchwatch)

## Social post

> Snitchwatch is a pre-alpha Linux desktop app for inspecting outbound app
> connections, answering prompts and reviewing OpenSnitch rules. Built with
> KDE Kirigami. Requires OpenSnitch and a host bridge. Screenshots, setup and
> feedback links at https://bearyjd.github.io/snitchwatch/

## Early-adopter feedback

Use [Discussions](https://github.com/bearyjd/snitchwatch/discussions) for setup
questions, ideas and first impressions. File confirmed reproducible bugs in
[Issues](https://github.com/bearyjd/snitchwatch/issues).

In a report, include the GUI version or tag, bridge and OpenSnitch versions,
distribution or booted image reference, desktop environment and whether the
session is Wayland or X11. Give the expected result, actual result and the
shortest reproducible steps. Describe whether the feature appears in the UI
and whether the bridge reports it as available. If a source build provides a
support bundle, inspect the preview before attaching it. Redact account
names, private IPs and hostnames, DNS queries, command lines, tokens and
anything else you would keep out of a public issue.

Useful first checks include viewing a connection, creating a temporary rule
from a prompt, confirming a denied test connection and seeing the UI recover
after a host-service restart. Keep the packaged default action for initial
testing. Tower's runbook covers a later, opt-in deny trial and rollback.

## Publication order

1. Merge the reviewed docs and Pages workflow. Check the live project site,
   screenshots, release links and Discussion categories from a signed-out
   browser.
2. Start one Discussions thread for early adopters. Seed it with the setup
   requirements, privacy guidance and known differences between the regular
   bundle, candidate and main.
3. Invite the Bazzite and KDE audiences first. Resolve setup and description
   issues before a wider Linux post. Coordinate upstream separately and give
   OpenSnitch credit.
4. Send the press and social drafts once the links are live and feedback is
   manageable. Keep using the candidate label until runtime acceptance and
   a separate release promotion. Record any new installation gaps in the
   roadmap.

## Flathub feasibility

The existing Flatpak is a good starting point. Its manifest uses the KDE
runtime, AppStream metadata and a desktop entry. Its GUI reaches the system
bridge through restricted read-only mounts under `/run/snitchwatch` and
`/run/snitchwatch-auth`, with no network share. The manifest also requests
specific D-Bus names for integration, including firewalld and the optional host
scanner. These grants and the host installation path need Flathub review.

A Flathub listing would distribute the **desktop app**. The system bridge
and OpenSnitch daemon would still need a compatible host installation.
Flathub generally excludes applications whose core features depend on
host components, with case-by-case exceptions. Ask reviewers about a host
dependency exception before investing in a submission. Demonstrate first
launch on a clean host and a configured host, and document the supported
host setup. Confirm domain control for the existing app ID or discuss a
repository-based ID with reviewers.

Flathub requires a human-authored manifest and submission, and disclosure
of AI-generated material in the submitted application or packaging. A
human maintainer would need to inventory and disclose the affected parts
and approximate extent, review the permission rationale, and run the
build and lint checks. Continue offering the GitHub bundle while runtime
validation and distribution review are pending.

[Flatpak manifest](../packaging/flatpak/org.snitchwatch.Snitchwatch.system.yml) ·
[AppStream metadata](../packaging/flatpak/org.snitchwatch.Snitchwatch.metainfo.xml) ·
[Repository feasibility research](superpowers/specs/2026-07-04-flatpak-feasibility-research.md) ·
[Flathub requirements](https://docs.flathub.org/docs/for-app-authors/requirements) ·
[Flathub submission documentation](https://docs.flathub.org/docs/for-app-authors/submission)
