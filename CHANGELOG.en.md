# Changelog

[English](CHANGELOG.en.md) · [Русский](CHANGELOG.md) · [简体中文](CHANGELOG.zh-CN.md)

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
