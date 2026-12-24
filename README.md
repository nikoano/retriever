# Retriever

[English](README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md)

<img src="assets/retriever.jpg" align="right" width="228" alt="Golden retriever with a red ball">

**One Linux binary for SOCKS5, HTTP proxies, SSH tunnels and a read-only artifact gateway.** Run each listener separately or share an outbound connection pool. A regular OpenSSH server is enough for SSH forwarding.

**No images or packages are saved to disk by default.** Downloads stream from the source. Enable the optional disk cache to reuse downloads within a size limit, a TTL or both. A cache miss needs a working route to the source.

<br clear="right">

## Run from source

On Linux, use a current stable Rust toolchain, a C compiler and CMake. The sample starts a local SOCKS5 listener with direct internet access.

```sh
cargo build --release --locked
./target/release/retriever generate-config > local.yaml
./target/release/retriever check -c local.yaml
./target/release/retriever run -c local.yaml
```

```sh
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
```

## Try the artifact gateway

Run this from the checkout. The sample listens inside a container. For a first test on the host, override the address to keep it on loopback. Set a fresh password and do not reuse it elsewhere.

```sh
export MIRROR_URL=http://127.0.0.1:8080
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
./target/release/retriever run -c examples/mirror.yaml --set mirror.listen=127.0.0.1:8080
```

From another terminal, enter the same password at each prompt.

```sh
curl -fu reader http://127.0.0.1:8080/v2/
curl -fu reader http://127.0.0.1:8080/npm/lodash/latest
curl -fu reader http://127.0.0.1:8080/pypi/simple/pip/
```

Use HTTPS for remote clients. Set `mirror.publicUrl` to the external origin without a trailing slash. The gateway rewrites download links to that origin. The mirror requires authentication by default. `--no-auth` disables it for the mirror only. Use explicit paths for npm and PyPI in this mode.

## What can I fetch?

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

## Outbound connections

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

CLI options override `RETR_` environment variables, which override YAML. For example, `--set cache.maxSize=2GiB` and `RETR_CACHE__MAX_SIZE=2GiB` set the same field. With caching enabled, at least one limit is required. Only eligible, complete mirror downloads are cached.

```yaml
cache:
  enabled: true
  directory: ./cache
  maxSize: 2GiB
  ttl: 7d
```

## Installation and deployment

Install the local binary as a Linux service with `sudo ./target/release/retriever install`. Once a [release](https://github.com/nikoano/retriever/releases) is published, the installer can also download the binary and verify its SHA-256. Review the script before running it as root.

```sh
curl -fsSL https://raw.githubusercontent.com/nikoano/retriever/master/install.sh | sudo sh -s -- install
sudo retr status
sudo retr logs
```

The installer supports systemd and OpenRC on Linux amd64 and arm64. The default service reads `/etc/retriever/config.yaml`. Use `sudo retr uninstall` to keep your data or `sudo retr uninstall --purge` to remove registered instance data as well.

## Guides and examples

Detailed guides are currently in Russian.

- [CLI, TLS, cache](docs/configuration.md) · [Linux](docs/install.md) · [SSH](docs/ssh.md)
- [Docker, Compose, Podman, Kubernetes](docs/deploy.md)
- [Docker Engine, containerd, k3s, k0s, CRI-O](docs/containers.md)
- [Maven, npm, PyPI, Helm, GitHub Releases, APT, …](docs/sources.md)
- [Client](examples/client.yaml) · [Server](examples/server.yaml) · [Mirror](examples/mirror.yaml) · [Compose](examples/compose.yaml) · [Kubernetes](examples/kubernetes.yaml)

---

Retriever is licensed under the [Apache License 2.0](LICENSE).

[Golden Retriever with red ball](https://commons.wikimedia.org/wiki/File:Golden_Retriever_with_red_ball.jpg) · Simona65 · Public domain
