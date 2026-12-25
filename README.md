# Retriever

[English](README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md)

[![CI](https://github.com/nikoano/retriever/actions/workflows/build.yml/badge.svg)](https://github.com/nikoano/retriever/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/nikoano/retriever)](https://github.com/nikoano/retriever/releases/latest)
[![License](https://img.shields.io/github/license/nikoano/retriever)](LICENSE)
[![Image size (linux/amd64)](https://img.shields.io/endpoint?url=https%3A%2F%2Fgithub.com%2Fnikoano%2Fretriever%2Freleases%2Flatest%2Fdownload%2Fimage-size.json)](https://github.com/nikoano/retriever/pkgs/container/retriever)

<img src="assets/retriever.gif" align="right" width="400" alt="A slideshow of 21 dogs, starting with a Labrador retriever">

**One Linux binary for SOCKS5, HTTP proxies, SSH tunnels and a read-only artifact gateway.** Run each listener separately or share an outbound connection pool. A regular OpenSSH server is enough for SSH forwarding.

**No images or packages are saved to disk by default.** Downloads stream from the source. Enable the optional disk cache to reuse downloads within a size limit, a TTL or both. A cache miss needs a working route to the source.

<br clear="right">

## Installation

On Linux amd64 or arm64, the installer downloads the [latest release](https://github.com/nikoano/retriever/releases/latest), checks its SHA-256 and starts a systemd or OpenRC service. Review [install.sh](https://github.com/nikoano/retriever/releases/latest/download/install.sh) before running it as root. The command requires a published release.

When Cosign 3 is available, the installer also verifies the downloaded binary’s signature during installation and updates. Without Cosign it warns and checks SHA-256 only. The command below uses the installer from the latest release. To verify the publisher before running any code as root, use a [signed release](SECURITY.en.md#verifying-a-release).

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install
```

The installer creates the short command `retr` if the name is available. If the installer reports a conflict, use `/usr/local/bin/retriever` in place of `retr` in all commands below. For containers, see [Docker, Compose, Podman and Kubernetes](docs/en/deploy.md).

Use `sudo retr update` to update the service. `sudo retr uninstall` preserves data. Adding `--purge` also deletes registered instances’ configuration and working directories.

## Usage

### Local SOCKS5 proxy

On a fresh install, the service listens on `127.0.0.1:1080` and connects directly to the internet. Any local user can connect.

```sh
sudo retr status
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
```

### Try the artifact gateway

Start a separate mirror on loopback from Bash. Use a dedicated password. This command leaves the installed service running and does not change its configuration. Stop the mirror with Ctrl+C.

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

Run these checks in another terminal. Each `curl` command prompts for the password you set when starting the mirror.

```sh
curl -fu reader http://127.0.0.1:8080/v2/
curl -fu reader http://127.0.0.1:8080/npm/lodash/latest
curl -fu reader http://127.0.0.1:8080/pypi/simple/pip/
```

Use HTTPS for remote clients. Set `mirror.publicUrl` to the external origin without a trailing slash. The gateway rewrites download links to that origin. The mirror requires authentication by default. `--no-auth` disables it for the mirror only. Use explicit paths for npm and PyPI in this mode.

### What can I fetch?

- Docker Hub, Quay, GHCR, registry.k8s.io
- Maven Central, Gradle Plugin Portal, Gradle Distributions, Helm
- npm, PyPI, Cargo, Go Modules, NuGet, RubyGems, Composer
- Debian, Ubuntu, Alpine Linux, Fedora
- GitHub Releases

Use one hostname with explicit paths, or select a source by username. For an OCI pull, containerd supplies the registry via `ns`. With Docker, specify the registry in the image name. Without either hint, Docker Hub is the default. Only public upstream images are supported.

```sh
docker login mirror.example.com -u reader
docker pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
```

## Configuration

Edit `/etc/retriever/config.yaml`, then validate and restart the service. The example below expects a SOCKS5 proxy on port 1081 and a backup HTTP proxy on 3129.

```sh
sudo retr check -c /etc/retriever/config.yaml
sudo retr restart
sudo retr logs
```

### Outbound connections

Choose direct access, SOCKS5, HTTP CONNECT, HTTPS or SSH. New connections try the exits in order. Include `direct` only if you want to allow direct traffic. The mirror resolves destinations locally and checks the resulting public IP before connecting through the selected exit. General SOCKS5 and SSH forwarding can resolve names remotely.

```yaml
socks:
  listen: 127.0.0.1:1080
http:
  listen: 127.0.0.1:3128
upstreams:
  - type: socks5
    address: 127.0.0.1:1081
  - type: http
    address: 127.0.0.1:3129
```

[SSH keys](docs/en/ssh.md#keys-in-yaml-and-environment-variables) can be supplied as file paths or text in YAML and environment variables. To verify the server, set `serverHostKey` to its public key from a `.pub` file, or use `knownHosts` or `knownHostsContent`. If all three are omitted, the client checks the service user’s `~/.ssh/known_hosts`. Unknown keys are rejected.

To enable [SOCKS5 UDP](docs/en/udp.md), set `socks.udp: true`. It requires a `direct` or `socks5` upstream and access to a dynamic UDP port. Enable [Prometheus metrics](docs/en/metrics.md) separately, for example with `--metrics-listen 127.0.0.1:9091`. Both features are off by default.

### Settings and cache

CLI options override `RETR_` environment variables, which override YAML. For example, `--set cache.maxSize=2GiB` and `RETR_CACHE__MAX_SIZE=2GiB` set the same field. With caching enabled, at least one limit is required. Only eligible, complete mirror downloads are cached.

Add this block to a configuration that includes `mirror`. The cache only serves the artifact gateway.

```yaml
cache:
  enabled: true
  directory: ./cache
  maxSize: 2GiB
  ttl: 7d
```

## Build and install from source

The project pins Rust 1.100.1 in [rust-toolchain.toml](rust-toolchain.toml). Run from the repository root on Linux with rustup, a C compiler and CMake. If the service is already listening on port 1080, choose a different port in `local.yaml` before running the binary.

```sh
cargo build --release --locked
./target/release/retriever generate-config > local.yaml
./target/release/retriever check -c local.yaml
./target/release/retriever run -c local.yaml
```

For a first installation from this binary, stop the foreground process and run `sudo ./target/release/retriever install`.

## Guides and examples

All guides are available in English, Russian and Simplified Chinese. Use the links at the top of each page to switch languages.

- [CLI, TLS and caching](docs/en/configuration.md) · [Linux](docs/en/install.md) · [SSH](docs/en/ssh.md)
- [Docker, Compose, Podman, Kubernetes](docs/en/deploy.md)
- [Docker Engine, containerd, k3s, k0s, CRI-O](docs/en/containers.md)
- [Maven, npm, PyPI, Helm, GitHub Releases, APT, …](docs/en/sources.md)
- [Multiple usernames on one host](docs/en/sources.md#multiple-usernames-on-one-host)
- [SSH connection selection and benchmarks](docs/en/ssh.md#choosing-a-connection-under-load)
- [UDP](docs/en/udp.md) · [Prometheus](docs/en/metrics.md) · [FRP compatibility](docs/en/frp.md) · [VLESS tests](docs/en/vless.md)
- [Configuration examples · YAML and environment variables](examples/configs/README.en.md)
- [Docker Compose · YAML](examples/compose.yaml) · [Docker Compose · ENV](examples/compose-env.yaml)
- [Kubernetes · YAML](examples/kubernetes-file.yaml) · [Kubernetes · ENV](examples/kubernetes.yaml)
- [Load tests and memory measurements](docs/en/load-test.md)
- [Changelog](CHANGELOG.en.md) · [Backlog](BACKLOG.en.md)
- [Security and release verification](SECURITY.en.md) · [Contributing](CONTRIBUTING.en.md)

---

Retriever is licensed under the [Apache License 2.0](LICENSE).

[Photo credits and licenses](assets/credits.en.md)
