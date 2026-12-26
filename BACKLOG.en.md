# Retriever backlog

[English](BACKLOG.en.md) · [Русский](BACKLOG.md) · [简体中文](BACKLOG.zh-CN.md)

## Initial release

### Proxies and tunnels

- [x] Ship one self-contained Rust binary and one container image for the client, server and mirror. Apply configuration in descending order of precedence from the CLI, environment variables and YAML.
- [x] Allow SOCKS5, the HTTP proxy with CONNECT, the mirror, and local or remote TCP forwarding to run independently. Keep mirror credentials separate from proxy credentials.
- [x] Support direct connections, external SOCKS5 with remote DNS, HTTP CONNECT, HTTPS proxies and SSH. Let the mirror use the outbound transport directly. Running only the mirror must leave SOCKS5 and CONNECT disabled.
- [x] Implement the SSH client and server. Test interoperability with OpenSSH, including a mirror and a local SOCKS5 listener sharing a pool without installing Retriever on the remote server.
- [x] Use the first available upstream in the ordered list. Switch new connections on failure and recovery while preserving active streams. Distinguish upstream failures from repository responses such as 401 and 404. Allow direct fallback only when explicitly configured.

### Dynamic SSH pool

- [x] Count active TCP forwarding channels per SSH upstream and assign new channels to the least loaded connections. Limit connections, channels, concurrent handshakes and the waiting queue.
- [x] Count connections already being established as demand rises. Test 10,000 simultaneous requests, overload handling and recovery after a disconnect.
- [x] Let active channels finish when load drops. Close idle connections above the minimum after an uninterrupted `idleTimeout`. Reset the timer on reuse.
- [x] With `minConnections: 0`, avoid opening SSH connections in the background while idle, including during health checks. Keep a connection open for remote forwarding while the remote port must remain available.

### Mirror and access control

- [x] Serve all sources on one domain. Support a shared base URL and explicit paths. Keep the standard OCI `/v2/` prefix and specify the registry in the repository name when needed.
- [x] Accept a general username for unambiguous requests. Otherwise require a source-specific username or an explicit path. Reject conflicts and ambiguous registry matches based on image names alone.
- [x] Support one password through each client’s native authentication mechanism. Require authentication by default. Allow an explicit opt-out for the mirror only through the CLI, environment variables or YAML. In that mode npm and PyPI require explicit paths.
- [x] Separate mirror credentials from upstream credentials and allow only read access to configured sources. Validate destinations and redirects, prevent arbitrary forwarding and access to internal service addresses, and keep secrets out of logs and third-party requests.
- [x] Stream large files using bounded buffers. Rewrite metadata links and handle CDN redirects so clients can download artifacts through the mirror.

### Sources and real client tests

- [x] Test authentication, tags, digests, multi-architecture images, manifests, layers and partial downloads with Docker Hub, Quay, GHCR and registry.k8s.io.
- [x] Accept containerd’s `ns` parameter only for allowed registries. Verify that the original image names are preserved. Provide instructions for k3s, k0s, Kubernetes with containerd, CRI-O, Docker Engine and Podman.
- [x] Support Maven Central, the Gradle Plugin Portal and Gradle Distributions, including Gradle Wrapper downloads.
- [x] Support npm and PyPI metadata and archives, including the HTML and JSON forms of the Simple API.
- [x] Support Helm HTTP repositories, indexes, chart archives and OCI routes. Test an HTTP repository with the Helm CLI.
- [x] Download an OCI chart with the Helm CLI using mirror authentication.
- [x] Deploy applications through Argo CD from both a Helm repository and an OCI registry. Verify synchronization, pod startup and service responses.
- [x] Support Cargo’s sparse index, Go Modules (GOPROXY), NuGet, RubyGems and Composer.
- [x] Support APT for Debian and Ubuntu, APK for Alpine, and RPM/DNF. Test index updates and package installation with the clients’ standard signature checks enabled.
- [x] Download GitHub Releases assets by version or `latest` by replacing GitHub’s domain with the mirror’s domain. Follow redirects within Retriever.
- [x] Provide a configurable HTTP reverse proxy for a fixed origin. The administrator defines the base URL and permitted paths. Restrict client requests to resources within that origin. Test the restrictions before enabling the feature.

### Optional disk cache for the mirror

- [x] Keep images and packages off disk by default. Expose the cache switch and limits through the CLI, environment variables and YAML. Exclude general-purpose proxies and tunnels from caching.
- [x] Require a positive size limit with LRU eviction, a TTL or both. Use one budget across all formats and clean up automatically.
- [x] Track individual OCI objects by digest. Stream objects larger than the limit without saving them. Account for concurrent and incomplete writes and handle responses of unknown size.
- [x] Prevent duplicate entries during concurrent requests. Make an object available only after the write completes.
- [x] Let concurrent cache misses share a successful download. Limit the wait to 30 seconds.
- [x] Distinguish immutable files from tags and metadata. Check the freshness of mutable data and honor HTTP caching restrictions. Verify access before serving cached data and isolate entries with different permissions.

