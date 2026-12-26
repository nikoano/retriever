# Retriever

[English](README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md)

[![CI](https://github.com/nikoano/retriever/actions/workflows/build.yml/badge.svg)](https://github.com/nikoano/retriever/actions/workflows/build.yml)
[![发布版本](https://img.shields.io/github/v/release/nikoano/retriever)](https://github.com/nikoano/retriever/releases/latest)
[![许可证](https://img.shields.io/github/license/nikoano/retriever)](LICENSE)
[![镜像大小（linux/amd64）](https://img.shields.io/endpoint?url=https%3A%2F%2Fgithub.com%2Fnikoano%2Fretriever%2Freleases%2Flatest%2Fdownload%2Fimage-size.json)](https://github.com/nikoano/retriever/pkgs/container/retriever)

<img src="assets/retriever.gif" align="right" width="400" alt="21 张狗狗照片，第一张是拉布拉多寻回犬">

**一个 Linux 可执行文件，提供 SOCKS5、HTTP 和 HTTPS 代理、支持 TLS 或 REALITY 的 VLESS、SSH 隧道、SmartDNS 和只读软件包镜像服务。** 各服务可单独启用，也可共享上游列表。SSH 转发可以直接使用已有的 OpenSSH 服务器。

**默认不把镜像或软件包写入磁盘。** Retriever 从上游流式传输文件。可以为磁盘缓存设置容量上限、过期时间，或同时设置两者。缓存未命中时仍需连接上游。

<br clear="right">

## 安装

安装脚本适用于 Linux amd64 和 arm64。脚本会下载[最新发布版本](https://github.com/nikoano/retriever/releases/latest)，校验 SHA-256，并启动 systemd 或 OpenRC 服务。请先阅读 [install.sh](https://github.com/nikoano/retriever/releases/latest/download/install.sh)，再以 root 身份执行。此命令需要已发布的版本。

安装或更新时，如果系统中有 Cosign 3，安装脚本还会验证所下载二进制文件的签名。如果没有 Cosign，脚本会发出警告并只校验 SHA-256。下方命令会执行最新发布版本中的安装脚本。如需在以 root 身份执行代码前验证发布者，请使用[已签名的发布版本](SECURITY.zh-CN.md#验证发布版本)。

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install
```

如果命令名可用，安装脚本会创建短命令 `retr`。如果提示名称已被占用，请将下方命令中的 `retr` 替换为 `/usr/local/bin/retriever`。容器部署请参阅 [Docker、Compose、Podman 和 Kubernetes](docs/zh-CN/deploy.md)。

使用 `sudo retr update` 更新服务。`sudo retr uninstall` 会保留数据。加上 `--purge` 还会删除已注册实例的配置和工作目录。

无法访问 GitHub 时，可以使用 `--from` 从可信本地二进制文件[更新](docs/zh-CN/install.md)，也可通过 `--mirror` 指定某一版本的 HTTPS 目录。

## 使用

### 本地 SOCKS5 代理

首次安装时，如果没有现有配置，服务会监听 `127.0.0.1:1080` 并直连互联网。本机的所有用户都可以连接。

```sh
sudo retr status
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
```

### 试用软件包镜像

在 Bash 中启动一个仅限本机访问的镜像实例。请设置独立密码。该命令不会更改已安装的服务或配置。按 Ctrl+C 停止镜像。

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

在另一个终端执行以下检查。每次运行 `curl` 时，请输入启动镜像服务时设置的密码。

```sh
curl -fu reader http://127.0.0.1:8080/v2/
curl -fu reader http://127.0.0.1:8080/npm/lodash/latest
curl -fu reader http://127.0.0.1:8080/pypi/simple/pip/
```

远程访问请使用 HTTPS。将 `mirror.publicUrl` 设为外部访问地址，末尾不加斜杠。下载链接会改写为该地址。镜像默认要求身份验证。`--no-auth` 只关闭镜像的身份验证，此时 npm 和 PyPI 必须使用明确的路径前缀。

### 支持的来源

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

## 配置

修改 `/etc/retriever/config.yaml` 后，请以服务账户的身份在服务的工作目录中验证配置。这样可以检查密钥文件的读取权限，并按服务实际运行时的方式解析相对路径。验证通过后，可以重启服务并查看日志。

```sh
sudo -u retriever sh -c 'cd /var/lib/retriever/config && retriever check --config /etc/retriever/config.yaml'
sudo retr restart
sudo retr logs
```

### 出站连接

新连接按顺序尝试直连、SOCKS5、HTTP CONNECT、HTTPS、SSH 或 VLESS 等已配置的出口。只有允许直连时才加入 `direct`。

以下示例假定本机端口 1081 上已有 SOCKS5 代理，3129 上已有备用 HTTP 代理。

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

应用连接本地 SOCKS5，Retriever 通过远程 [HTTPS 代理](docs/zh-CN/https.md)或 [VLESS](docs/zh-CN/vless.md) 转发 TCP 流量。

HTTPS 代理可以在同一端口提供五个内置多页网站中的一个，也可以提供自备的静态文件。将 `http.site.theme` 设为 `ceramics` 等主题名称即可启用内置网站。所有网站文件均已包含在可执行文件中。CONNECT 仍需提供用户名和密码。

VLESS 使用单独的端口和保密的 UUID 进行身份验证。客户端和服务端均支持 TLS 和 REALITY。两种模式都可以启用 Vision。四种组合均已在两个 Retriever 实例之间进行测试，也已与 Xray-core 和 sing-box 完成双向互操作测试。

[SSH 密钥](docs/zh-CN/ssh.md#在-yaml-和环境变量中配置密钥)可通过文件路径、YAML 文本或环境变量提供。可以用 `serverHostKey` 指定服务器的 `.pub` 公钥，也可以用 `knownHosts` 或 `knownHostsContent` 验证服务器身份。若三者都未设置，客户端会读取运行用户的 `~/.ssh/known_hosts`，并拒绝未知密钥。

设置 `socks.udp: true` 可启用 [SOCKS5 UDP](docs/zh-CN/udp.md)。此功能需要 `direct` 或 `socks5` 出口，客户端还需能够访问动态分配的 UDP 端口。可使用 `--metrics-listen 127.0.0.1:9091` 单独启用 [Prometheus 指标](docs/zh-CN/metrics.md)。两项功能默认均关闭。

在 [`dns.mode: auto`](docs/zh-CN/configuration.md#dns) 模式下，镜像服务通过 `direct` 直连时使用系统 DNS，其他出口使用 DNS over HTTPS（DoH）。普通代理可以将域名交给远端解析。可选择 `doh` 并配置[共用解析器列表](examples/configs/mirror-doh.yaml)，也可选择 `system` 关闭 DoH。

### SmartDNS

[SmartDNS](docs/zh-CN/smart-dns.md) 提供免密码的 DoT 和 DoH 服务。在 Android 的“私人 DNS”设置中填入服务器主机名即可。[未配置规则](examples/configs/dns-only.yaml)时，客户端会收到普通 DNS 应答。局域网也可启用[使用 UDP 和 TCP 的普通 DNS](examples/configs/dns-plain.yaml)。

[路由规则](docs/zh-CN/routing.md)可按域名、网段或 IP 所属国家选择路由。对于选定的网站，Retriever 在 TCP 443 端口上按主机名（SNI）转发 TLS 流量，其他网站仍然直连。[单台 VPS 配置示例](examples/configs/smart-dns.yaml)。可按客户端 IP 分别限制 DNS 和 SNI 的访问。

### 通过 Telegram 管理

通过 `telegram` 配置段启用[内置机器人](docs/zh-CN/telegram.md)。管理员可以在私聊中查询域名路由、查看统计信息、出口状态和证书有效期、刷新列表或清理缓存。机器人采用长轮询，无需开放入站端口。统计信息仅保存在内存中。

管理员可以通过向导中的按钮创建配置、导入 YAML 并在内存中临时应用配置，进程重启后即失效。机器人继续使用启动时的 `telegram` 配置和通信路径。单独确认后，机器人会将完整的启动配置、临时配置或草稿以 YAML 格式发送到 Telegram，**其中包含所有密钥和密码**。

每次应用前，Doctor 都会检查草稿中的出口。如果配置的出口全部不可用，现有服务保持不变。试用时可选择在五分钟后自动恢复上一次配置。选择保留配置只会取消计时器，配置仍保存在内存中。

### 配置优先级与缓存

配置优先级从高到低为命令行、`RETR_` 环境变量、YAML。例如 `--set cache.maxSize=2GiB` 和 `RETR_CACHE__MAX_SIZE=2GiB` 设置相同的字段。启用缓存时必须指定至少一个限制。只有镜像服务中符合条件且下载完整的文件才会被缓存。

请将以下配置添加到包含 `mirror` 的文件中。缓存仅用于软件包镜像服务。

```yaml
cache:
  enabled: true
  directory: ./cache
  maxSize: 2GiB
  ttl: 7d
```

## 从源码构建和安装

项目在 [rust-toolchain.toml](rust-toolchain.toml) 中指定了 Rust 1.100.1。在 Linux 上安装 rustup、C 编译器和 CMake，然后在仓库根目录执行以下命令。如果服务已占用 1080 端口，请在启动前修改 `local.yaml` 中的端口。

```sh
cargo build --release --locked
./target/release/retriever generate-config > local.yaml
./target/release/retriever check -c local.yaml
./target/release/retriever run -c local.yaml
```

首次使用本地构建的程序安装服务时，先停止前台进程，再执行 `sudo ./target/release/retriever install`。

## 使用指南与示例

所有指南均提供简体中文、英语和俄语版本。可通过每页顶部的链接切换语言。

- [命令行、TLS 与缓存](docs/zh-CN/configuration.md) · [Linux](docs/zh-CN/install.md) · [SSH](docs/zh-CN/ssh.md)
- [Docker, Compose, Podman, Kubernetes](docs/zh-CN/deploy.md)
- [使用 Compose 和 Kubernetes 部署 SmartDNS](docs/zh-CN/deploy.md#smartdns)
- [Docker Engine, containerd, k3s, k0s, CRI-O](docs/zh-CN/containers.md)
- [Maven, npm, PyPI, Helm, GitHub Releases, APT, …](docs/zh-CN/sources.md)
- [同一主机上的多个用户名](docs/zh-CN/sources.md#同一主机上的多个用户名)
- [SSH 连接选择与测试](docs/zh-CN/ssh.md#根据负载选择连接)
- [网站和 HTTPS 代理](docs/zh-CN/https.md) · [VLESS、TLS、REALITY 和 Vision](docs/zh-CN/vless.md) · [Telegram](docs/zh-CN/telegram.md)
- [UDP](docs/zh-CN/udp.md) · [Prometheus](docs/zh-CN/metrics.md) · [FRP 兼容性](docs/zh-CN/frp.md)
- [配置示例 · YAML 和环境变量](examples/configs/README.zh-CN.md)
- [Docker Compose · YAML](examples/compose.yaml) · [Docker Compose · ENV](examples/compose-env.yaml)
- [Kubernetes · YAML](examples/kubernetes-file.yaml) · [Kubernetes · ENV](examples/kubernetes.yaml)
- [负载测试与内存测量](docs/zh-CN/load-test.md)
- [更新日志](CHANGELOG.zh-CN.md) · [任务清单](BACKLOG.zh-CN.md)
- [安全与发布签名验证](SECURITY.zh-CN.md) · [参与开发](CONTRIBUTING.zh-CN.md)

---

Retriever 源代码采用 [Apache 2.0 许可证](LICENSE)。

[照片作者与许可信息](assets/credits.zh-CN.md)
