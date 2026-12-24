# Retriever

[English](README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md)

<img src="assets/retriever.jpg" align="right" width="228" alt="金毛寻回犬和红球">

**一个 Linux 可执行文件，提供 SOCKS5、HTTP 代理、SSH 隧道和只读软件包镜像服务。** 各服务可单独启用，也可共享出站连接池。SSH 转发可以直接使用已有的 OpenSSH 服务器。

**默认不把镜像或软件包写入磁盘。** Retriever 从上游流式传输文件。可以为磁盘缓存设置容量上限、过期时间，或同时设置两者。缓存未命中时仍需连接上游。

<br clear="right">

## 从源码运行

在 Linux 上准备最新稳定版 Rust 工具链、C 编译器和 CMake。下面的示例在本机启动直连互联网的 SOCKS5 代理。

```sh
cargo build --release --locked
./target/release/retriever generate-config > local.yaml
./target/release/retriever check -c local.yaml
./target/release/retriever run -c local.yaml
```

```sh
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
```

## 试用软件包镜像

在项目根目录执行以下命令。示例配置适用于容器。在主机上测试时，请覆盖监听地址，仅允许本机访问。请为镜像设置独立密码。

```sh
export MIRROR_URL=http://127.0.0.1:8080
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
./target/release/retriever run -c examples/mirror.yaml --set mirror.listen=127.0.0.1:8080
```

在另一个终端执行以下命令，每次提示时输入相同的密码。

```sh
curl -fu reader http://127.0.0.1:8080/v2/
curl -fu reader http://127.0.0.1:8080/npm/lodash/latest
curl -fu reader http://127.0.0.1:8080/pypi/simple/pip/
```

远程访问请使用 HTTPS。将 `mirror.publicUrl` 设为外部访问地址，末尾不加斜杠。下载链接会改写为该地址。镜像默认要求身份验证。`--no-auth` 只关闭镜像的身份验证，此时 npm 和 PyPI 必须使用明确的路径前缀。

## 支持的来源

- Docker Hub, Quay, GHCR, registry.k8s.io
- Maven Central, Gradle Plugin Portal, Gradle Distributions, Helm
- npm, PyPI, Cargo, Go Modules, NuGet, RubyGems, Composer
- Debian, Ubuntu, Alpine Linux, Fedora
- GitHub Releases

同一域名可以通过路径前缀或专用用户名区分来源。对 OCI 镜像，containerd 通过 `ns` 传递原始仓库名。使用 Docker 时，可在镜像名中指定仓库。两者都没有时使用 Docker Hub。仅支持公开的上游镜像。

```sh
docker login mirror.example.com -u reader
docker pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
```

## 出站连接

新连接按顺序尝试直连、SOCKS5、HTTP CONNECT、HTTPS 或 SSH 等已配置的出口。只有允许直连时才加入 `direct`。镜像服务在本地解析域名并验证公网 IP，然后通过所选出口连接。普通 SOCKS5 和 SSH 转发支持远程域名解析。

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

配置优先级从高到低为命令行、`RETR_` 环境变量、YAML。例如 `--set cache.maxSize=2GiB` 和 `RETR_CACHE__MAX_SIZE=2GiB` 设置相同的字段。启用缓存时必须指定至少一个限制。只有镜像服务中符合条件且下载完整的文件才会被缓存。

```yaml
cache:
  enabled: true
  directory: ./cache
  maxSize: 2GiB
  ttl: 7d
```

## 安装和部署

使用 `sudo ./target/release/retriever install` 将本地二进制文件安装为 Linux 服务。[发布版本](https://github.com/nikoano/retriever/releases)上线后，安装脚本也可以下载文件并验证 SHA-256。请先阅读脚本再以 root 身份执行。

```sh
curl -fsSL https://raw.githubusercontent.com/nikoano/retriever/master/install.sh | sudo sh -s -- install
sudo retr status
sudo retr logs
```

安装程序支持 Linux amd64 和 arm64 上的 systemd 与 OpenRC。默认服务读取 `/etc/retriever/config.yaml`。`sudo retr uninstall` 保留数据，`sudo retr uninstall --purge` 同时删除已注册实例的数据。

## 使用指南与示例

详细指南目前使用俄语。

- [CLI, TLS, cache](docs/configuration.md) · [Linux](docs/install.md) · [SSH](docs/ssh.md)
- [Docker, Compose, Podman, Kubernetes](docs/deploy.md)
- [Docker Engine, containerd, k3s, k0s, CRI-O](docs/containers.md)
- [Maven, npm, PyPI, Helm, GitHub Releases, APT, …](docs/sources.md)
- [Client](examples/client.yaml) · [Server](examples/server.yaml) · [Mirror](examples/mirror.yaml) · [Compose](examples/compose.yaml) · [Kubernetes](examples/kubernetes.yaml)

---

Retriever 源代码采用 [Apache 2.0 许可证](LICENSE)。

[Golden Retriever with red ball](https://commons.wikimedia.org/wiki/File:Golden_Retriever_with_red_ball.jpg) · Simona65 · Public domain
