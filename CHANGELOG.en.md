# Changelog

[English](CHANGELOG.en.md) · [Русский](CHANGELOG.md) · [简体中文](CHANGELOG.zh-CN.md)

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
