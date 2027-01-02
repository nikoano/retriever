# Retriever

[English](README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md)

[![CI](https://github.com/nikoano/retriever/actions/workflows/build.yml/badge.svg)](https://github.com/nikoano/retriever/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/nikoano/retriever)](https://github.com/nikoano/retriever/releases/latest)
[![License](https://img.shields.io/github/license/nikoano/retriever)](LICENSE)
[![Image size (linux/amd64)](https://img.shields.io/endpoint?url=https%3A%2F%2Fgithub.com%2Fnikoano%2Fretriever%2Freleases%2Flatest%2Fdownload%2Fimage-size.json)](https://github.com/nikoano/retriever/pkgs/container/retriever)

<img src="assets/retriever.gif" align="right" width="400" alt="A slideshow of 21 dogs, starting with a Labrador retriever">

**Retriever** is an open-source networking tool. One process can run SOCKS5, HTTP and HTTPS proxies, VLESS, SSH tunnels, SmartDNS, and a mirror for container images and packages. Routing traffic through a VPS only requires [OpenSSH](#proxy-through-an-existing-ssh-server) on the server.

Apps for Windows, Linux, macOS, Android and iOS provide VPN and local proxy modes. On a server, Retriever runs as a Linux service, a standalone process or a container in Docker, Podman or Kubernetes. Setup options include a graphical app, a terminal UI, a wizard, YAML and environment variables. A Telegram bot can check routes and apply temporary settings.

<br clear="right">

[Installation](#installation) · [Quick start](#quick-start) · [Proxies and VPN](#proxies-and-vpn) · [Mirrors](#repository-mirrors) · [Dev tools](#configuring-development-tools) · [Management](#management-and-monitoring) · [Architecture](#how-retriever-works) · [Comparison](#comparison-with-other-tools) · [Reference](#reference-and-development)

<p align="center">
	<a href="assets/screenshots/en/desktop-stats.webp"><img src="assets/screenshots/en/desktop-stats.webp" width="720" alt="Retriever Desktop on Linux showing traffic over the last minute and active connections by listener"></a>
</p>

<details>
<summary><strong>More interfaces · Desktop, Android, CLI, TUI, web dashboard and Telegram</strong></summary>

**[Desktop](desktop/README.en.md)** · Overview, profiles and setup wizard

<p align="center">
	<a href="assets/screenshots/en/desktop-home.webp"><img src="assets/screenshots/en/desktop-home.webp" width="720" alt="Desktop overview with SOCKS5, HTTP and mirror listeners and their upstream"></a>
</p>

<p align="center">
	<a href="assets/screenshots/en/desktop-profiles.webp"><img src="assets/screenshots/en/desktop-profiles.webp" width="48%" alt="Saved Desktop profiles and connection import"></a>
	<a href="assets/screenshots/en/desktop-wizard.webp"><img src="assets/screenshots/en/desktop-wizard.webp" width="48%" alt="Desktop setup wizard with connection templates"></a>
</p>

**[Android](android/README.en.md)** · Local proxy and VPN app selection

<p align="center">
	<a href="assets/screenshots/en/android-home.webp"><img src="assets/screenshots/en/android-home.webp" width="240" alt="Android running a local proxy with traffic counters for the current session"></a>
	<a href="assets/screenshots/en/android-apps.webp"><img src="assets/screenshots/en/android-apps.webp" width="240" alt="Selecting Android apps for VPN routing"></a>
</p>

**CLI** · Version, configuration and listener checks

<p align="center">
	<a href="assets/screenshots/en/cli.webp"><img src="assets/screenshots/en/cli.webp" width="720" alt="CLI output for version, configuration validation and listener health checks"></a>
</p>

**[TUI](docs/en/install.md#terminal-interface)** · Main menu and live statistics

<p align="center">
	<a href="assets/screenshots/en/tui-menu.webp"><img src="assets/screenshots/en/tui-menu.webp" width="720" alt="Terminal menu for configuration, diagnostics and service management"></a>
</p>

<p align="center">
	<a href="assets/screenshots/en/tui-stats.webp"><img src="assets/screenshots/en/tui-stats.webp" width="720" alt="Terminal charts for traffic, active connections, CPU and memory"></a>
</p>

**Web dashboard** · Traffic and connection statistics

<p align="center">
	<a href="assets/screenshots/en/web.webp"><img src="assets/screenshots/en/web.webp" width="720" alt="Read-only dashboard with traffic history and listener and upstream status"></a>
</p>

**[Telegram](docs/en/telegram.md)** · Bot previews with sample data for the main menu and Hub reports

<p align="center">
	<a href="assets/screenshots/en/bot-menu.webp"><img src="assets/screenshots/en/bot-menu.webp" width="320" alt="Telegram bot preview with connection totals and management buttons"></a>
	<a href="assets/screenshots/en/bot-instances.webp"><img src="assets/screenshots/en/bot-instances.webp" width="320" alt="Telegram bot preview with Hub statistics and reports from two agents"></a>
</p>

</details>

## Installation

[Apps](#apps) · [Linux service](#linux-service) · [Binary](#standalone-linux-binary) · [Docker and Podman](#docker-and-podman) · [Compose](#docker-compose) · [Kubernetes](#kubernetes) · [Source](#build-from-source)

### Apps

Direct links point to the latest release. [Signature verification](SECURITY.en.md#verifying-a-release) requires the release tag and the exact file name from [GitHub Releases](https://github.com/nikoano/retriever/releases).

| Platform | Download or build | VPN requirements |
|---|---|---|
| Windows x64 | [MSI](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-windows-amd64.msi) · [Portable EXE](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-windows-amd64-portable.exe) | Administrator privileges and a separate [Wintun library](desktop/README.en.md#requirements-and-recovery) |
| Linux amd64 | [DEB](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-amd64.deb) · [RPM](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-amd64.rpm) · [AppImage](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-amd64.AppImage) | [TUN, IPv6, iproute2, nftables and network administration privileges](desktop/README.en.md#requirements-and-recovery) |
| Linux arm64 | [DEB](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-arm64.deb) · [RPM](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-arm64.rpm) · [AppImage](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-arm64.AppImage) | Same requirements as amd64 |
| macOS Intel and Apple Silicon | [Build](desktop/README.en.md#checks-and-builds) · [DMG in releases with Mac builds](https://github.com/nikoano/retriever/releases) | macOS 12+ and a [separate Developer ID build](desktop/README.en.md#vpn-on-macos). The standard DMG omits the VPN extension |
| Android 10+, ARM64 and x86-64 | [APK](https://github.com/nikoano/retriever/releases/latest/download/retriever-android.apk) | System VPN permission. In-place updates require the [same signing key](android/README.en.md#installation-and-updates) |
| iOS and iPadOS 16+ | [Build in Xcode](ios/README.en.md#build-and-sign) | Both the app and the VPN extension need signing. There is no prebuilt IPA |

[Desktop](desktop/README.en.md#installation) on Linux requires X11 or XWayland and a Vulkan driver. Saving profiles requires an unlocked Secret Service keyring.

### Linux service

Linux amd64 and arm64 with systemd or OpenRC support two [installation options](docs/en/install.md). Both commands run the [script](https://github.com/nikoano/retriever/releases/latest/download/install.sh) as root. The installer checks the binary’s SHA-256 and, when Cosign 3 is available, its signature. The [script’s own signature](SECURITY.en.md#verifying-a-release) can be verified separately before running it.

**One-command install.** If `/etc/retriever/config.yaml` does not exist yet, the service starts a SOCKS5 proxy on `127.0.0.1:1080` with direct internet access. Any local user can connect.

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install
```

**Interactive install.** In a terminal with a TTY, the [wizard](docs/en/install.md#terminal-interface) configures the service before its first start.

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install -i
```

The installer creates the short command `retr` if the name is free. If it is taken, `/usr/local/bin/retriever` replaces `retr` in the commands below.

### Standalone Linux binary

The binary ([amd64](https://github.com/nikoano/retriever/releases/latest/download/retriever-linux-amd64) · [arm64](https://github.com/nikoano/retriever/releases/latest/download/retriever-linux-arm64)) and [SHA256SUMS](https://github.com/nikoano/retriever/releases/latest/download/SHA256SUMS) from the same release go in one directory. This amd64 example runs a local SOCKS5 proxy until Ctrl+C. For arm64, only the file name in `bin` changes.

```sh
bin=retriever-linux-amd64
grep "  $bin$" SHA256SUMS | sha256sum -c - &&
  chmod +x "$bin" &&
  RETR_SOCKS__LISTEN=127.0.0.1:1080 RETR_UPSTREAMS='[{type: direct}]' "./$bin" run
```

### Docker and Podman

This Bash example prompts for a dedicated password and starts a mirror on `127.0.0.1:8080`. For [Podman](docs/en/deploy.md#docker-and-podman), the command uses `podman` in place of `docker`. For long-term deployments, the image can be pinned to a [verified digest](SECURITY.en.md#verifying-a-release).

```bash
(
  read -rs -p 'Mirror password: ' RETR_MIRROR__AUTH__PASSWORD
  export RETR_MIRROR__AUTH__PASSWORD
  docker run --rm --read-only --stop-timeout 35 -p 127.0.0.1:8080:8080 \
    -e RETR_MIRROR__AUTH__PASSWORD -e RETR_MIRROR__LISTEN=0.0.0.0:8080 \
    -e RETR_MIRROR__PUBLIC_URL=http://127.0.0.1:8080 -e RETR_UPSTREAMS='[{type: direct}]' \
    ghcr.io/nikoano/retriever:latest run
)
```

### Docker Compose

These Bash commands run from the repository root and start a mirror on `127.0.0.1:8080` with [environment variables](examples/compose-env.yaml). The [separate YAML configuration](examples/compose.yaml) uses `-f examples/compose.yaml`.

```bash
(
  read -rs -p 'Mirror password: ' MIRROR_PASSWORD
  export MIRROR_PASSWORD
  docker compose -f examples/compose-env.yaml up -d
)
```

### Kubernetes

[Deploying a mirror](docs/en/deploy.md#kubernetes) requires a `retriever-auth` Secret with a `password` key and a `retriever-tls` TLS Secret in the current namespace. The certificate’s domain replaces `mirror.example.com` in the [manifest](examples/kubernetes.yaml). These commands run from the repository root.

```sh
kubectl apply -f examples/kubernetes.yaml
kubectl rollout status deployment/retriever
```

Traffic goes to port 443 of the `retriever` Service with TLS intact all the way to the pod. [Pulling images on cluster nodes](docs/en/containers.md) requires separate configuration.

### Build from source

Building the Linux CLI requires rustup, a C compiler and CMake. [rust-toolchain.toml](rust-toolchain.toml) pins the Rust version. These commands run from the repository root, build the binary and start a SOCKS5 proxy on `127.0.0.1:1080`. The port must be free. After the foreground process stops, `sudo ./target/release/retriever install` installs the local build as a service.

```sh
cargo build --release --locked
./target/release/retriever check -c examples/configs/socks.yaml
./target/release/retriever run -c examples/configs/socks.yaml
```

## Quick start

[SOCKS5](#local-socks5-proxy) · [SSH](#proxy-through-an-existing-ssh-server) · [VPN](#vpn-on-desktop-and-mobile) · [Mirror](#docker-and-package-mirror) · [HTTPS proxy](#self-hosted-https-proxy) · [SmartDNS](#smartdns)

The Linux commands assume `retriever` is on `PATH` with no `RETR_*` settings left over from other runs. Commands that use `examples/` run from the repository root.

### Local SOCKS5 proxy

A fresh service installation without the wizard or an existing YAML file opens SOCKS5 on `127.0.0.1:1080` for all local users. The test returns the Example Domain page. **The default route is direct**, so the site sees the machine’s usual public IP.

```sh
curl -fsS --proxy socks5h://127.0.0.1:1080 https://example.com/
```

### Proxy through an existing SSH server

The server account needs public key authentication and TCP forwarding to the required destinations. The SSH host key must match a trusted copy.

**[Desktop](desktop/README.en.md#your-first-ssh-proxy).** Under **Setup → Proxy over SSH**, the wizard asks for the server, username, and a private key or SSH agent. Validating and starting the profile makes SOCKS5 available on port 1080 and HTTP on 3128.

**[Linux CLI](docs/en/ssh.md).** This example runs as the current user with a key loaded in the SSH agent and a verified entry in `~/.ssh/known_hosts`. In `ssh.yaml`, `ssh.example.org` and `alice` stand for the server and login. If the service already owns port 1080, this process needs a different free port.

```yaml
socks:
  listen: 127.0.0.1:1080
http:
  listen: 127.0.0.1:3128
upstreams:
  - type: ssh
    host: ssh.example.org
    username: alice
    agent: true
```

```sh
retriever check -c ssh.yaml && retriever run -c ssh.yaml
```

In either setup, this request from a second terminal goes over SSH. It fails if the server is unreachable because the profile has no direct fallback.

```sh
curl -fsS --proxy http://127.0.0.1:3128 https://example.com/
```

### VPN on desktop and mobile

**[Windows and Linux](desktop/README.en.md#vpn-on-linux-and-windows).** For the SSH profile above, stop the local Desktop services first. Under **Settings → System network → VPN mode**, select `socks` as the default VPN listener. After saving and starting the VPN, a browser with no proxy configured can open `https://example.com/`. VPN routes exclude `direct`, even as a fallback.

**[Android](android/README.en.md) and [iOS](ios/README.en.md).** Add connection accepts a QR code, link, or YAML. The saved profile offers a connectivity check that sends a request through the server. The first connection requires system permission to start the VPN. A local proxy is also available for individual apps.

Desktop exports a [connection](desktop/README.en.md#transfer-connections) under **Profiles → Share**. **Links and QR codes expose credentials in plain text.** The SSH agent example above cannot be exported. SSH on mobile requires an embedded unencrypted key and `serverHostKey`.

### Docker and package mirror

For a mirror already running in Docker, Podman, or Compose, only the `curl` checks below are needed. For a standalone mirror, this Bash example prompts for a password and uses port 8080 until Ctrl+C. The port must be free.

```bash
(
  read -rs -p 'Mirror password: ' RETR_MIRROR__AUTH__PASSWORD
  export RETR_MIRROR__AUTH__PASSWORD
  export RETR_MIRROR__LISTEN=127.0.0.1:8080
  export RETR_MIRROR__PUBLIC_URL=http://127.0.0.1:8080
  export RETR_UPSTREAMS='[{type: direct}]'
  retriever run
)
```

In another terminal, `curl` prompts for the same password. The first request checks registry API access. The second fetches package metadata from npm.

```sh
curl -fu reader http://127.0.0.1:8080/v2/
curl -fu reader http://127.0.0.1:8080/npm/lodash/latest
```

### Self-hosted HTTPS proxy

The [HTTPS proxy](examples/configs/proxy-acme.yaml) needs a domain pointing to the server. Automatic certificate issuance requires TCP port 443 to reach Retriever directly. The process needs permission to bind the port and write to a persistent `./acme` directory. The Bash example uses `proxy.example.org` as a placeholder for the actual domain.

```bash
(
  export PROXY_DOMAIN=proxy.example.org
  read -rs -p 'Proxy password: ' PROXY_PASSWORD
  export PROXY_PASSWORD
  retriever run -c examples/configs/proxy-acme.yaml
)
```

Once the certificate is ready, this client command prompts for the password and fetches a page through the proxy. The same port can also serve a [built-in site or custom static files](docs/en/https.md).

```sh
curl -fsS --proxy https://proxy.example.org:443 --proxy-user proxy https://example.com/
```

### SmartDNS

[SmartDNS](docs/en/smart-dns.md) routes selected sites through a VPS. This example requires a public DNS A record, permission to bind free TCP ports 443 and 853, and write access to `./acme`. Public TCP port 443 must reach Retriever for certificate issuance. If the HTTPS proxy already uses this port, both services can run [in one process](docs/en/configuration.md#shared-tls-port) on distinct hostnames.

In `dns.yaml`, the domain, server IP `203.0.113.10` and client public IP `198.51.100.5` are placeholders. **There is no password.** DNS and forwarding by server name (SNI) have separate access lists.

```yaml
smartDns:
  domain: dns.example.com
  publicIp: 203.0.113.10
  tls: {mode: auto, directory: ./acme}
  access: {allow: [198.51.100.5]}
  sni:
    access: {allow: [198.51.100.5]}
  rules:
    proxy:
      domains: [example.org]
upstreams:
  - type: direct
```

```sh
retriever check -c dns.yaml && retriever run -c dns.yaml
```

Once the certificate is issued, Android’s Private DNS setting takes the hostname `dns.example.com` alone (DoT). The DoH URL is `https://dns.example.com/dns-query`. From the allowed client, [`dig`](https://bind9.readthedocs.io/en/latest/manpages.html#cmdoption-dig-arg-tls) returns the server IP for `example.org`. Other domains keep their regular answers.

```sh
dig @dns.example.com -p 853 +tls +tls-ca +tls-hostname=dns.example.com +short example.org A
```

## Proxies and VPN

### Connecting applications

For the SSH example, a browser can use SOCKS5 at `127.0.0.1:1080` with proxy DNS or HTTP at `127.0.0.1:3128`. The [Desktop system proxy](desktop/README.en.md#system-proxy-and-dns) uses the first loopback HTTP or `mixed` listener without TLS or authentication. It affects apps that follow system proxy settings.

These commands use a proxy for a single invocation.

```sh
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
https_proxy=http://127.0.0.1:3128 wget -O - https://example.com/
git -c http.proxy=http://127.0.0.1:3128 ls-remote https://github.com/nikoano/retriever.git HEAD
```

### Choosing a route

| Goal | How it works |
|---|---|
| SOCKS5 and HTTP on one port | A [`mixed` listener](examples/configs/multi-mixed.yaml) accepts both protocols with shared access rules. HTTPS over HTTP uses CONNECT. |
| Multiple hostnames on TCP port 443 | The [five-hostname example](examples/configs/shared-sni.yaml) combines two Telegram WEB listeners, an HTTPS proxy, a mirror and SmartDNS. Retriever uses SNI to select the listener. |
| Separate ports for different servers | In the [four-server SSH example](examples/configs/multi-ssh.yaml), ports 1081–1084 each select one upstream. Port 1085 tries the next server if a connection fails. |
| Access to a TCP service | A [local forward](examples/configs/ssh-tunnel.yaml) exposes a remote service on a local port. A [reverse forward](examples/configs/ssh-reverse.yaml) exposes a local service on the SSH server. |
| [VLESS](docs/en/vless.md) | Client and server share a secret UUID and use either TLS or REALITY over TCP. Vision requires `flow: xtls-rprx-vision` on both ends. |
| [Split tunneling](desktop/README.en.md#split-tunneling) | On Windows and Linux, the VPN can include or exclude selected apps, domains and subnets. The kill switch blocks unintended bypasses. |
| [SmartDNS rules](docs/en/routing.md) | Rules match domains, subnets or the destination IP’s country. For selected sites, Retriever forwards TLS on TCP port 443 using the name in SNI. |

For ordinary [UDP](docs/en/udp.md) traffic such as QUIC in [Desktop VPN mode](docs/en/tun.md), the first upstream must be SOCKS5 with UDP ASSOCIATE and no `httpsRelay`. SSH, HTTP(S), and VLESS cannot carry those datagrams. Desktop can refresh a connection from an [HTTPS subscription](desktop/README.en.md#subscriptions).

## Repository mirrors

The examples use `https://mirror.example.com` as the shared mirror. Remote access requires a [domain with a trusted certificate](docs/en/configuration.md#mirror-and-tls). The `mirror.publicUrl` field holds the public HTTPS address with no path or trailing slash. The shared endpoint is read-only. By default, clients sign in as `reader` with the mirror password.

The [automatic TLS example](examples/configs/mirror-acme.yaml) needs a domain pointing to the server, TCP port 443 routed directly to Retriever, and permission to bind the port and write to a persistent `./acme` directory. This Bash example runs from the repository root with the actual domain in place of `mirror.example.com`. This step is optional for an existing HTTPS mirror.

```bash
(
  export MIRROR_DOMAIN=mirror.example.com
  read -rs -p 'Mirror password: ' MIRROR_PASSWORD
  export MIRROR_PASSWORD
  retriever run -c examples/configs/mirror-acme.yaml
)
```

### Container images

In [Docker](docs/en/containers.md#docker-engine), the first path segment after the mirror host selects the original registry (`docker.io`, `quay.io`, `ghcr.io` or `registry.k8s.io`). The `login` command checks credentials. A `pull` tests the download.

```sh
docker login mirror.example.com --username reader
docker pull mirror.example.com/docker.io/library/alpine:3.22
docker pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
```

The same full image name works in Compose’s `image` field and a Dockerfile’s `FROM` instruction. [BuildKit](https://docs.docker.com/build/buildkit/configure/#registry-mirror) also supports builder-level mirrors. [Podman](docs/en/containers.md#podman-and-cri-o) uses `podman login` and `podman pull`. CRI-O needs its own registry configuration in `registries.conf` and access to credentials.

### Pulling images in Kubernetes

**With an explicit mirror address**, the Pod needs the full image name and a [registry Secret](https://kubernetes.io/docs/tasks/configure-pod-container/pull-image-private-registry/) in its namespace. In this PodSpec fragment, `retriever-login` holds the credentials for `mirror.example.com`.

```yaml
imagePullSecrets:
  - name: retriever-login
containers:
  - name: app
    image: mirror.example.com/docker.io/library/alpine:3.22
    imagePullPolicy: Always
    command: ["sleep", "3600"]
```

**To keep the original image names in manifests**, each node that runs workloads needs the mirror settings and credentials. When contacting Retriever, containerd passes the original registry in the `ns` parameter.

| Environment | Where to configure the mirror |
|---|---|
| [Kubernetes with containerd](docs/en/containers.md#kubernetes-with-containerd) | One [hosts.toml](docs/en/containers.md#hoststoml-for-containerd-and-k0s) per registry under the CRI `config_path` directory |
| [k3s](docs/en/containers.md#k3s) and [RKE2](https://docs.rke2.io/install/private_registry) | The `mirrors` and `configs` sections in `/etc/rancher/k3s/registries.yaml` or `/etc/rancher/rke2/registries.yaml` |
| [k0s](docs/en/containers.md#k0s-with-embedded-containerd) | The embedded containerd example uses `/etc/k0s/containerd.d/certs.d` |
| [MicroK8s 1.23+](https://canonical.com/microk8s/docs/registry-private) | For Quay, `/var/snap/microk8s/current/args/certs.d/quay.io/hosts.toml` |

If the mirror fails, a node may contact the registry directly. The node and Retriever logs show [which route was used](docs/en/containers.md#verifying-the-route). [Helm](docs/en/sources.md#helm) and [Argo CD](docs/en/sources.md#argo-cd) fetch charts through the mirror. Nodes pull the images referenced in those charts.

### Packages and files

The [request path](docs/en/sources.md#endpoints) selects the source on a shared domain. For example, these user-level `.npmrc` settings take the mirror password from the `MIRROR_PASSWORD` environment variable and scope the token to `/npm/`.

```ini
registry=https://mirror.example.com/npm/
//mirror.example.com/npm/:_authToken=${MIRROR_PASSWORD}
```

For pip, the entry in `~/.netrc` (mode `0600`) is `machine mirror.example.com login reader password <password>`. On Windows the file is named `_netrc`. With both clients configured, these commands show the lodash version and download the pip package to the current directory.

```sh
npm view lodash version
python3 -m pip download --index-url https://mirror.example.com/pypi/simple/ --no-deps pip
```

| Clients | Mirror path |
|---|---|
| [Maven and Gradle](docs/en/sources.md#maven-and-gradle) | `/maven/` for Maven Central, `/gradle/` for plugins, `/gradle-distributions/` for the Gradle Wrapper |
| [npm](docs/en/sources.md#npm-and-pip), pnpm, Yarn, Bun | `/npm/` |
| [pip](docs/en/sources.md#npm-and-pip), uv | `/pypi/simple/` |
| [Cargo and Go](docs/en/sources.md#cargo-and-go) | `/cargo/` for the sparse index, `/go/` for `GOPROXY` |
| [NuGet, RubyGems, Bundler, Composer](docs/en/sources.md#nuget-rubygems-and-composer) | `/nuget/v3/index.json`, `/gems/` for RubyGems and Bundler, `/composer/` |
| [Debian, Ubuntu, Alpine, Fedora](docs/en/sources.md#system-packages) | `/debian/`, `/ubuntu/`, `/alpine/`, `/rpm/` with signature checks unchanged |
| [GitHub Releases](docs/en/sources.md#github-releases-and-fixed-sources) | Only the domain changes from `github.com` to `mirror.example.com` in release asset URLs |

Explicit URLs in lockfiles, Git dependencies and downloads from install scripts can [bypass the mirror](docs/en/sources.md#limitations).

### Private repositories and publishing

Each [dedicated source](docs/en/sources.md#dedicated-sources-and-publishing) under `mirror.sources` requires either `host` or `port`. Retriever handles HTTPS directly and uses HTTPS to reach the source. Separate hostnames require a certificate covering all names in `manual` mode. A source on a private network needs its permitted subnets in `allowedIps`.

- `anonymous` sends requests to the source without credentials. The mirror checks its own password according to `mirror.auth`.
- `service` gives everyone with the mirror password the service account’s read access.
- `passthrough` forwards the client’s credentials to the source. Retriever skips the mirror password check.

[Publishing](docs/en/sources.md#publishing) is off by default. Writes require `passthrough`, `push: true` and write access at the source. Supported formats include [Docker and Helm OCI](docs/en/containers.md#client-credentials-and-publishing), Maven, Gradle, npm, PyPI, Cargo, NuGet and RubyGems. The upstream repository stores the published artifacts.

### Disk cache

By default, Retriever streams files without writing them to disk. For repeated downloads from the shared endpoint, an optional [cache](docs/en/configuration.md#disk-cache) at the top level of the YAML accepts a size limit, a TTL or both.

```yaml
cache:
  enabled: true
  directory: ./cache
  maxSize: 2GiB
  ttl: 7d
```

Only complete, cacheable downloads enter the cache. A miss requires access to the source. Dedicated sources with `host` or `port` always bypass the cache.

## Configuring development tools

[Dev tools in Desktop](desktop/README.en.md#dev-tools) and [`retr env` on Linux](docs/en/install.md#terminal-interface) configure 16 tools. An existing mirror or proxy needs only its URL and any required credentials. No local service or Hub is required.

1. **Detect** in Desktop locates the executable and configuration. On Linux, `retr env` runs as the user who owns the settings, without `sudo`.
2. Addresses come from manual input, a profile, or the [Hub catalog](desktop/README.en.md#hub-catalog) with a read token. For Maven, for example, the mirror URL `https://mirror.example.com` and credentials are enough.
3. The wizard shows current and proposed values before writing. Replacements need confirmation. Undoing the last change skips fields edited manually since then.

| Tool | Mirror | Proxy |
|---|---|---|
| Docker CLI | — | HTTP(S), SOCKS5 for `RUN` steps and containers |
| Git | — | HTTP(S), SOCKS5 |
| Maven | Maven Central | HTTP |
| Gradle | Maven Central, Gradle Plugin Portal | HTTP, SOCKS5 |
| npm, pnpm, Yarn 2+ | npm | HTTP(S) |
| Bun | npm | — |
| pip | PyPI | HTTP(S), SOCKS5 |
| uv | PyPI | — |
| Cargo | crates.io | HTTP(S) |
| Go | `GOPROXY` | — |
| NuGet | nuget.org | HTTP |
| Composer | Packagist | — |
| RubyGems | RubyGems.org | HTTP(S) |
| Bundler | RubyGems.org | — |

The mirror for `docker pull` and `FROM` is configured separately in Docker Engine or BuildKit. [Templates](desktop/README.en.md#templates) for both, Kubernetes and other systems can be saved to files. The wizard leaves deployment to the operator.

**Credential storage.** Desktop encrypts its backups. On Linux, `retr env` stores forms and backups unencrypted in `$XDG_CONFIG_HOME/retriever/environment.json` (default `~/.config/retriever/environment.json`, mode `0600`). Tools may also store passwords in plain text.

## Management and monitoring

[Desktop](desktop/README.en.md#statistics) shows profile statistics in the app. On Linux, [`retr tui`](docs/en/install.md#terminal-interface) opens service controls, logs, statistics and diagnostics independently of Telegram. `retr setup` offers a YAML wizard and timed trials with automatic rollback. The wizard offers `$EDITOR` for targeted edits because regenerating YAML from the form discards comments.

### Testing configuration and connectivity

For a local `config.yaml`, `check` validates settings and keys offline, `doctor` sends an HTTPS request through each upstream, and `health` checks the listeners of a running instance.

```sh
retriever check -c config.yaml
retriever doctor -c config.yaml
retriever health -c config.yaml
```

For a [Linux service](docs/en/install.md), validation of `/etc/retriever/config.yaml` uses the service account and its working directory. Environment substitutions require the same variables as the running service.

```sh
sudo -u retriever sh -c 'cd /var/lib/retriever/config && retriever check -c /etc/retriever/config.yaml' &&
  sudo retr restart
sudo retr status
sudo retr logs
```

`retr update --check` checks the version without installing it. A standard `sudo retr update` requires Cosign 3. The `updates` section selects the source and route.

`sudo retr update` updates all instances. Updates can also use a [local binary or mirror](docs/en/install.md#choosing-an-update-source) when GitHub is unavailable. `sudo retr uninstall` removes the service and keeps data. Adding `--purge` also removes registered instances’ settings and working directories.

### Dashboard, metrics and Telegram

The [dashboard](docs/en/dashboard.md) and [Prometheus metrics](docs/en/metrics.md) are independent. This snippet goes at the top level of the YAML file. Without authentication, all local users can read the statistics.

```yaml
dashboard:
  listen: 127.0.0.1:9091
metrics:
  listen: 127.0.0.1:9090
```

- Charts are at `http://127.0.0.1:9091/stats`, JSON at `/stats.json` on the same port, and metrics at `http://127.0.0.1:9090/metrics`. History stays in memory.
- The experimental [Telegram WEB](docs/en/configuration.md#telegram-web) listener accepts HTTPS on a dedicated address and connects to Telegram data centers through the selected upstreams.
- The [Telegram bot](docs/en/telegram.md) needs no inbound port. In a private chat, `/menu` opens diagnostics, statistics, and the wizard. Doctor checks routes before a trial run, with optional automatic rollback after five minutes. **YAML exports to Telegram include all secrets.**
- A [Hub](docs/en/management.md) collects reports over HTTPS. Each Agent has a separate token and role. Monitoring is the default. Additional permissions enable commands through Telegram and the Hub terminal. The web dashboard remains read-only. Agents keep serving traffic if the Hub is unreachable.

## How Retriever works

The server and apps share a Rust core. A listener accepts a client request and an upstream connects to the destination. A browser and Maven can share an [SSH connection pool](docs/en/ssh.md#connection-pool) while a local service takes a separate route.

```text
Browser ── SOCKS5 ─┐
                   ├── SSH ── OpenSSH ── Internet
Maven ──── Mirror ─┘
App ────── HTTP ────── direct ────────── Internet
```

- **Routing.** `via: [a, b]` lists upstreams in retry order. A [two-hop route](docs/en/topology.md) needs the first node to use the second as its upstream. Each TCP stream over SSH occupies one channel. The pool adds connections as demand grows.
- **[DNS](docs/en/configuration.md#dns).** In `auto` mode, the mirror uses system DNS for direct access and DoH through other upstreams. Sources with a nonempty `allowedIps` always use system DNS in this mode. A regular proxy can forward the name for remote resolution.
- **[HTTPS Relay](docs/en/configuration.md#httpsrelay)** uses CONNECT through an intermediate HTTPS proxy. [TURN Relay](docs/en/configuration.md#turnrelay) needs access to a TURN server and a second Retriever instance at the destination. A meeting link alone cannot provide TURN access.
- **Storage and load.** One process supports one mirror, one SmartDNS service, and multiple proxies and tunnels. The mirror streams files and supports size and age limits for cached data. [Load tests](docs/en/load-test.md) report throughput, latency and memory use for specific builds and workloads.

## Comparison with other tools

| Proxies and VPNs | When to use it |
|---|---|
| [Retriever](docs/en/vless.md) | Each local port can have its own upstream order in `via`. VLESS runs over TCP with TLS or REALITY and optional Vision. |
| [sing-box](https://sing-box.sagernet.org/en/docs/configuration/outbound/hysteria2/) | An existing Hysteria2 server needs a compatible client. |
| [Xray-core](https://xtls.github.io/en/config/transport.html) | The server requires XHTTP, WebSocket or gRPC transport. |
| [Mihomo](https://wiki.metacubex.one/en/config/proxy-groups/url-test/) | A `url-test` group selects a proxy by latency to a test URL. |

| Tunnels | When to use it |
|---|---|
| [Retriever](docs/en/ssh.md) | Local proxies, a mirror and TCP tunnels share a pool of connections to an existing OpenSSH server. |
| [OpenSSH](https://man.openbsd.org/ssh.1) | A one-off port forward needs only `ssh -L` or `ssh -R`. For a local SOCKS proxy, `ssh -D` suffices. |
| [autossh](https://www.harding.motd.ca/autossh/) | An existing `ssh` command needs to restart automatically on disconnect. |
| [FRP](https://gofrp.org/en/docs/examples/vhost-http/) | A private web service needs a public domain via `frpc` and `frps`. |
| [GOST](https://gost.run/en/concepts/chain/) | Each connection must traverse several proxies in sequence. Retriever’s `via` lists alternatives in order of preference. |

| Repositories | When to use it |
|---|---|
| [Retriever](docs/en/sources.md) | Images and packages stream from external repositories with optional disk caching. The upstream stores published artifacts. |
| [Nexus Repository](https://help.sonatype.com/en/privileges.html) | A team needs group-level permissions covering both hosted and proxy repositories. |
| [Artifactory](https://docs.jfrog.com/artifactory/docs/virtual-repositories) | A virtual repository combines local and remote repositories of the same package type under one URL. |
| [zot](https://zotregistry.dev/v2.1.23/articles/mirroring/) | A local OCI registry syncs images periodically or on demand. |
| [Distribution](https://distribution.github.io/distribution/about/deploying/) | Builds need a private registry to store images with `docker push`. |

| DNS | When to use it |
|---|---|
| [Retriever SmartDNS](docs/en/smart-dns.md) | DNS returns Retriever’s address for selected domains. The server forwards TLS on TCP port 443 using visible SNI. |
| [AdGuard Home](https://github.com/AdguardTeam/AdGuardHome) | The network needs DNS filtering for ad and tracker domains. |
| [dnsmasq](https://thekelleys.org.uk/dnsmasq/doc.html) | A router assigns addresses via DHCP and adds device names to local DNS. |
| [SmartDNS](https://github.com/smartdns/smartdns/blob/master/ReadMe_en.md) | The separate SmartDNS project compares addresses from multiple DNS servers and selects a low-latency IP. |

## Reference and development

[Configuration](docs/en/configuration.md) loads in this order — YAML → `RETR_*` environment variables → CLI. Each layer overrides the previous one. For example, `RETR_CACHE__MAX_SIZE=2GiB` and `--set cache.maxSize=2GiB` set the same field. `retriever generate-schema` prints the [JSON Schema](docs/en/configuration.md#json-schema) for the installed version.

- [All settings in one YAML file](examples/values.yaml) · [YAML and environment examples](examples/configs/README.en.md) · [Containers and Kubernetes](docs/en/deploy.md)
- [Multiple Linux instances](docs/en/install.md#multiple-instances) · [Windows service](desktop/README.en.md#standalone-windows-service) · [FRP compatibility](docs/en/frp.md)
- [Security and release verification](SECURITY.en.md) · [Building, testing and contributing](CONTRIBUTING.en.md) · [Packaging](packaging/README.en.md)
- [Apache License 2.0](LICENSE) · [Photo credits and licenses](assets/credits.en.md)