### CLI, TLS and installation

- [x] Provide `retriever` and the `retr` symlink. Support configuration checks, sample generation, version output and readiness checks.
- [x] Implement `retr doctor` for configuration, DNS, upstream and repository connectivity, and TLS diagnostics without exposing secrets.
- [x] Support automatic certificate issuance and renewal through ACME with optional email, certificate and key files, or HTTP behind an external TLS proxy. Preserve ACME state across restarts.
- [x] Use a local Pebble ACME server to test issuance, loading the cached certificate after restart and renewal.
- [x] Replace dependencies flagged as unmaintained by RustSec. Verify SSH and cache duration formats, certificate issuance on 0.1.0, restart on 0.1.1 with the same certificate and account key, renewal and selection of the new certificate on the next restart.
- [ ] Verify public DNS and port 443 on a real domain using the Let’s Encrypt staging environment.
- [x] Build for Linux amd64 and arm64. Support single-command installation and updates through `install.sh` with SHA-256 verification on systemd and OpenRC.
- [x] Build and run the standalone binaries and OCI images for both architectures. Test installation with locally hosted release files on real systemd and OpenRC installations.
- [x] The repository owner’s published version 0.1.1 passed the [GitHub Actions build for amd64 and arm64](https://github.com/nikoano/retriever/actions/runs/51591290952). The release step was skipped.
- [x] Verified the 0.3.0 release from [GitHub Actions](https://github.com/nikoano/retriever/actions/runs/51692457684). All five SHA-256 checksums for the [release files](https://github.com/nikoano/retriever/releases/tag/v0.3.0) matched. Both binaries, the installer and `SHA256SUMS` passed [Cosign verification with GitHub OIDC](SECURITY.en.md#verifying-a-release). At the time of verification, `0.3.0` and `latest` in [GHCR](https://github.com/nikoano/retriever/pkgs/container/retriever) pointed to the same signed digest.
- [x] Manage services from the CLI with `start`, `stop`, `restart`, `status`, `logs`, `enable` and `disable`. Support the default instance and named instances via `--instance`.
- [x] Support removal through `install.sh uninstall` and offline removal through `retr uninstall`. Preserve settings and keys by default. Require `--purge` to remove Retriever’s data.

### Documentation and releases

- [x] Check the tag against the Cargo.toml version in CI. Run rustfmt, Clippy, ShellCheck and the installer tests. Schedule weekly RustSec and Dependabot checks.
- [x] Sign both binaries, the installer, SHA256SUMS and the multi-architecture OCI index with Cosign. Document [signature verification](SECURITY.en.md#verifying-a-release) and [local checks](CONTRIBUTING.en.md#local-checks).
- [x] Provide English, Russian and Simplified Chinese versions of the README with language links.
- [x] Add a [GIF with 21 dog photos](assets/retriever.gif) to the README and list [authors, sources and licenses](assets/credits.en.md).
- [x] Introduce both uses of Retriever at the top of the README. Explain that images and packages are streamed without disk storage by default and that downloads require access to the source when the cache is disabled.
- [x] Include examples for Docker, Compose, Podman, Kubernetes and host installation. Document client configuration, authentication limitations and failure behavior.
- [x] Measure load, memory and disk usage for large transfers under CPU and RAM limits.
- [ ] Compare the local measurements with a real, resource-constrained VPS.

### Local checks

- Version 0.3.0 passed checks for 37 pairs of YAML and environment configurations in sh, Bash and Compose. `promtool` 3.17.0 accepted metrics generated with live SSH and UDP traffic. The external SOCKS5 proxy for UDP was sing-box 1.14.11 on loopback. The checks included a [full load test](docs/en/load-test.md#version-030-reference-run) and a second burst of 32 channels after one minute of inactivity.

- Version 0.1.4 transferred data over SSH using keys from the environment, with no key files in the working directory. The OpenSSH tests covered `serverHostKey`, `knownHostsContent` and the user’s default file. The reverse pairing with an OpenSSH client also worked. All 35 examples passed checks with YAML, sh, Bash and Compose.

- The repository includes a [load generator](tests/load.en.md), [configuration checks](tests/config_examples.py) and [metadata memory tests](docs/en/load-test.md#memory-use-when-rewriting-metadata). Version 0.1.3 was tested for active tunnel shutdown, closing HTTP keep-alive connections and completing an SSH channel after the listener stopped accepting connections.

- The [load comparison of 0.1.1 and 0.1.2](docs/en/load-test.md) covers short connections, SSH transfers, warm cache reads and eviction when the cache is full.

- In 0.1.0, ThinLTO and symbol stripping reduced the Linux amd64 musl binary from 15.75 to 12.74 MiB. A clean build on the same host took 58.2 s, up from 55.5 s. Across three runs of 6,400 short requests over local HTTP CONNECT and SSH, median throughput rose from 3,311 to 3,525 requests/s.
- A temporary Cosign key signed the test release files and the image index in a local registry. The original files and both image tags passed verification. A modified binary failed verification.
- In an isolated container limited to one core and 256 MiB of RAM, HTTP CONNECT and SSH carried 1 GiB, then another 36.5 GiB over five minutes without errors. Sixteen clients completed 26,624 SSH transfers of 1 MiB each. Four other clients read the same 53.6 MiB Quay layer from the warm cache 200 times in total. Every transfer passed SHA-256 verification. Peak RSS was 13.1 MiB, and the cache stayed at 56,210,816 bytes. The SSH client and server shared one process. A separate process generated the load. The test ran over loopback without external network latency.

- Linux amd64 passed all 70 checks on both glibc and musl, including the [Pebble test](docs/en/configuration.md). On arm64 musl, 43 unit tests ran under QEMU and 27 host-side integration tests launched the ARM binary through QEMU. Both image variants passed `--version` and `check`.
- The installer ran on VMs with 448 MiB of RAM. Ubuntu 22.04, Debian 12 and Rocky Linux 9 used systemd. Alpine 3.22 and 3.24 used OpenRC. Tests covered two instances, service management, updates and removal. Debian and Alpine also passed rollback tests after a failed start. A local HTTPS server hosted the release files.
- With containerd 2.4.2, manifests, configurations and layers from four registries downloaded through a local HTTPS mirror with authentication.
- In an isolated K3s v1.33.6+k3s1 cluster, Argo CD 3.1.7 deployed two instances of Podinfo 6.7.1. Retriever served the charts over HTTPS and OCI using Basic Auth. Each application reached `Synced` and `Healthy`, had a ready pod (1/1) and responded on `/healthz`. The container images had been imported into the VM in advance. See the [Argo CD instructions](docs/en/sources.md#argo-cd).
- In a run of 48,000 short requests through HTTP CONNECT and SSH in one process, peak RSS reached 44.9 MiB with the published russh 0.67.1. The [channel cleanup fix](https://github.com/Eugeny/russh/pull/887) brought the peak down to 9.7 MiB under identical conditions. Four SSH connections served 16 concurrent clients. Cargo.lock pins revision `f176bac2`.
- With 1 MiB of writable tmpfs space and a 64 MiB cache budget, the client received the 53.6 MiB Quay layer with the correct checksum. No partial file remained. The next small layer was cached successfully.
- With two local Retriever processes, ten channels, a target of two channels per connection, a cap of four connections and `idleTimeout: 2s`, the SSH connection count rose from zero to four. It stayed at four during another burst one second later and returned to zero after four idle seconds.
- In one Linux amd64 musl run, a local SSH client and server transferred a 56,210,578-byte Quay layer in 5.7 s. A cache hit took 0.11 s. Both SHA-256 checksums matched. Twelve concurrent cache reads brought client RSS to about 12 MiB. Of eight simultaneous requests to an empty cache, one read from the origin and seven read from the cache. All eight checksums matched. This single-layer test excluded large indexes and cannot establish a minimum RAM requirement.

## Additional transport tests

- [x] [VLESS over TLS](docs/en/vless.md) for TCP. Tested Retriever as both client and server with Xray-core and sing-box.
- [x] [VLESS with Vision and REALITY](docs/en/vless.md) in 0.7.0. Tested both roles with Xray-core and sing-box. The earlier evaluation of the separate `xray-rs` library remains in the test history.
- [x] [FRP](docs/en/frp.md). Tested NFrp and rfrp in both directions with the official frp 0.72.1. TCP and mutual TLS tests passed for protocols v1 and v2. The Retriever mirror also worked behind a separate FRP v2 tunnel.

## Implemented in 0.3.0

- [x] The [dynamic SSH pool](docs/en/ssh.md#choosing-a-connection-under-load) accounts for RTT, channel setup time, queueing delay, transfer rate, traffic volume and disconnect frequency.
- [x] [Tested pool settings](docs/en/ssh.md#testing-pool-settings) against first-request latency, repeat bursts and memory use. Kept the range of 0–16 connections, a target of eight channels per connection and a five-minute idle timeout.
- [x] [SOCKS5 UDP ASSOCIATE](docs/en/udp.md) with explicit opt-in, source verification, idle timeouts and address limits. Direct and external SOCKS5 upstreams support UDP. SSH and HTTP CONNECT support TCP only.
- [x] [Prometheus](docs/en/metrics.md) on a separate port. Verified isolation from the mirror, TLS, Basic Auth and the exposition format with `promtool`.
- [x] [Multiple usernames on one host](docs/en/sources.md#multiple-usernames-on-one-host). Tested curl, pip, npm, Helm, Maven, Gradle and Docker. Use explicit paths and `reader` for clients that store one username per host.

## Waiting for compatible dependencies

- [ ] Switch from the pinned russh Git revision to a published version once it includes the [channel cleanup fix](https://github.com/Eugeny/russh/pull/887). Repeat the regression test and compare memory use under sustained load.
