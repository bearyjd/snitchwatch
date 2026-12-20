# IP research actions — research and implementation plan

## IPv4 browser verification — 2026-12-20 UTC

Fresh logged-out Chromium contexts used only the public fixture `8.8.8.8`.
Neither successful lookup required an account, API key, CAPTCHA, form submission,
or scan. All providers default off. IPv6 and packaged portal dispatch remain
unverified. The terms and quota caveats in the original catalog still apply.

- Hurricane Electric returned HTTP 200 HTML at `https://bgp.he.net/ip/8.8.8.8`
  without a redirect. The first attempt timed out waiting for the DOM. One retry
  rendered the report under the title `8.8.8.8 - bgp.he.net`. A separate fresh
  context confirmed the `8.8.8.0/24` prefix and AS15169 in the report.
- `https://rdap.org/ip/8.8.8.8` redirected to
  `https://rdap.arin.net/registry/ip/8.8.8.8`. ARIN returned HTTP 200
  `application/rdap+json` with network range `8.8.8.0`–`8.8.8.255`.
  Both services receive the fixture. Other addresses may redirect elsewhere.
- AbuseIPDB remains preview-only pending manual verification and intended-use
  review. Its [terms](https://www.abuseipdb.com/legal) prohibit automated
  access, so this check sent no request to the lookup route.

## Original proposal

Status: proposal only; researched 2026-12-19 on `docs/ip-research-actions`. No feature code, builds, or runtime tests are part of this task.
Evidence: repository inspection plus live web searches and page retrieval. Browser retrieval is not an interactive, logged-out browser acceptance test. **UNVERIFIED** means not established, not necessarily unsupported. Proposed behavior below is a design recommendation, not a claim that it already exists.

## Summary and recommendation

Add one **Research…** action and precise **Copy IP / Copy hostname** actions to concrete destination rows. Research opens a provider chooser and then an explicit disclosure preview; only **Open in browser** sends the selected indicator. Keep all external providers disabled until individually enabled. Ship a small curated catalog, not automatic enrichment, embedded web pages, API credentials, or a combined reputation score.

Prioritize Hurricane Electric for network context and AbuseIPDB for existing reports; offer rdap.org as an explicitly labeled intermediary for registration data. GreyNoise and Shodan are optional existing-report links. Keep unverified routes unavailable until acceptance checks pass. Later add direct-to-RIR RDAP and offline ASN, separately: direct RDAP is still a network disclosure, while offline ASN can be genuinely local.

The reusable precedents are NetLimiter's copy/search context actions, Arkime's typed configurable links, and Security Onion's separation of links from analyzers (sources below). No daemon, firewall rule, or connection-capture change is needed for the MVP.

## Repository fit: what exists today

- `README.md` documents pending-dialog reverse DNS and opt-in RDAP via rdap.org, including the GUI Flatpak's network isolation. `docs/CODEMAPS/gui.md`, `docs/geo-city-data.md`, and `packaging/flatpak/README.md` provide the relevant architecture/data/packaging context.
- `crates/snitchwatch-kirigami/qml/ConnectionRow.qml` has `rowId`, `sourceSession`, display `host`, and group identities (`groupLevel`, `groupKey`, `groupParentKey`, `groupProcessKey`). Levels are app 0, domain 1, host 2, connection 3. Its visible `groupActionsButton` currently serves group headers; right-click opens the shared menu.
- `qml/ConnectionsPage.qml` owns `connectionActions`. `qml/ConnectionActions.qml` uses `snapshot(row)`, `show()`, and `valid()` to capture a target and anchor the menu outside recyclable delegates. It checks bridge/session/row lifetime and closes on relevant changes. Existing Copy host/IP/port items use captured details, but are hidden for headers and rules-only menus.
- `src/connections_model/queries.rs::row_details_json()` reads the store by row ID; details contain `dstIp`, `dstHost`, `dstPort`, `processPath`, and `hostKey`. Display labels and a group key must not be mistaken for a canonical destination IP.
- `qml/ClipboardCopy.qml`, `src/clipboard.rs`, and native `setClipboardText` already copy captured plain text. `qml/GeoDatabaseSettings.qml` already opens fixed HTTPS links through `Qt.openUrlExternally()` and reports dispatch failure.
- `src/settings.rs` persists default-false `rdap_enabled`; `src/settings_controller.rs` exposes `rdapEnabled`; `qml/DiagnosticsPage.qml` provides its disclosure/switch. `src/insight/client.rs` contains `InsightSource`, `RealInsightSource`, `RdapInfo`, `InsightResult`, a four-second timeout, reverse DNS, rdap.org HTTPS fetching, and session caching. `src/insight_model.rs` invokes this for pending connections. This is not a general connection research UI.
- `src/geo/mod.rs` / `src/geo/resolver.rs` provide offline `SharedResolver`, `CountryLookup`, `GeoPlace`, and `MmdbLookup`. Existing private/local classification is not a complete external-disclosure filter. `packaging/geo/` bundles db-ip country data; country/city fields do not provide ASN ownership.
- `packaging/flatpak/org.snitchwatch.Snitchwatch.system.yml` deliberately omits `--share=network`; GUI↔bridge transport uses Unix sockets. The manifest grants display/IPC/device and specific D-Bus/socket access, not general network access.

Paths beginning `qml/`, `src/`, or `tests/` below are relative to `crates/snitchwatch-kirigami/`, unless otherwise stated.

## Market survey

These products were researched through documentation, not installed and exercised. Version-specific or historical evidence is identified explicitly.

| Tool | Lookup and presentation | Mechanism / lesson / evidence |
|---|---|---|
| Little Snitch | Monitor displays IPs, alternative names and geography using local databases. v7 Research Assistant explicitly submits connection/process information for explanation. | Local enrichment plus opt-in remote research, not an IP verdict. Copy the disclosure step, not transmission of process metadata. [Monitor](https://help.obdev.at/littlesnitch7/monitor-overview), [v7 research](https://developer.obdev.at/resources/documentation/littlesnitch7/alert-research-assistant). |
| Portmaster | Built-in country/ASN/owner metadata; FAQ suggests who.is, VirusTotal and BGPView for further research. | Local metadata; integrated browser menu is **UNVERIFIED**. A recommended service can later disappear. [Architecture](https://docs.safing.io/portmaster/architecture/core-service/privacy-filter/), [FAQ](https://docs.safing.io/portmaster/faq). |
| GlassWire | Advises pasting suspicious hosts into VirusTotal; integrated Analyze targets apps/files and supports opt-in automatic analysis with an API key. | Manual host website lookup differs from API file reputation. [Host advice](https://www.glasswire.com/malware/), [quickstart](https://www.glasswire.com/quickstartguide/). |
| OpenSnitch UI | VirusTotal plugin can analyze IP/domain/checksum on a new popup; configuration supplies API key, quotas and timeout. | Configured automatic API enrichment, not proof of default-on behavior. Plugin GUI configuration was WIP in cited releases. [Releases](https://github.com/evilsocket/opensnitch/releases), [maintainer configuration](https://github.com/evilsocket/opensnitch/discussions/1533). |
| LuLu | VirusTotal button researches executable hash; v4.0.0 switched it to a default-browser report after API-key deprecation. | Explicit click-out; IP lookup **UNVERIFIED**. Copy keyless browser handoff, distinguish hashes from IPs. [Product](https://objective-see.org/products/lulu.html), [v4 release](https://github.com/objective-see/LuLu/releases/tag/v4.0.0). |
| Wireshark | Resolved Addresses uses captured names and optional external reverse DNS; local MaxMind databases enrich endpoints with geography/ASN. | Separate observed names, network resolution and offline data. [Names](https://www.wireshark.org/docs/wsug_html_chunked/ChStatResolvedAddresses), [GeoIP](https://wiki.wireshark.org/HowToUseGeoIP/). |
| TCPView | Resolves addresses to names at startup; menu/toolbar switches numeric/name display. | DNS resolution; built-in reputation links **UNVERIFIED**. Do not copy automatic resolution for this feature. [Microsoft](https://learn.microsoft.com/sysinternals/downloads/tcpview). |
| Process Explorer | VirusTotal checks image/DLL hashes when enabled; results link to reports. | File-hash reputation, not IP intelligence. Current precise UI and IP pivots **UNVERIFIED**; evidence is historical. [Microsoft announcement](https://techcommunity.microsoft.com/blog/Sysinternals-Blog/updates-process-explorer-v16-0-psping-v2-01/726014). |
| NetLimiter | Connection History context menu offers Copy IP, Google map, and “Ask web (Google) about IP.” | Closest consumer precedent: explicit copy/browser actions on a connection. [Manual](https://netlimiter.com/docs/user-gui-client/child-windows/connection-history). |
| Fing | DNS Lookup accepts an IP/domain and runs after Start; supports standard/custom DNS server. | Explicit resolver tool; remote-IP reputation menu **UNVERIFIED**. [DNS tool](https://help.fing.com/hc/en-us/articles/26046025825436-Tools-DNS-Lookup), [feature matrix](https://help.fing.com/hc/en-us/articles/14408571757852-Fing-Features-by-Tier). |
| Security Onion / SOC | Clicking values offers internal Hunt/Correlate/PCAP and Google/VirusTotal; Cases Analyze runs configured type-compatible analyzers. | Distinguishes browser pivots from credentialed APIs such as GreyNoise/VirusTotal. Avoid “run all” disclosure. [Alerts](https://docs.securityonion.net/en/2.4/alerts.html), [Cases](https://docs.securityonion.net/en/2.4/cases.html). |
| Arkime | Configurable Value Actions attach to fields/categories; examples include VirusTotal IP/host/URL links. WISE separately aggregates/caches intelligence. | Copy typed templates; do not turn click-out actions into automatic WISE-style enrichment. [Settings](https://arkime.com/settings), [WISE](https://arkime.com/wise). |
| Zeek / consuming dashboards | Intelligence Framework matches supplied indicators and emits `intel.log`; indicator metadata can carry reference URLs. | No universal Zeek dashboard pivot menu established: **UNVERIFIED**. Security Onion supplies one documented consumer UX. [Zeek framework](https://docs.zeek.org/en/v6.2.1/frameworks/intel.html). |

## Provider catalog and terms

`{ip}` is a canonical eligible IPv4/IPv6 literal; `{host}` is an independently validated hostname; substitutions are component-encoded. No provider receives port, app name, executable path, session ID, or full connection history. Templates are candidates, not promises of route stability. “No key” describes a browser link, not permission to scrape its results. No numeric API quota is treated as an anonymous browser entitlement.

**Default OFF for every external provider** means it must be enabled individually, and every launch still requires preview/confirmation. “Hold” means researched but not shipped as a working preset until the stated gap is resolved. Local copy and existing offline geography remain available.

| Provider / purpose | URL template or local mechanism | Key / anonymous usefulness / login | Terms, rate constraints, source; proposed status |
|---|---|---|---|
| IANA bootstrap | `https://data.iana.org/rdap/ipv4.json`, `https://data.iana.org/rdap/ipv6.json`; select base locally, append `ip/{ip}` | No indicator sent to IANA when obtaining whole registries; no key for published files. Not a report website. | Use longest-prefix match, HTTPS entries only. [IPv4](https://data.iana.org/rdap/ipv4.json), [IPv6](https://data.iana.org/rdap/ipv6.json), [RFC 9224](https://www.rfc-editor.org/rfc/rfc9224.html). Download quota **UNVERIFIED**; later bundled/cacheable bootstrap, no automatic lookup. |
| Direct RIR RDAP / Whois replacement | ARIN `https://rdap.arin.net/registry/ip/{ip}`; RIPE `https://rdap.db.ripe.net/ip/{ip}`; APNIC `https://rdap.apnic.net/ip/{ip}`; LACNIC `https://rdap.lacnic.net/rdap/ip/{ip}`; AFRINIC `https://rdap.afrinic.net/rdap/ip/{ip}` | Public base endpoints verified in IANA; ordinary JSON lookup needs no configured API key. All-five live anonymous success **UNVERIFIED**; APNIC retrieval failed here. | [Bootstrap](https://data.iana.org/rdap/ipv4.json), [query format](https://www.rfc-editor.org/rfc/rfc9082.html). [ARIN terms](https://www.arin.net/resources/registry/whois/tou/), [RIPE reasonable-use policy](https://docs.db.ripe.net/RIPE-Database-Acceptable-Use-Policy/), [AFRINIC RDAP](https://www.afrinic.net/whois-rdap), [LACNIC bulk authorization](https://www.lacnic.net/innovaportal/file/676/2/solicitud-rdap-en.pdf). Current numeric quotas and APNIC/LACNIC/AFRINIC ordinary-query terms **UNVERIFIED**. OFF, later; preserve returned notices and honor throttling. |
| rdap.org | `https://rdap.org/ip/{ip}` | No configured key; documented redirect to responsible RDAP service, typically JSON. | An extra recipient, not local/direct RIR. Operator states aggregate network/user-agent statistics and Cloudflare IP-based rate limiting; no fixed allowance established. [Service/privacy](https://about.rdap.org/). OFF, MVP candidate with intermediary warning. |
| Hurricane Electric ASN/BGP | `https://bgp.he.net/ip/{ip}` | No key/login needed for retrieved IPv4 report; IPv6 route **UNVERIFIED**. | [Public report](https://bgp.he.net/ip/1.1.1.1), [toolkit](https://bgp.he.net/). Browser quota and explicit deep-link/automation terms **UNVERIFIED**. OFF, MVP candidate; existing data only, no looking-glass action. |
| BGPView | Historical candidate `https://bgpview.io/ip/{ip}` | Current report/key/login availability **UNVERIFIED**; site inaccessible during retrieval. | A downstream project reports permanent shutdown November 26, 2025; primary confirmation **UNVERIFIED**. [Incident](https://github.com/MISP/misp-warninglists/issues/318). OFF / hold; do not ship a known-questionable preset. |
| Team Cymru ASN | `https://whois.cymru.com/cgi-bin/whois.cgi` (form); no verified prefilled GET template | Public form; documented no-cost DNS/WHOIS interfaces, no API key setup. Not offline. | Excessive individual WHOIS queries can be null-routed; no numeric safe quota established. [Service](https://www.team-cymru.com/ip-asn-mapping), [form](https://whois.cymru.com/cgi-bin/whois.cgi). OFF / later; do not spawn a shell WHOIS client. |
| AbuseIPDB reputation | `https://www.abuseipdb.com/check/{ip}` | No key/login for retrieved basic report; enhanced functions require account. API requires key. | [Report](https://www.abuseipdb.com/check/8.8.8.8), [API quotas/429](https://docs.abuseipdb.com/api/v2), [terms](https://www.abuseipdb.com/legal): automated website access/scraping restricted; Free/Individual plans exclude commercial use, Basic+ required. No numeric browser allowance established. OFF, MVP candidate subject to intended-use review. |
| VirusTotal | `https://www.virustotal.com/gui/ip-address/{ip}`; `/gui/domain/{host}` | Keyless browser candidate; rendered anonymous report/login **UNVERIFIED** (JS shell). API requires key. | [Search](https://docs.virustotal.com/docs/searching), [public API restrictions](https://docs.virustotal.com/reference/public-vs-premium-api), [service use](https://docs.virustotal.com/docs/how-it-works). Public API has commercial/business-use restrictions; these are not browser-link permissions. Browser allowance/commercial workflow **UNVERIFIED**. OFF / hold for browser check and terms review. |
| GreyNoise | `https://viz.greynoise.io/ips/{ip}` | Limited report retrieved anonymously; old `/ip/` redirected to `/ips/`. Limited anonymous API also exists; account tiers differ. | [Report](https://viz.greynoise.io/ips/8.8.8.8), [community access](https://docs.greynoise.io/docs/using-the-greynoise-community-api). Some account usage shared across UI/API; anonymous numeric allowance **UNVERIFIED**. [Terms](https://www.greynoise.io/terms) restrict use scope/redistribution and allow suspension for abuse. OFF, optional preset after acceptance. |
| Shodan | `https://www.shodan.io/host/{ip}` | Existing report retrieved without account/key. Main host API needs key/Membership; do not conflate InternetDB with it. | [Report](https://www.shodan.io/host/8.8.8.8), [API guide](https://help.shodan.io/developer-fundamentals/looking-up-ip-info), [terms](https://static.shodan.io/legal/terms.html): automated access restricted; reuse requires attribution; academic/research access noncommercial. Numeric browser quota **UNVERIFIED**. OFF, optional existing-report preset; no rescan. |
| Censys | `https://platform.censys.io/hosts/{ip}` | Vendor documents limited anonymous access; exact rendered route inaccessible here, **UNVERIFIED**. API uses account PAT. | [Quickstart](https://docs.censys.com/docs/platform-quickstart-guide), [vendor route evidence](https://pkg.go.dev/github.com/censys/cencli@v1.2.1/internal/pkg/censyscopy), [API](https://docs.censys.com/reference/get-started), [UI/API credits](https://docs.censys.com/docs/platform-credits-free-starter). Scripted access belongs on API; anonymous quota **UNVERIFIED**. [Legacy decommission](https://docs.censys.com/changelog/upcoming-changes-to-legacy-search-data-and-apis). OFF / hold; avoid legacy search host. |
| urlscan archived scans | `https://urlscan.io/search/#{query}`; encode complete `ip:{ip}` or `domain:{host}` expression | Search UI accessible; fragment-driven anonymous results **UNVERIFIED**. Minor unauthenticated API quotas documented; key recommended. | [Search syntax](https://urlscan.io/docs/search/), [API](https://docs.urlscan.io/pages/api-intro), [limits](https://docs.urlscan.io/pages/api-rate-limits), [terms](https://urlscan.io/terms/): personal use; commercial endeavors require approval; quotas/backoff and redistribution restrictions apply. UI also limited; anonymous number **UNVERIFIED**. OFF / hold; archived search only, never submit scan. |
| Cisco Talos | `https://www.talosintelligence.com/reputation_center/lookup?search={ip}` (or `{host}`) | Vendor documents IPv4/IPv6/hostname lookup; rendered route/login and public API key policy **UNVERIFIED**. | [Lookup scope](https://support.talosintelligence.com/docs/rep-overview/), [Cisco links manual](https://www.cisco.com/c/en/us/td/docs/security/secure-firewall/management-center/admin/770/management-center-admin-77/analysis-external-tools.pdf). [Terms](https://support.talosintelligence.com/terms-of-service/): personal noncommercial monitoring of your network, 10 queries/minute per IP/subnet, cookies required; no automated reputation retrieval/scraping. OFF / hold. |
| AlienVault OTX / LevelBlue | `https://otx.alienvault.com/indicator/ip/{ip}`; candidate `/indicator/domain/{host}` | IP page returned loading shell; anonymous utility and domain route **UNVERIFIED**. API needs DirectConnect key/account. | [IP route](https://otx.alienvault.com/indicator/ip/8.8.8.8), [vendor SDK](https://github.com/AlienVault-OTX/OTX-Node-SDK), [EULA](https://www.levelblue.com/legal/otx-eula-terms): free end-user use noncommercial, redistribution/commercial exploitation restricted; submissions grant broad rights. Current numeric quotas **UNVERIFIED**. OFF / hold. |
| crt.sh certificate history | `https://crt.sh/?q={host}` | Candidate keyless domain query; live availability/login **UNVERIFIED**, retrieval failed. Not generic IP reputation. | [Vendor source](https://github.com/crtsh/certwatch_db/blob/master/fnc/web_apis.fnc), [site](https://crt.sh/). Authentication/rate/terms **UNVERIFIED**. OFF / hold; no wildcard expansion by default. |
| SecurityTrails passive DNS | `https://securitytrails.com/domain/{host}/dns` | Anonymous result/login boundary **UNVERIFIED**; no verified IP browser template. API requires APIKEY. | [API overview](https://docs.securitytrails.com/docs/overview), [monthly/account rate quotas](https://docs.securitytrails.com/docs/quotas-rate-limits). Browser allowance/full terms **UNVERIFIED**. OFF / hold; hostname only. |
| DNSDumpster | `https://dnsdumpster.com/` only; no verified passive prefilled report URL | Landing form accessible; result login and “Start Test” side effects **UNVERIFIED**. API needs account/key. | [FAQ](https://dnsdumpster.com/about-faq/), [API limits](https://dnsdumpster.com/developer/). API documents one request/two seconds; FAQ permits commercial data use with attribution. Anonymous browser allowance **UNVERIFIED**. OFF / hold; exclude test/submission actions. |
| Reverse DNS | No website template: explicit PTR request through system resolver, or display already-observed hostname locally | No service API key; resolver/authoritative servers can learn the query. No guarantee of a PTR or truthful name. | IPv4 reverse namespace and PTR: [RFC 1035](https://www.rfc-editor.org/rfc/rfc1035.html); IPv6 `ip6.arpa`: [RFC 3596](https://www.rfc-editor.org/rfc/rfc3596.html). Resolver-specific policy/limits **UNVERIFIED**. OFF / later; current observed hostname copying needs no query. |
| Offline ASN | Local ASN MMDB import, no lookup URL | No per-IP disclosure; acquisition may need account/license. | GeoLite ASN provides ASN/organization in MMDB/CSV; updates/licensing have obligations. [Format](https://dev.maxmind.com/geoip/docs/databases/asn/), [data guidance](https://dev.maxmind.com/geoip/geolite2-free-geolocation-data/), [EULA](https://www.maxmind.com/en/geolite/eula). Redistribution entitlement **UNVERIFIED**; later prefer user import pending license review. |

## Privacy design and threat model

**Assets:** connection destinations, internal names, application identity, browsing interests, and user control over disclosure. **Trust boundaries:** daemon-supplied data → GUI; GUI → desktop portal/browser; browser → provider/CDN/redirects; custom template → URL builder; imported database → parser.

| Threat | Required design response | Residual limitation |
|---|---|---|
| Passive monitoring becomes outbound tracking | No network calls on expansion, selection, hover, preview, provider enablement, or startup; no prefetch, remote favicons, analytics, telemetry, or “research all.” | Explicit browser navigation still discloses the indicator. |
| Provider correlates a destination with user identity | Preview exact initial URL, provider hostname, indicator type/value, and known intermediary. State it may reveal a connection association, source IP, and browser/account context. Send only one indicator. | Websites may load third parties or redirect after handoff; Snitchwatch cannot promise the initial host is the sole recipient. |
| Internal IP/name leakage | Central Rust eligibility gate shared by built-in/custom/browser/future RDAP/PTR paths; no user-template bypass. No automatic hostname resolution to decide eligibility. | Public-looking split-DNS names can still be private; hostname exports need separate explicit choice and warning. |
| Untrusted row/template becomes command or navigation injection | Typed parsing; HTTPS-only fixed authority; no shell, credentials, arbitrary scheme, control characters, or placeholder in authority. Component encoding exactly once. | User-enabled provider itself may be untrustworthy; show actual host, not just friendly name. |
| Recycled delegate changes target between preview and click | Immutable captured target plus session/row validation; a changed/disappeared row invalidates preview. Confirmation dispatches only its captured validated URL. | User may need to reopen a preview after a live update. |
| Research mistaken for a firewall verdict | Label results as external context; no auto-allow/block, risk badge, or inference that missing data means safe. | Provider observations can be incomplete, stale, or disputed. |
| Clipboard or logs leak destination | Copy only on explicit action; do not log full research URLs/indicators or add research history to support bundles. | Clipboard managers/browser history are outside app control; explain in help, not repetitive warnings. |

### Address and target policy

- Permit only canonical public unicast IPs. Deny private, loopback, link-local, CGNAT, multicast, unspecified, broadcast, documentation, benchmark and reserved ranges; fail closed for unclassified special-use addresses. Maintain an audited range table using [IANA IPv4](https://www.iana.org/assignments/iana-ipv4-special-registry/) and [IANA IPv6](https://www.iana.org/assignments/iana-ipv6-special-registry/), with explicit multicast/broadcast handling. Do not rely on the geo classifier or a private-only test.
- Minimum regression cases: `10/8`, `172.16/12`, `192.168/16`, `127/8`, `169.254/16`, `100.64/10`, `224/4`, `240/4`, `0/8`, `198.18/15`, documentation IPv4 blocks; `::`, `::1`, `fc00::/7`, `fe80::/10`, `ff00::/8`, documentation IPv6. Review globally reachable exceptions deliberately; conservative refusal is acceptable for MVP. Address meanings follow the IANA registries above.
- Normalize IPv4-mapped IPv6 and apply IPv4 policy before any export; display the normalized value being sent. Reject zone IDs and ambiguous numeric formats. Conservatively refuse transition/translation ranges until embedded-address treatment is specified; test surrounding prefix boundaries.
- A host group can represent several IPs. Offer IP research only when an explicit canonical member is selected, never the first/latest child silently. Program/domain/wildcard/aggregate rows show “Choose a connection/IP to research,” not a bulk lookup. Copying the group's label is separate from copying an IP.
- MVP hostname behavior: copy the captured `dstHost`, no new DNS. Later hostname providers accept an exact validated FQDN attached to a selected public-IP connection, with separate “Research hostname” confirmation; reject wildcard, single-label, local/special-use suffixes, control characters and address literals. Use a maintained special-use-name policy based on [IANA](https://www.iana.org/assignments/special-use-domain-names/special-use-domain-names.xhtml). An observed name is not proof of public DNS ownership. Show IDNA ASCII form and never derive it from the display label.
- Local copy remains available for private IPs/hostnames. External actions are hidden or disabled with a reason; changing templates cannot override eligibility. No automatic IP→hostname or hostname→IP fan-out.

### Consent and configuration

Persist per-provider enablement, not blanket consent. Disabled provider choices explain disclosure and can be enabled deliberately in settings; enabling sends nothing. Preview is mandatory on every launch, including custom providers. Keep this setting separate from existing `rdap_enabled`; do not silently enable pending-dialog RDAP when a browser provider is enabled.
Do not add API-key storage in MVP. A browser login belongs to the user's browser. No remote provider-catalog updates; ship reviewed definitions with releases and allow local overrides/reset. Offline geography continues without research consent.

## UX proposal

Extend `ConnectionRow.qml`'s existing action affordance to concrete connection rows and eligible host/IP drill-downs; keep one accessible “Research…” entry in `ConnectionActions.qml`, not a row of vendor logos. Preserve expand/collapse hit targets and keyboard navigation. In narrow layouts place Research and Copy in overflow; use stable object names and accessible labels.
Extend existing copy items to explicit eligible header targets; do not create a second clipboard implementation. For aggregate headers leave copy-label available with a clear label, and require a concrete member for IP copying/research. Research remains distinct from allow/block and rule creation.

```text
Program > domain > host > connection
  1.1.1.1 : 443 / TCP       [existing country]       [⋮]
    Copy IP address
    Copy hostname                  (if observed)
    Research IP…

Research IP: 1.1.1.1
  Network / ASN — Hurricane Electric     [disabled: Enable in settings]
  Reputation — AbuseIPDB                [enabled]
  Registration — rdap.org → RIR          [disabled]
  Manage providers…

Open existing report with AbuseIPDB?
  Sends: IP address 1.1.1.1
  Initial recipient: www.abuseipdb.com
  URL: https://www.abuseipdb.com/check/1.1.1.1   [Copy URL]
  This may reveal that you connected to this IP. Your browser may
  identify you, and the website may contact other services.
                                            [Cancel] [Open in browser]

Private/aggregate row: Research unavailable — choose a public IP.
```

A launch failure retains the target and provides Copy URL plus a retry button; do not retry automatically. Treat a successful Qt dispatch as “Opening browser,” not “Report loaded”: Qt documents that later browser failure is not reported. [Qt openUrlExternally](https://doc.qt.io/qt-6/qml-qtqml-qt.html#openUrlExternally-method).

## Technical design: proposed changes

| Existing or new path | Planned responsibility |
|---|---|
| Existing `qml/ConnectionRow.qml`, `qml/ConnectionActions.qml`, `qml/ConnectionsPage.qml` | Expose action affordance, extend snapshot with typed research target, and own chooser/preview outside recycled delegates. Keep `valid()` session/lifetime checks. |
| Existing `src/connections_model/queries.rs` and `src/connections_model/` | Extract canonical target from stored rows; add a typed helper for explicit group member selection. Inspect host grouping before implementation; do not parse presentation strings as IPs. |
| New `src/ip_research/mod.rs`, `target.rs`, `providers.rs`, `url_builder.rs` | Qt-free target classification, provider definitions, range policy, template validation and URL construction; deterministic errors without network. |
| New `src/ip_research_model.rs` | Narrow Qt bridge: eligible actions, prepare preview, validate captured target/config generation at confirmation; expose browser URL only after validation. No HTTP client in MVP. |
| New `qml/IpResearchDialog.qml`, `qml/IpResearchSettings.qml` | Provider chooser, exact URL disclosure, toggles and local template editing; injectable launch function for probes. |
| Existing `src/settings.rs`, `src/settings_controller.rs`, `qml/DiagnosticsPage.qml` | Versioned research settings and a settings entry. Preserve existing `rdap_enabled` migration/default/meaning. |
| Existing `qml/ClipboardCopy.qml`, `src/clipboard.rs` | Reuse native plain-text copying; no networking. |
| Existing `build.rs`, `src/lib.rs` | Register new QML and QObject modules using existing build conventions. |
| Later `src/insight/client.rs`, `src/insight_model.rs`; new `src/ip_research/rdap.rs` | Reuse source/cache boundaries, add direct bootstrap resolution and request-generation guards before reusing pending insights for changing selections. Existing completion code needs review for stale-result application. |
| Later new `src/asn/`; existing `src/geo/` and `docs/geo-city-data.md` patterns | Separate ASN schema/resolver from geographic `GeoPlace`; follow validated immutable data-generation/import pattern. No ASN inferred from country database. |
| Existing `packaging/flatpak/org.snitchwatch.Snitchwatch.system.yml` | No MVP permission changes. Any later network permission requires an explicit separately reviewed design. |

### Provider definition and URL contract

Proposed versioned, serializable definition (data model, not implementation):

```text
ProviderDefinition {
  id, display_name, category: registration | network | reputation | certificates,
  target_kinds: [ipv4, ipv6, hostname], mode: browser_existing_report,
  template, allowed_initial_origin, default_enabled: false,
  homepage_url, terms_url?, privacy_url?, evidence_urls[], verified_at,
  auth_note, availability: verified | needs_acceptance | unavailable,
  disclosure_note, known_redirect_origins[]
}
UserProviderSettings { schema_version, enabled_ids[], custom_definitions[], overrides[] }
ResearchTarget { kind, canonical_value, row_id, source_session, selection_generation }
PreparedLookup { target, provider_id, definition_generation, exact_url, initial_origin }
```

Built-in capability flags must reflect tested support, not assume every provider accepts IPv6. Unknown providers stay unavailable, even if enabled in imported settings. Custom definitions default off and clearly display “Custom / unverified.” Validate on save and again on launch; template edits invalidate open previews.
Allow exactly one supported placeholder (`{ip}`, `{host}`, or dedicated encoded `{query}` for a typed search adapter) in a path/query/fragment value. Keep provider authority constant; HTTPS only, port 443/default, no userinfo, IP-literal/local provider host, shell command, JavaScript, file URL, nested URL, control characters or unsupported placeholder. Reject ambiguous pre-encoded input; parse and reserialize with a URL library after component encoding. Bound template/input lengths and provider count.
IPv6 belongs in an encoded path/query value, not URL authority; no brackets copied from a rendered `IP:port`. Search-language quoting must precede URL encoding (urlscan gets a typed `ip:`/`domain:` expression), and raw connection data must never become a general search expression. Never navigate directly to the observed remote host.
Do not claim this validation prevents a chosen website from redirecting or resolving differently in the browser. Browser navigation is outside app enforcement; previews disclose known redirects without secretly resolving them first.

### Flatpak and later local-first lookup

Use the existing QML `Qt.openUrlExternally(validatedUrl)` route, which forwards to `QDesktopServices::openUrl`; Flatpak documents Qt portal integration for this API. OpenURI lets a sandbox request an external application to open a URI. [Qt](https://doc.qt.io/qt-6/qml-qtqml-qt.html#openUrlExternally-method), [Flatpak Qt/KDE portals](https://docs.flatpak.org/en/latest/portals.html#portal-support-in-qt-and-kde), [OpenURI](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.OpenURI.html).
The intended MVP needs **no `--share=network`**, host-spawn permission, broad D-Bus permission, or bundled browser. The host browser performs navigation. Prefer toolkit/portal dispatch over executing `xdg-open`; if a runtime fallback is necessary, prove its portal behavior first and pass a validated URL as an argument, never shell text. Packaged runtime/backend behavior is **UNVERIFIED** until manual testing; inspect portal response/error handling if Qt dispatch is insufficient.
In-process RDAP HTTPS and uncached reverse DNS **do need network access that this manifest does not grant**. The OpenURI portal does not return an HTTP response body. Adding `--share=network` would broaden GUI access; a narrowly scoped bridge/helper fetch would instead require a separate trust/API design, not permission-free reuse of the current socket. [Flatpak permissions](https://docs.flatpak.org/en/latest/sandbox-permissions.html). Recommend keeping isolation: use browser RDAP first, then make the owner choose between a constrained broker and explicit network grant before implementing an in-app result.
For direct RDAP, bundle versioned IANA bootstrap snapshots or explicitly refresh them without sending a target; longest-prefix match locally selects an HTTPS RIR base. Preview that RIR before the request. No silent fallback to rdap.org or HTTP. Do not auto-follow arbitrary referrals/redirects: allowlist RIR authorities and reconfirm a recipient change. Bound response size/depth, timeout, concurrency and redirects; validate TLS; honor 429/Retry-After; avoid unattended retries. Keep limited session-only cache keyed by normalized IP/provider, cancel stale work, and clear on consent changes. Display retrieval time and registration context, not a safety judgment. [Bootstrap standard](https://www.rfc-editor.org/rfc/rfc9224.html), [RDAP query format](https://www.rfc-editor.org/rfc/rfc9082.html).
For offline ASN, use a distinct validated MMDB reader, data version/provenance/license display, and explicit import/update controls modeled on `docs/geo-city-data.md`. Import is preferable to committing a redistributable dataset before license approval. Offline ASN adds organization/ASN context; authoritative BGP route validation and reputation scoring are out of scope.

## Testing and acceptance plan — future implementation only

No builds or feature tests run for this document. `tests/connections_overflow_toggle_qml.rs` is **absent in this checkout**; use the actual probe patterns below.

- Rust unit tests in new `src/ip_research/`: allow/deny fixtures and range boundaries; IPv4-mapped IPv6, zone IDs, malformed/ambiguous literals, multicast/CGNAT/benchmark/reserved/documentation cases; stable canonicalization; no private-address bypass through custom providers. Include ordinary public IPv4 and IPv6 positives.
- URL tests: each supported provider/kind; literal vs encoded separators, double encoding, Unicode/IDNA hostnames, controls, bogus placeholders, credentials, alternative schemes/ports, local authority, excessive length, typed search-expression injection; preview URL must equal dispatched URL byte-for-byte. Property tests should assert an accepted target cannot alter provider origin or URL structure.
- Settings tests: all external providers default off, old settings migrate without enabling anything, reset/edit/disable invalidates preview, invalid custom definitions fail closed, API keys never required/stored.
- Add `tests/ip_research_qml.rs` and `tests/probes/ip_research_probe.qml`, using `tests/connection_clarity_qml.rs`, `tests/connections_destination_pivot_qml.rs`, `tests/selectable_batch8_row_copy_qml.rs` and their real-QML harness patterns. Use injected browser dispatch and count calls; never open live sites in tests.
- Probe concrete leaf/IP-group/host-multiple-IP/domain/app/wildcard cases; exact copied IP/hostname; right-click/button/keyboard; overflow/narrow widths; focus and accessible labels; Escape/cancel; invalid session; insert/update/remove/reorder/reset between snapshot and confirmation. Reuse lifecycle expectations from `connections_delegate_reset_qml.rs`, `connections_keyboard_qml.rs`, and `connections_row_click_qml.rs`.
- Privacy negative tests: zero dispatch/network events during render/hover/expand/provider-enable/preview/cancel; exactly one browser dispatch after explicit confirmation; no bulk fan-out; disabling provider or changing template prevents an old preview launching. Feature modules have no transport dependency in MVP.
- Later RDAP fake-source tests: stale responses cannot overwrite a new selection; bootstrap longest-prefix matching for both families; 404/429/timeouts/malformed/oversized responses, prohibited redirects, cache expiry/consent reset; no production-network tests. ASN tests cover capability mismatch, corrupt files, atomic activation and missing data.
- Manual release gate: clean-profile logged-out browser checks of every shipped route with a public fixture and both claimed address families; record date, redirects, account gates, CAPTCHA, existing-report versus submission behavior, and current terms. Never use a user's captured destinations as test data.
- Flatpak release gate on KDE/Wayland and supported fallback desktop: no network permission added; portal opens browser; cancelled/no-browser/portal-failure cases recover; no shell escape or host filesystem grant. Confirm no lookup traffic from GUI on passive interaction. This is future validation, not a claim of testing today.

## Phased delivery and decision gates

1. **MVP — browser actions plus copy:** canonical public-IP target gate; extend existing row menu; captured preview; per-provider toggles; HTTPS templates/local editor; copy IP/observed hostname/preview URL; keyless existing-report browser dispatch. Start with HE, AbuseIPDB and optional rdap.org after manual acceptance. No hostname network lookup, automatic enrichment, permissions expansion or daemon change. Acceptance: QML lifecycle/privacy probes and Rust policy tests plus packaged portal smoke test.
2. **Catalog expansion:** activate only verified IPv6 routes and additional optional providers; later exact-hostname actions with special-use-name policy. Hold Censys/VT/OTX/Talos/crt.sh/SecurityTrails/urlscan until browser/terms gaps are closed; DNSDumpster remains excluded without passive existing-report semantics. Catalog changes require evidence dates, not network health probes at startup.
3. **Local-first context:** offline ASN import independently of networking; then direct RIR RDAP using a separately approved broker or sandbox permission design. Reuse insight abstractions with request-generation guards. Explicit PTR is another separately labeled network action. No native TCP WHOIS client in the default package.

## What to copy, what to avoid

Copy the typed, per-value menu pattern from Arkime; the explicit copy/search affordance from NetLimiter; local-versus-remote separation from Wireshark; and browser-versus-API separation from Security Onion (market sources above). Keep visible provenance and timestamps for future local data.
Avoid automatic popup/selection lookups, a “scan this IP” action, report/submission fallbacks, transmitting app identities, conflating file-hash reputation with IP reputation, and treating ASN/country/reputation as proof of ownership or maliciousness. Do not replace the existing country MMDB with a web geolocation service. Do not offer an “open all providers” shortcut or circumvent provider login/rate limits.

## Risks and owner questions

1. **Default catalog and consent:** approve all external providers OFF, mandatory preview, and HE/AbuseIPDB/optional rdap.org as initial candidates? Alternative is a smaller HE-only first release; no automatic lookup in either case.
2. **Sandbox boundary:** for later embedded RDAP, keep GUI network isolation with a constrained broker, accept a network permission expansion, or remain browser-only? Recommendation: stay browser-only until a separate broker design is reviewed.
3. **Scope and data licensing:** is IP-only network research plus hostname copying sufficient for MVP, with hostname-provider actions and offline ASN import later? Recommendation: yes; separately decide whether to fund/maintain a redistributable ASN dataset.
4. Ongoing maintenance: assign a catalog/terms owner and release-time logged-out browser checks. Websites, quotas, licensing and redirects change; disabled/unverified is preferable to a misleading working button.
5. Privacy limits: browser profiles, redirects and clipboard managers are outside this GUI's control. Direct RIR is data minimization, not anonymity; custom templates cannot promise a provider's conduct.
6. Group identity and UX: confirm whether host headers should open a member selector or just ask users to expand. Recommend expand/select for MVP to avoid silently choosing an IP and adding a second selection model.

## Explicit UNVERIFIED inventory

- All tools' actual installed UX on this machine; current features where the market table relies on historical/versioned documentation. Portmaster integrated click-out menu; LuLu/Process Explorer/TCPView/Fing IP-reputation menu; universal Zeek dashboard pivot menu.
- Interactive logged-out output/CAPTCHA/login boundaries for VirusTotal, Censys, urlscan fragment results, Talos, OTX, crt.sh and SecurityTrails; domain routes not independently exercised. Every provider's full IPv6 browser behavior. “No key” must not be read as “all data available anonymously.”
- BGPView primary shutdown confirmation/current operation; prefilled passive Team Cymru form URL; DNSDumpster passive existing-report URL and Start Test side effects. No scan/submission was performed.
- All five RIRs' live request success and current ordinary-query numeric limits; APNIC/LACNIC/AFRINIC ordinary-query terms; universal browser quotas and any unspecified terms/deep-link rights in provider rows. This document is not a legal approval or a scraping license.
- Full service-use/commercial/redistribution review for providers marked so, and ASN dataset redistribution rights. API access conditions do not establish browser-link rights.
- Actual Qt→portal dispatch and error behavior in the shipped Flatpak/runtime and every supported desktop; no runtime test or build performed. Direct in-app RDAP deployment architecture remains an owner decision.
- Host-header canonical IP multiplicity/helper implementation, IDNA/library selection, exact range-table maintenance mechanism, and new QObject registration details require implementation exploration. Proposed new files/APIs do not exist yet.
