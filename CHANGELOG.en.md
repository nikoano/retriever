# Changelog

[English](CHANGELOG.en.md) · [Русский](CHANGELOG.md) · [简体中文](CHANGELOG.zh-CN.md)

## 1.0.1

- The `generate-mobileconfig` command uses the `io.github.nikoano.retriever` project prefix for both the SmartDNS profile identifier and its DNS settings identifier.

## 1.0.0

- GitHub Actions builds [Retriever for Android](android/README.en.md#installation-and-updates). GitHub Releases includes one `retriever-android.apk` for ARM64 and x86-64 with a checksum and a Cosign signature. The APK version matches the release.
- Tagged builds sign the APK with a [persistent key](android/README.en.md#persistent-key-for-github-actions) from GitHub Secrets when configured. Without secrets each build gets a new temporary key.

## 0.38.0

- Linux now includes a [terminal interface](docs/en/install.md#terminal-interface) via `retr tui`, a YAML wizard via `retr setup` and interactive installation via `install -i`. The TUI provides service controls, logs, diagnostics, charts and a view of Hub agents.
- `retr env` configures several tools at once, with 16 clients, 16 templates, the Hub catalog, change review and undo.
- When adding an upstream, the Desktop and TUI wizards keep environment references in automatically populated `via` lists.

## 0.37.0

- [Dev tools](desktop/README.en.md#dev-tools) in Desktop shows current client settings and proposed changes in the form. Passwords and tokens are masked.
- Docker CLI supports IPv4 and IPv6 CIDR exclusions and an option to configure HTTP and SOCKS5 together on a single mixed port.

## 0.36.0

- [Hub](docs/en/management.md#service-catalog-for-desktop) publishes mirror and proxy addresses using dedicated reader tokens with per-reader service lists.
- [Desktop](desktop/README.en.md#hub-catalog) can refresh and compare addresses on demand and select a service for a client or template. Writing tool settings requires confirmation.

## 0.35.0

- [Desktop](desktop/README.en.md#dev-tools) adds pnpm, Yarn 2+, Bun, uv, Cargo, Go, NuGet, Composer, RubyGems and Bundler. Undo tracks related settings across multiple files.
- [Templates](desktop/README.en.md#templates) generates server, container and Kubernetes configuration, Poetry commands and proxy variables. Exporting secrets requires confirmation.

## 0.34.0

- [Desktop](desktop/README.en.md#dev-tools) adds Dev tools for Docker CLI, Gradle, Maven, pip, npm and Git. Enter addresses manually or copy them from a profile.
- Review individual settings and choose replacements before writing. Encrypted Desktop settings keep the latest backup per tool.

## 0.33.0

- The `check` command warns when a [meeting platform](docs/en/configuration.md#turnrelaymeetinglink) adapter is missing. Concurrent requests share a login timeout and can retry after five seconds.
- The [WebRTC test](docs/en/load-test.md#webrtc) covers two participants exchanging messages through a bridge, packet loss and a participant leaving. VK and Telemost connections by invitation remain unavailable.

## 0.32.0

- VPN preparation pins the [meeting session](docs/en/configuration.md#turnrelaymeetinglink) endpoint and transport. A different endpoint or protocol requires restarting VPN.
- Desktop rejects meeting URLs as subscription sources. Invitations from subscriptions are saved as standalone profiles. A warning indicates a missing platform adapter.

## 0.31.0

- The core shares concurrent [meeting access](docs/en/configuration.md#turnrelaymeetinglink) requests, handles network changes and closes connections when a meeting ends. Temporary outages trigger a delay. A refusal or a closed meeting stops automatic requests.
- Telegram Doctor checks `turnUdp` listeners even when there are no regular upstreams. Draft validation remains offline.

## 0.30.0

- [provider and meetingLink](docs/en/configuration.md#turnrelaymeetinglink) replace `turnRelay.credentials`. Retriever no longer sends invitations or tokens to an external HTTPS issuer. Static TURN still uses `address` and `auth`.
- Invitations can be stored and edited in profiles. Connections require an authorized platform adapter. Bundled applications do not include one and report this without attempting direct connections.

## 0.29.2

- Planned [TURN credential expiry](docs/en/configuration.md#turnrelaycredentials) no longer increases the SSH reconnect delay. This reduces reverse forwarding downtime during frequent credential rotation.

## 0.29.1

- The [TURN receiver](docs/en/configuration.md#turnrelay) releases cancelled TCP streams even if the local service stays silent. Graceful shutdown lets active transfers finish within `shutdownTimeout`.
- A network change invalidates an in-progress handshake. TURN connection failures now affect UDP fallback. The client signals QUIC closure before temporary credentials expire.
- TUN filters TURN and credential service endpoints by protocol. UDP reassembly frees expired fragments even when only short packets follow.

## 0.29.0

- [meetingLink](docs/en/configuration.md#turnrelaycredentials) accepts Yandex Telemost invitations. The link goes only to the selected HTTPS service. The profile shows the provider name. This does not grant access to Yandex TURN or media servers.
- Added a [local DataChannel test](docs/en/load-test.md#webrtc) with two processes and packet loss. WebRTC is only used in tests.

## 0.28.0

- Desktop, Android and iOS import [TURN upstreams](docs/en/configuration.md#turnrelay). The preview shows the TURN server, receiver and credential service. Mobile profiles with a credential service support manual changes to the meeting link.
- VPN pins the TURN and credential service endpoints. Windows and Linux restrict TURN to the selected protocol and port. Upstream UDP support is evaluated independently.

## 0.27.0

- Use `credentials` instead of a static password in [turnRelay](docs/en/configuration.md#turnrelay). Retriever requests temporary access from the configured HTTPS service and accepts credentials only for the selected TURN endpoint and transport.
- An optional `meetingLink` passes a manually supplied VK Calls invitation to the credential service. That service must support the integration. A link alone cannot connect Retriever directly to VK.

## 0.26.0

- [turnRelay](docs/en/configuration.md#turnrelay) supports SSH with reverse forwarding, HTTP(S), SOCKS5 and VLESS TLS without Vision or REALITY. On the VPS, `tcp` opens streams to a fixed address. Choose `socks5` for SOCKS5 with UDP.
- The receiver and local UDP listener release their ports before restarting on a profile change.

## 0.25.0

- The [turnUdp and turnServer](docs/en/configuration.md#turnrelay) listeners forward UDP through TURN to a fixed service on a VPS. The client can connect to TURN over UDP, TCP or TLS.
- Use `turn-keypair` to generate Ed25519 keys for mutual authentication. The `doctor` command checks the connection to the receiver and `health` checks local UDP ports.

## 0.24.0

- Added [`httpsRelay`](docs/en/configuration.md#httpsrelay) for networks with RKN/TSPU allowlists. A reachable HTTPS relay you control can connect to OpenSSH, HTTP(S), SOCKS5 over TCP or VLESS TLS without Vision. The relay is off by default.
- VPN pins the first server. TLS and SSH host key verification remain enabled. Only configured fallback upstreams remain eligible when the relay fails. CONNECT does not carry UDP.
- YAML, ENV, the schema and the Telegram wizard support relay settings. Link and QR imports show both endpoints. A change of relay in a subscription requires selecting the connection again.
- Packets with damaged IPv4 headers no longer consume TUN UDP queue slots. Windows VPN routes explicitly disable publication and address autoconfiguration.
- Android now explicitly excludes app data from cloud backup and device transfer. The selected app counter uses the interface locale.
- Enable `multilingual_notes` when dispatching Release to include Russian, English and Simplified Chinese descriptions with documentation links pinned to the release tag.

## 0.23.0

- The [iPhone and iPad client](ios/README.en.md) adds full-tunnel VPN through Packet Tunnel, on-demand connections and a local proxy on the shared Rust core. Installation requires an Apple-signed build.
- Added link, YAML and QR import, Keychain profiles, upstream checks, statistics and an optional Agent with the `monitor` role. The extension receives only the selected VPN connection.
- Desktop now uses `tree-sitter-yaml` for syntax highlighting. Removed `syntect` and `bincode`.

## 0.22.1

- Fixed OpenSSH reverse forwarding with `localhost`. Canceled requests and closed reverse channels now wake the SSH queue. A passive Agent channel no longer prevents pool expansion for user traffic.
- TUN limits queued inbound UDP datagrams, including during SOCKS5 setup. Fixed IPv4 and IPv6 timeouts, failover and cache lifetimes in DoH. SmartDNS checks cached DB-IP data for completeness and stops background refresh on shutdown.
- The mirror recognizes npm packages whose names end in `.tgz`, resolves relative links against the final URL after redirects and avoids caching mutable URL-encoded indexes. For known metadata, dedicated sources wait for a free processing slot before connecting.
- Fixed trial profile validation with an inherited Hub, SSH input in the Telegram wizard, metrics history after recovery and charts after a failed refresh.
- Desktop reset clears unsaved preferences and SSIDs. Fixed import of Host exclusions, paths containing `#` and Base64 subscriptions with a UTF-8 BOM.
- Android keeps the selected profile when opening a notification, honors always-on VPN after restart and warns about removed apps. Fixed rapid stop and start handling.
- CLI environment fields override whole sections and invalid encodings are reported without printing values. Installation updates stop if the service status check fails.

## 0.22.0

- [Retriever Desktop](desktop/README.en.md#vpn-on-macos) — A macOS build with a VPN system extension supports a full tunnel through one remote upstream. It requires Developer ID signing and macOS approval. The standard DMG omits VPN.

## 0.21.0

- [Retriever Android](android/README.en.md) adds VPN, split tunneling and a local proxy. Transfer an upstream from Desktop by link, QR code or YAML.
- Profiles are encrypted using Android Keystore. Enter the Hub address and token on the phone to enable monitoring.
- Hub totals include TCP connections and bytes transferred through TUN.

## 0.20.1

- [Desktop](desktop/README.en.md) rejects stale saves and deletions when Wi-Fi switches profiles. The tray respects pending VPN changes. macOS preserves trailing spaces in network names.
- New Linux profile stores use separate keys. A reset preserves access to other stores, including legacy v1 profiles. VPN recovery cleans up routes even after an nftables reload. With app rules, queries to the tunnel’s system DNS addresses use the VPN by default.
- Backported the fix for RUSTSEC-2026-0724 to the GPUI-compatible zbus branch. Linux packaging retries tool downloads and prints their URLs.
- `check` validates files in Agent trial profiles, SSH reverse targets, the directory for GeoIP downloads and unexpected fields on `direct` and `tls.mode: off`.
- Dedicated OCI sources return the next page link. Rewritten npm metadata respects HTTP preconditions. SOCKS5 UDP control connections respect proxy backoff.
- Telegram splits long alert lists and offers upstreams from the selected trial profile. Switching listeners preserves Agent history. Fixed dashboard loading in CRLF builds and duplicate SSH socket counts in the load test.

## 0.20.0

- [Retriever Desktop](desktop/README.en.md) on Linux and Windows can route selected apps, domains and subnets through the VPN or send them directly. Existing settings keep the full tunnel.
- Allowed direct connections can continue when the VPN server is unreachable. If the local TUN device stops, the kill switch blocks traffic until the VPN recovers or is turned off.

## 0.19.0

- [Retriever Desktop](desktop/README.en.md) on Linux and Windows now supports system-wide VPN through TUN and Wintun with domain and subnet routes.
- VPN mode enables a kill switch and supports network recovery after network changes. Use `--restore-vpn` to remove rules left by an interrupted session. VPN mode is off by default.

## 0.18.0

- The shared core now supports [TUN](docs/en/tun.md) for IPv4 and IPv6. On Linux, `retriever tun` uses an existing interface and upstream chains from a profile. Configure OS routes and system DNS separately.
- Domain and CIDR rules select the TCP and UDP route. Port 53 uses DoH. If different domain routes share one IP, new connections to it are blocked until the conflict expires.
- TUN sends regular UDP only through the first upstream, which must be `direct` or SOCKS5 with UDP ASSOCIATE. SSH, HTTP(S) and VLESS do not carry datagrams. Existing SOCKS5 and `mixed` listener behavior is unchanged.

## 0.17.1

- Telegram bot controls now use inline buttons. Only `/start` and `/menu` open the main menu. When entering a value or importing YAML, the wizard treats text beginning with `/` as data. Use the Cancel button to exit input mode.
- Navigation updates the current message. You can go back to the previous wizard question. Notifications, files and background task results arrive separately.

## 0.17.0

- Desktop shares a single connection through `retriever://` or a QR code and imports `socks5://` and `vless://`. Preview the protocol and address before adding an inactive profile.
- HTTPS subscriptions check connectivity before updating the selected upstream. A failed refresh preserves the previous configuration.
- The Telegram `/qr` command sends a QR code for one upstream from a personal draft after confirmation. Links and QR codes can contain a password, UUID or SSH private key.
- The `generate-mobileconfig` command creates a SmartDNS profile for iPhone and iPad using DoH or DoT.

## 0.16.2

- The Windows MSI wizard asks for confirmation before installing or upgrading, shows version information and offers to launch the app. Running the same MSI again lets you repair or uninstall it.
- Minimizing on Windows keeps the window on the taskbar. Restoring from the tray preserves its maximized state.

## 0.16.1

- Windows Installer now installs, updates and removes Retriever Desktop on Windows. To migrate, quit from the tray and uninstall the old EXE installation. Choose No to keep your data, then install the MSI.
- The built-in updater verifies the checksum manifest with Cosign and checks the MSI SHA-256. Use `retriever-desktop-windows-amd64-portable.exe` for portable use and separate Windows service management.

## 0.16.0

- The new `type: mixed` listener accepts SOCKS5 and HTTP with CONNECT on one port. Both protocols share the same route and credentials. Non-loopback addresses require authentication.

## 0.15.1

- GitHub Actions builds Desktop for Linux and Windows by default. Enabling macOS in the Release workflow requires both Intel and Apple Silicon DMGs for publication.
- On macOS, Desktop skips updates without a DMG for the current processor.

## 0.15.0

- The Hub Telegram bot now offers client controls under `/instances`. The Agent grants access locally. The default `monitor` role keeps the existing behavior without polling for jobs.
- The `diagnostics`, `control` and `admin` roles add route checks, SSH reconnection, listener switches and trials of preconfigured local profiles. Changes require confirmation. The Agent's rollback timer keeps running when connectivity is lost.
- Added roles, intervals and local profiles to configuration, JSON Schema and YAML/ENV examples. The web dashboard remains read-only.

## 0.14.0

- Each Retriever instance can run as a Hub, an Agent or both. Agents report over HTTPS through selected upstreams and keep serving clients if the Hub becomes unavailable.
- The dashboard now has an instance selector. Telegram adds `/instances`, detail views and notifications. Remote statistics are read-only and history stays in the Hub's memory.
- With `management.agent.wakeSsh: false`, reports use an existing SSH session and let the pool go idle. YAML and ENV examples cover the Hub and two Agent setups.

## 0.13.0

- Fixed `retriever health` to check every additional mirror port. Health checks and startup validation share one list of addresses.
- Added `retriever generate-schema` for YAML editors. The CLI, Telegram and Desktop share field definitions. The core now handles disabling listeners in Desktop profiles. Existing configuration syntax is unchanged.
- Unified OCI handling and metadata traversal across mirrors. Ambiguous authentication challenges with duplicate parameters are rejected. The PyPI HTML parser rewrites links in tags and preserves text, comments and scripts.
- Prometheus metrics use TextEncoder and omit empty metric families. SSH and other streams share byte accounting. SmartDNS no longer parses DoH queries twice.
- Desktop uses clap for application and installer arguments. Windows reads the network name using the Native Wi-Fi API, which may require location permission.
- UUID generation and parsing use the uuid crate. Hyphens are still required.

## 0.12.0

- Added dedicated HTTPS sources on separate hosts or ports with anonymous, service or client authentication upstream. The shared mirror remains read-only.
- Clients can explicitly be allowed to publish via OCI, Maven, Gradle, npm, PyPI, Cargo, NuGet and RubyGems. Dedicated sources bypass the disk cache.
- Added source settings to the Telegram wizard, an annotated `examples/values.yaml` and tests for configuration, hosts, ports, credentials and publishing against local HTTPS servers.

## 0.11.0

- Desktop now shows 24-hour charts, SSH pools and individual sessions, TLS certificate expiry, SmartDNS, UDP and mirror cache counters even when the web dashboard is off. The web dashboard and JSON endpoint also support a `1m` range.
- After sleep or a local IP change, Desktop and the Windows service check SSH sessions, clear DNS caches and retry delays, and resume Telegram polling. Healthy connections stay open.
- The Telegram wizard supports an SSH agent or a private key passphrase for SSH upstreams and checks for conflicting fields. Telegram reports now include UDP counts in both directions and more SSH pool metrics.
- GitHub Actions now checks documentation links, translations, examples and versions.

## 0.10.1

- Desktop checks system network requirements before switching listeners. It attempts to restore the previous configuration on startup or save errors. Failed network restoration no longer blocks Stop or Quit.
- A cold trial starts in temporary mode. Telegram follows the selected upstream on permanent profile changes. Switching Wi-Fi profiles keeps unsaved YAML drafts in memory.
- Shutdown during configuration changes and rollbacks respects `shutdownTimeout`. Managed instances stop reporting readiness before draining active channels.
- Update checks and downloads run in the background. The updater waits for the auto-connect profile and verifies signatures again offline. On Windows, service shutdown and EXE registration rollback now wait for the corresponding operations to finish.
- Configured `fixed` and `helm` paths take priority over matching GitHub Releases paths. DNS and DoH try another resolver on `SERVFAIL`. HTTPS totals include failed handshakes.
- The Release workflow compares server and Desktop versions before creating a tag.

## 0.10.0

- Added [Retriever Desktop](desktop/README.en.md) for Windows, Linux and macOS with Rust and GPUI Kit. It includes a setup wizard, YAML editor, encrypted profiles, tray controls, per-listener switches and statistics. A temporary Telegram configuration can be saved as a new profile.
- System proxy and DNS integration are opt-in. Assign profiles to Wi-Fi networks, check an upstream IP, copy client settings and launch applications with proxy variables.
- SSH clients now support encrypted private keys and SSH agents. Host key verification remains mandatory.
- The server CLI and Desktop share the `retriever_core` library. Existing Linux commands, configuration files and the server image remain supported.
- Added EXE, DEB, RPM, AppImage and DMG builds, updates with signed checksum verification, a standalone Windows service and a Linux GUI test in CI.

## 0.9.1

- Shutdown waits for active reverse SSH channels within the shared `shutdownTimeout`. A second signal ends the wait.
- Reloads preserve connections when YAML fields change order or defaults become explicit. Changes to routes, credentials and key files still take effect. `check` detects overlapping addresses on the same port, including `0.0.0.0` and `127.0.0.1`.
- SSH reconnect confirmations in Telegram show the upstream name. Reconnect buttons expire when the configuration changes.
- `health` checks TCP listeners through procfs without opening connections or adding errors to traffic statistics. The dashboard now labels CPU and RSS charts correctly.
- The mirror routes Gradle plugin marker POM signatures and checksums to the same registry as the POM. Relative Helm chart paths starting with `github/` or `releases/` retain their source.
- CI runs Chromium tests, exercises service commands with the compiled CLI and requires at least 85% Rust line coverage.

## 0.9.0

- Run [multiple listeners](docs/en/configuration.md) with separate ordered `via` lists in one process. Ports using the same SSH upstream share its pool. Anonymous access to non-loopback SOCKS5 requires explicit `auth.enabled: false`.
- Added an embedded read-only [dashboard](docs/en/dashboard.md) with charts and tables for listeners, upstreams and SSH sessions. The endpoints are `/stats` and `/stats.json`. Credentials are optional.
- [Telegram](docs/en/telegram.md) and Prometheus report statistics by listener and upstream name. The bot has its own route. Doctor checks each route. Applying or reverting settings preserves connections on unchanged routes.
- Added [Kubernetes examples](docs/en/deploy.md#multi-ssh) for four NodePorts on a single Deployment. The installer passes ShellCheck 0.9.0 on Ubuntu 24.04.

## 0.8.0

- [Telegram](docs/en/telegram.md) can run Doctor on each draft upstream on demand and runs it before every application. If all configured upstreams fail, services keep running unchanged. Partial failures are reported before confirmation.
- Services switch in the background. A timed trial returns to the previous working configuration. The keep button cancels the timer and keeps the new configuration in memory.
- [REALITY](docs/en/vless.md) checks for loops back to its listener and closes website connections after one minute of inactivity. VLESS backs off after a failed TCP connection to the server. Statistics distinguish all four VLESS modes. CI checks them with Xray-core and sing-box.
- Generate credentials via `retr uuid`, `retr reality-keypair` or the Telegram configuration menu.
- [Updates](docs/en/install.md) can use a trusted local binary or an HTTPS mirror of a release directory. Only one update can run at a time.

## 0.7.0

- Five [built-in websites](docs/en/https.md) with 10 pages per language in English, Russian and Simplified Chinese. Each includes a catalog, illustrations, articles and a calculator. Set `http.site.theme` or `RETR_HTTP__SITE__THEME`, or keep `http.site.directory` for custom files.
- The [VLESS client and server](docs/en/vless.md) support TLS and REALITY with or without Vision. All four combinations were tested with Xray-core and sing-box in both directions. Run `retriever licenses` for the beam license notice.
- The [Telegram wizard](docs/en/telegram.md) supports themes, REALITY and Vision. New [YAML and ENV examples](examples/configs/README.en.md) cover each mode.
- [Load tests](docs/en/load-test.md) cover all built-in sites, HTTPS CONNECT and four VLESS combinations.

## 0.6.0

- The [HTTPS proxy](docs/en/https.md) can serve a public static site and authenticated HTTP CONNECT on one port. HTTPS upstreams accept a private certificate authority via `caFile`.
- Added a [VLESS client and server](docs/en/vless.md) for TCP over TLS with certificate verification. Tested interoperability in both directions with Xray-core and sing-box.
- In [Telegram](docs/en/telegram.md), use `/config` to build a draft from a template or import YAML, validate it, try it on the server and restore startup settings. Switching closes active connections. The bot keeps its original permissions and route.
- After confirming in a private chat, administrators can download the startup configuration, temporary configuration and their own draft with all secrets included. Telegram may retain messages and documents after a restart clears the temporary configuration in Retriever.

## 0.5.1

- [Telegram](docs/en/telegram.md) reports individual list and GeoIP status via `/sources`. It tracks successful checks and observed changes separately. Manual refreshes run in the background with separate timeouts for each stage.
- `/why` checks TLS on an IP eligible for the selected route. Telegram, list refreshes and GeoIP downloads no longer affect client dial statistics. SNI transfer failures are now counted.
- Added [SmartDNS deployments for Compose and Kubernetes](docs/en/deploy.md#smartdns) with YAML and environment configurations, client access controls and persistent storage.
- The [DNS load test](docs/en/load-test.md) now exercises A and AAAA routing with GeoIP and CIDR overrides.

## 0.5.0

- [SmartDNS](docs/en/smart-dns.md) can run as a resolver without `rules` or `publicIp`. Optional plain DNS supports UDP and TCP on port 53. DNS and SNI have separate client IP and CIDR access lists.
- [Routing rules](docs/en/routing.md) now use `default`, `direct` and `proxy`. They support domains, IPv4 and IPv6 networks, countries, 21 built-in profiles and five groups. Replace itdog aliases with explicit URLs in `sources`. Move legacy `include` to `proxy.domains` and `exclude` to `direct.domains`. Check overlapping rules against the new precedence.
- GeoIP updates run only when country rules are configured. Retriever supports DB-IP Country Lite, custom HTTPS sources and local CSV files, and retains the last valid download.
- The [Telegram bot](docs/en/telegram.md) reports instance status and explains domain routing. It supports alerts, refreshing rules, clearing caches and reconnecting SSH. Statistics stay in memory. The bot is disabled by default.
- Added DNS and SNI counters and a [DNS load test](tests/load.en.md).

## 0.4.0

- Added [SmartDNS](docs/en/smart-dns.md) for Android and other DoT and DoH clients. DNS requires no login. The SNI proxy forwards TLS for selected domains on TCP port 443. DoH, automatic certificate issuance and an HTTPS mirror with a separate hostname can share this port.
- SmartDNS rules support profiles, subdomains, local and remote lists, additions and exclusions. Lists refresh without restarting. Failed updates preserve the last working copy.
- [Shared DNS settings](docs/en/configuration.md#dns) replace `mirror.dnsOverHttps` from local build 0.3.1. SmartDNS and the mirror with a remote exit now use DoH by default. Direct mirror connections use system DNS. Modes `doh` and `system` override this behavior for all services.
- Added DNS failover, custom servers, additional resolvers and exclusions. [YAML and environment examples](examples/configs/README.en.md#smartdns) cover standalone and shared deployments.

## 0.3.1

- Set `mirror.dnsOverHttps` to enable [DNS over HTTPS](examples/configs/mirror-doh.yaml). DNS requests and downloads use the same exit. The mirror verifies that the resolved IPs are public before connecting. The system resolver remains the default. `retr doctor` uses the mirror’s DNS settings.
- Fixed pagination for OCI tag lists. The `rel="next"` link points back to the mirror and preserves the registry prefix or containerd’s `ns` parameter.
- Different `Accept` headers no longer create duplicate cache entries for the same OCI resource addressed by digest. GitHub Releases assets can now be cached by tag. Files from `fixed` sources require an explicit lifetime from the origin or a configured `cache.ttl`.
- `retr health` checks that [reverse SSH forwards](docs/en/ssh.md) are registered, including configurations without local ports. Run it as the service user in the same Linux network namespace.
- CI starts the built image on amd64 and arm64 with both Compose and both Kubernetes configurations. The README now uses the service account to check an installed configuration.

## 0.3.0

- Added [SOCKS5 UDP ASSOCIATE](docs/en/udp.md) for direct connections and external SOCKS5 proxies. UDP is off by default. To enable it, set `socks.udp: true` and configure a compatible upstream.
- [Prometheus metrics](docs/en/metrics.md) are available at `/metrics` on a separate port. They cover connections, traffic, upstream connection attempts, the SSH pool and the cache. Enable them with `metrics.listen`, `RETR_METRICS__LISTEN` or `--metrics-listen`.
- The SSH pool now takes latency, channel setup time, queueing, transfer rate, traffic volume and repeated disconnects into account. [Benchmarks](docs/en/ssh.md#testing-pool-settings) supported keeping the original limits.
- Tested [multiple usernames on one host](docs/en/sources.md#multiple-usernames-on-one-host) with seven clients. Published interoperability results for [FRP](docs/en/frp.md) and [VLESS + REALITY + Vision](docs/en/vless.md) using separate programs. Neither transport is built into this release.

## 0.1.4

- The SSH client and server accept keys and trust lists as file paths or text via `privateKeyContent`, `hostKeyContent`, `knownHostsContent` and `authorizedKeysContent`. Retriever parses multiline values from YAML and environment variables in memory without temporary files.
- The client accepts a verified server public key in `serverHostKey`. If this field, `knownHosts` and `knownHostsContent` are all omitted, it uses the process account’s `~/.ssh/known_hosts`. The connection requires a trusted key.
- The new key fields in `RETR_UPSTREAMS` and `RETR_SERVER` support variable substitution. Added [YAML and environment examples](examples/configs/README.en.md) and tests for connections without key files.

## 0.1.3

- On SIGTERM or Ctrl+C, Retriever stops accepting connections and waits for active transfers, including SSH channels, to finish. The default timeout increased from 5 to 30 seconds. Set it with `shutdownTimeout`, `RETR_SHUTDOWN_TIMEOUT` or `--shutdown-timeout`.
- Installation commands now download `install.sh` from GitHub Releases. Rerunning the release workflow completes its own draft or restores the `latest` tag without replacing published assets.
- Pinned Rust in `rust-toolchain.toml`. CI checks dependency licenses, matching YAML and environment examples, certificate issuance and renewal with Pebble, and release retries using local stand-ins.
- Added English guides, bug report and feature request forms, reproducible load tests and memory measurements for processing Helm, npm and PyPI indexes.

## 0.1.2

- The SSH client rejects `knownHosts` files containing OpenSSH markers, including `@revoked`. The guide now protects trust files from writes by the service account. Transient errors when accepting connections no longer shut down every listener.
- A connection failure at one destination no longer routes unrelated requests through a backup upstream. The `health` command checks local tunnels without connecting to their destinations. Configuration validation detects conflicting automatic TLS listeners for the same domain.
- Responses from authenticated mirrors now disallow reuse by external caches. Fixed handling of conditional requests and repeated `Connection` headers.
- Limited upstream idle time and concurrent metadata downloads. The cache recovers from missing or truncated files. Eviction no longer sorts every entry.
- The installer validates the configuration as the service user and rolls back setup if the initial check fails. It protects unrelated binaries from replacement and verifies downloaded binaries when Cosign is installed.
- The `latest` image tag updates only after the highest stable version has been published successfully.

## 0.1.1

- Replaced the libraries for automated certificate issuance and duration parsing. Removed `chrono` and `humantime` from the dependency tree. SSH and cache settings retain their existing formats.
- In TLS `auto` mode, new certificates use ECDSA P-256 keys. Cached P-384 certificates and ACME account keys remain usable after the upgrade. Renewal starts two thirds of the way through the certificate’s lifetime, including for certificates valid for less than ten days.
- Updated `sha2` and `base64` while preserving compatibility with existing cache filenames and OCI checksums.

## 0.1.0

- One binary runs SOCKS5, an HTTP proxy with CONNECT, local and remote TCP forwarding, an SSH server and a read-only artifact mirror. Services can share a dynamic SSH pool.
- The mirror supports OCI registries, Helm, Maven, Gradle, npm, PyPI, Cargo, Go Modules, NuGet, RubyGems, Composer, APT, APK, DNF and GitHub Releases. Files stream by default. The optional disk cache accepts a size limit, a TTL or both.
- TLS supports automatic issuance through ACME and user-provided certificates. The mirror and proxies use separate credentials.
- The Linux amd64 and arm64 installer supports systemd, OpenRC, named instances, upgrades with rollback and removal that preserves data.
- Fixed startup and status checks for OpenRC services. Pinned a [russh revision](https://github.com/Eugeny/russh/pull/887) to prevent memory growth when channels close.
- Added YAML and environment variable configurations for Docker Compose and Kubernetes. Kubernetes stores nonsecret settings in a ConfigMap and the password and TLS key in a Secret.
