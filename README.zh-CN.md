# Retriever

[English](README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md)

[![CI](https://github.com/nikoano/retriever/actions/workflows/build.yml/badge.svg)](https://github.com/nikoano/retriever/actions/workflows/build.yml)
[![发布版本](https://img.shields.io/github/v/release/nikoano/retriever)](https://github.com/nikoano/retriever/releases/latest)
[![许可证](https://img.shields.io/github/license/nikoano/retriever)](LICENSE)
[![镜像大小（linux/amd64）](https://img.shields.io/endpoint?url=https%3A%2F%2Fgithub.com%2Fnikoano%2Fretriever%2Freleases%2Flatest%2Fdownload%2Fimage-size.json)](https://github.com/nikoano/retriever/pkgs/container/retriever)

<img src="assets/retriever.gif" align="right" width="400" alt="21 张狗狗照片，第一张是拉布拉多寻回犬">

**Retriever** 是一款开源网络工具。一个进程可以同时运行 SOCKS5、HTTP 和 HTTPS 代理、VLESS、SSH 隧道、SmartDNS、容器镜像和软件包镜像服务。通过 VPS 转发流量时，服务器上只需要 [OpenSSH](#通过现有的-ssh-服务器代理流量)，无需另外安装 Retriever。

Windows、Linux、macOS、Android 和 iOS 客户端支持 VPN 和本地代理。在服务器上，Retriever 可以作为 Linux 服务、独立进程或 Docker、Podman、Kubernetes 中的容器运行。配置方式包括图形界面、终端界面、向导、YAML 和环境变量。Telegram 机器人可用于检查路由和临时调整配置。

<br clear="right">

[安装](#安装) · [快速开始](#快速开始) · [代理与 VPN](#代理与-vpn) · [仓库镜像](#仓库镜像) · [开发工具](#配置开发工具) · [管理](#管理与监控) · [架构](#retriever-的工作原理) · [对比](#与其他工具的比较) · [参考](#参考与开发)

<p align="center">
	<a href="assets/screenshots/zh-CN/desktop-stats.webp"><img src="assets/screenshots/zh-CN/desktop-stats.webp" width="720" alt="Linux 上的 Retriever Desktop 显示最近一分钟的流量和各入口的活跃连接"></a>
</p>

<details>
<summary><strong>更多界面 · Desktop、Android、CLI、TUI、网页面板和 Telegram</strong></summary>

**[Desktop](desktop/README.zh-CN.md)** · 概览、配置文件与设置向导

<p align="center">
	<a href="assets/screenshots/zh-CN/desktop-home.webp"><img src="assets/screenshots/zh-CN/desktop-home.webp" width="720" alt="Desktop 概览中的 SOCKS5、HTTP 和镜像入口及所用出口"></a>
</p>

<p align="center">
	<a href="assets/screenshots/zh-CN/desktop-profiles.webp"><img src="assets/screenshots/zh-CN/desktop-profiles.webp" width="48%" alt="Desktop 中保存的配置文件和连接导入选项"></a>
	<a href="assets/screenshots/zh-CN/desktop-wizard.webp"><img src="assets/screenshots/zh-CN/desktop-wizard.webp" width="48%" alt="Desktop 设置向导中的连接模板"></a>
</p>

**[Android](android/README.zh-CN.md)** · 本地代理与 VPN 应用选择

<p align="center">
	<a href="assets/screenshots/zh-CN/android-home.webp"><img src="assets/screenshots/zh-CN/android-home.webp" width="240" alt="Android 本地代理的运行状态与会话流量"></a>
	<a href="assets/screenshots/zh-CN/android-apps.webp"><img src="assets/screenshots/zh-CN/android-apps.webp" width="240" alt="选择使用 VPN 路由的 Android 应用"></a>
</p>

**CLI** · 版本、配置验证与端口检查

<p align="center">
	<a href="assets/screenshots/zh-CN/cli.webp"><img src="assets/screenshots/zh-CN/cli.webp" width="720" alt="命令行显示版本、配置验证结果和端口监听状态"></a>
</p>

**[TUI](docs/zh-CN/install.md#终端界面)** · 主菜单与实时统计

<p align="center">
	<a href="assets/screenshots/zh-CN/tui-menu.webp"><img src="assets/screenshots/zh-CN/tui-menu.webp" width="720" alt="终端菜单中的配置、诊断和服务管理选项"></a>
</p>

<p align="center">
	<a href="assets/screenshots/zh-CN/tui-stats.webp"><img src="assets/screenshots/zh-CN/tui-stats.webp" width="720" alt="终端中的流量、活跃连接、CPU 和内存图表"></a>
</p>

**网页面板** · 流量与连接统计

<p align="center">
	<a href="assets/screenshots/zh-CN/web.webp"><img src="assets/screenshots/zh-CN/web.webp" width="720" alt="只读网页面板中的流量历史和出入口状态"></a>
</p>

**[Telegram](docs/zh-CN/telegram.md)** · 机器人主菜单和 Hub 报告预览，使用示例数据

<p align="center">
	<a href="assets/screenshots/zh-CN/bot-menu.webp"><img src="assets/screenshots/zh-CN/bot-menu.webp" width="320" alt="Telegram 机器人主菜单预览，包含连接统计和管理按钮"></a>
	<a href="assets/screenshots/zh-CN/bot-instances.webp"><img src="assets/screenshots/zh-CN/bot-instances.webp" width="320" alt="Telegram 机器人回复预览，包含 Hub 统计和两个 Agent 的报告"></a>
</p>

</details>

## 安装

[应用](#应用) · [Linux 服务](#linux-系统服务) · [二进制文件](#免安装的-linux-二进制文件) · [Docker 和 Podman](#docker-和-podman) · [Compose](#docker-compose) · [Kubernetes](#kubernetes) · [源码](#从源码构建)

### 应用

下载链接指向最新发布版本。[验证签名](SECURITY.zh-CN.md#验证发布版本)需要 [GitHub Releases](https://github.com/nikoano/retriever/releases) 中对应的版本标签和完整文件名。

| 平台 | 下载或构建 | VPN 要求 |
|---|---|---|
| Windows x64 | [MSI](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-windows-amd64.msi) · [Portable EXE](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-windows-amd64-portable.exe) | 管理员权限，另需安装 [Wintun 库](desktop/README.zh-CN.md#系统要求和恢复) |
| Linux amd64 | [DEB](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-amd64.deb) · [RPM](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-amd64.rpm) · [AppImage](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-amd64.AppImage) | [TUN、IPv6、iproute2、nftables 和网络管理权限](desktop/README.zh-CN.md#系统要求和恢复) |
| Linux arm64 | [DEB](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-arm64.deb) · [RPM](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-arm64.rpm) · [AppImage](https://github.com/nikoano/retriever/releases/latest/download/retriever-desktop-linux-arm64.AppImage) | 与 amd64 相同 |
| macOS Intel 和 Apple Silicon | [自行构建](desktop/README.zh-CN.md#检查和构建) · [含 Mac 构建的发布版本提供 DMG](https://github.com/nikoano/retriever/releases) | macOS 12+ 和[使用 Developer ID 签名的独立构建](desktop/README.zh-CN.md#macos-上的-vpn)。普通 DMG 不含 VPN 扩展 |
| Android 10+，ARM64 和 x86-64 | [APK](https://github.com/nikoano/retriever/releases/latest/download/retriever-android.apk) | 需要系统 VPN 授权。覆盖安装需要[相同的签名密钥](android/README.zh-CN.md#安装与更新) |
| iOS 和 iPadOS 16+ | [使用 Xcode 构建](ios/README.zh-CN.md#构建和签名) | 应用和 VPN 扩展均需签名。没有预编译的 IPA |

Linux 上的 [Desktop](desktop/README.zh-CN.md#安装) 需要 X11 或 XWayland 以及 Vulkan 驱动程序。保存配置需要已解锁的 Secret Service 密钥环。

### Linux 系统服务

运行 systemd 或 OpenRC 的 Linux amd64 和 arm64 系统支持两种[安装方式](docs/zh-CN/install.md)。两条命令均以 root 身份执行[脚本](https://github.com/nikoano/retriever/releases/latest/download/install.sh)。安装程序会校验二进制文件的 SHA-256，如果系统中有 Cosign 3，还会验证其签名。[脚本本身的签名](SECURITY.zh-CN.md#验证发布版本)可在运行前单独验证。

**一条命令安装。** 如果 `/etc/retriever/config.yaml` 尚不存在，服务会在 `127.0.0.1:1080` 启动直连互联网的 SOCKS5 代理，所有本机用户均可使用。

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install
```

**交互式安装。** 在带有 TTY 的终端中，[向导](docs/zh-CN/install.md#终端界面)可在服务首次启动前完成配置。

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install -i
```

如果 `retr` 未被占用，安装程序会创建这个短命令。若名称已被占用，下文命令中的 `retr` 需换成 `/usr/local/bin/retriever`。

### 免安装的 Linux 二进制文件

二进制文件（[amd64](https://github.com/nikoano/retriever/releases/latest/download/retriever-linux-amd64) · [arm64](https://github.com/nikoano/retriever/releases/latest/download/retriever-linux-arm64)）和 [SHA256SUMS](https://github.com/nikoano/retriever/releases/latest/download/SHA256SUMS) 需来自同一发布版本并位于同一目录。以下 amd64 示例运行本地 SOCKS5 代理，按 Ctrl+C 即可停止。在 arm64 上只需更换 `bin` 中的文件名。

```sh
bin=retriever-linux-amd64
grep "  $bin$" SHA256SUMS | sha256sum -c - &&
  chmod +x "$bin" &&
  RETR_SOCKS__LISTEN=127.0.0.1:1080 RETR_UPSTREAMS='[{type: direct}]' "./$bin" run
```

### Docker 和 Podman

以下 Bash 示例提示输入独立密码，然后在 `127.0.0.1:8080` 启动镜像服务。使用 [Podman](docs/zh-CN/deploy.md#docker-和-podman) 时，命令中的 `docker` 换成 `podman`。长期部署建议固定[已验证的镜像摘要](SECURITY.zh-CN.md#验证发布版本)。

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

在仓库根目录执行以下 Bash 命令即可通过[环境变量](examples/compose-env.yaml)配置镜像服务，并在 `127.0.0.1:8080` 启动。使用[独立 YAML 配置](examples/compose.yaml)时，参数为 `-f examples/compose.yaml`。

```bash
(
  read -rs -p 'Mirror password: ' MIRROR_PASSWORD
  export MIRROR_PASSWORD
  docker compose -f examples/compose-env.yaml up -d
)
```

### Kubernetes

[部署镜像服务](docs/zh-CN/deploy.md#kubernetes)前，当前命名空间中需要有包含 `password` 键的 Secret `retriever-auth` 和 TLS Secret `retriever-tls`。[清单](examples/kubernetes.yaml)中的 `mirror.example.com` 需替换为证书对应的域名。以下命令在仓库根目录执行。

```sh
kubectl apply -f examples/kubernetes.yaml
kubectl rollout status deployment/retriever
```

流量经 `retriever` Service 的 443 端口转发，TLS 连接一直保留到 Pod。[集群节点拉取镜像](docs/zh-CN/containers.md)需要单独配置。

### 从源码构建

构建 Linux CLI 需要 rustup、C 编译器和 CMake。Rust 版本固定在 [rust-toolchain.toml](rust-toolchain.toml) 中。以下命令在仓库根目录构建二进制文件并启动 SOCKS5 代理，要求 `127.0.0.1:1080` 空闲。前台进程停止后，`sudo ./target/release/retriever install` 可将本地构建的版本安装为系统服务。

```sh
cargo build --release --locked
./target/release/retriever check -c examples/configs/socks.yaml
./target/release/retriever run -c examples/configs/socks.yaml
```

## 快速开始

[SOCKS5](#本地-socks5-代理) · [SSH](#通过现有的-ssh-服务器代理流量) · [VPN](#电脑和手机上的-vpn) · [镜像](#docker-和软件包镜像) · [HTTPS 代理](#自建-https-代理) · [SmartDNS](#smartdns)

Linux 命令假设 `retriever` 位于 `PATH` 中，环境里没有其他运行遗留的 `RETR_*` 设置。使用 `examples/` 的命令在仓库根目录执行。

### 本地 SOCKS5 代理

首次安装服务时，如果未使用向导且没有现成的 YAML 文件，所有本机用户都能访问 `127.0.0.1:1080` 上的 SOCKS5 代理。测试会返回 Example Domain 页面。**默认通过本机直连**，因此网站看到的是本机原来的公网 IP。

```sh
curl -fsS --proxy socks5h://127.0.0.1:1080 https://example.com/
```

### 通过现有的 SSH 服务器代理流量

服务器账号需要支持密钥登录，并允许到目标地址的 TCP 转发。主机密钥需与可信来源提供的密钥一致。

**[Desktop](desktop/README.zh-CN.md#首次通过-ssh-使用代理)** 的**设置向导 → SSH 代理**中可填写主机和用户名，并选择私钥或 SSH Agent。检查并启动配置后，SOCKS5 监听 1080 端口，HTTP 监听 3128 端口。

**[Linux CLI](docs/zh-CN/ssh.md)** 示例由当前用户运行。SSH Agent 需要已加载私钥，`~/.ssh/known_hosts` 中需要已验证的主机记录。`ssh.yaml` 中的 `ssh.example.org` 和 `alice` 分别替换为实际主机和用户名。如果服务已占用 1080 端口，此进程需改用其他空闲端口。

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

两种方式都可以在另一个终端中运行以下命令，通过 SSH 发送请求。此配置没有直连备用出口，服务器不可达时请求会失败。

```sh
curl -fsS --proxy http://127.0.0.1:3128 https://example.com/
```

### 电脑和手机上的 VPN

**[Windows 和 Linux](desktop/README.zh-CN.md#linux-和-windows-上的-vpn)** 使用上述 SSH 配置时，需先停止 Desktop 的本地服务。在**设置 → 系统网络 → VPN 模式**中选择 `socks` 作为默认入口。保存并启动 VPN 后，可在未设置代理的浏览器中打开 `https://example.com/`。VPN 路由禁止使用 `direct`，备用出口也不例外。

**[Android](android/README.zh-CN.md) 和 [iOS](ios/README.zh-CN.md)** 在“添加连接”中支持二维码、链接和 YAML。保存后，“测试上游”会通过服务器发出请求。首次连接需要系统授权启动 VPN。也可以为单个应用启动本地代理。

Desktop 可通过**配置文件 → 分享**[传输连接](desktop/README.zh-CN.md#传输连接)。**链接和二维码包含明文访问凭据**。上面使用 SSH Agent 的配置无法导出。手机上的 SSH 连接需要内嵌未加密的私钥和 `serverHostKey`。

### Docker 和软件包镜像

如果镜像服务已在 Docker、Podman 或 Compose 中运行，只需执行下方的 `curl` 检查。独立运行时需要空闲的 8080 端口。以下 Bash 示例会提示输入密码并启动服务，按 Ctrl+C 退出。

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

在另一个终端中，`curl` 会提示输入相同的密码。第一个请求检查对仓库 API 的访问，第二个请求从 npm 获取包元数据。

```sh
curl -fu reader http://127.0.0.1:8080/v2/
curl -fu reader http://127.0.0.1:8080/npm/lodash/latest
```

### 自建 HTTPS 代理

[HTTPS 代理](examples/configs/proxy-acme.yaml)需要一个指向服务器的域名。自动签发证书时，TCP 443 端口必须直达 Retriever。进程需要绑定端口的权限并能写入持久化目录 `./acme`。以下 Bash 示例中的 `proxy.example.org` 需替换为实际域名。

```bash
(
  export PROXY_DOMAIN=proxy.example.org
  read -rs -p 'Proxy password: ' PROXY_PASSWORD
  export PROXY_PASSWORD
  retriever run -c examples/configs/proxy-acme.yaml
)
```

证书签发后，以下客户端命令会提示输入密码并通过代理获取网页。同一端口还可以提供[内置网站或自定义静态文件](docs/zh-CN/https.md)。

```sh
curl -fsS --proxy https://proxy.example.org:443 --proxy-user proxy https://example.com/
```

### SmartDNS

[SmartDNS](docs/zh-CN/smart-dns.md) 可让指定网站的流量经过 VPS。此示例需要公共 DNS A 记录、绑定空闲 TCP 端口 443 和 853 的权限以及 `./acme` 的写入权限。签发证书时，公网 TCP 443 必须直达 Retriever。如果 HTTPS 代理已使用此端口，两个服务可配置不同域名并在[同一个进程](docs/zh-CN/configuration.md#共用-tls-端口)中运行。

`dns.yaml` 中需要替换域名、服务器公网 IP `203.0.113.10` 和客户端公网 IP `198.51.100.5`。**服务没有密码。** DNS 与按服务器名称（SNI）转发的访问权限分别设置。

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

证书签发后，Android 的“私人 DNS”中只需填写主机名 `dns.example.com`（DoT）。DoH 地址为 `https://dns.example.com/dns-query`。在允许的客户端上，[`dig`](https://bind9.readthedocs.io/en/latest/manpages.html#cmdoption-dig-arg-tls) 查询 `example.org` 会得到服务器 IP，其他域名仍返回正常解析结果。

```sh
dig @dns.example.com -p 853 +tls +tls-ca +tls-hostname=dns.example.com +short example.org A
```

## 代理与 VPN

### 连接应用

使用 SSH 示例时，浏览器可以手动配置 SOCKS5 `127.0.0.1:1080` 并通过代理解析域名，或使用 HTTP `127.0.0.1:3128`。[Desktop 系统代理](desktop/README.zh-CN.md#系统代理和-dns)使用第一个未启用 TLS 和认证的本机回环 HTTP 或 `mixed` 入口，只对遵循系统代理设置的应用生效。

以下命令仅对本次调用使用代理。

```sh
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
https_proxy=http://127.0.0.1:3128 wget -O - https://example.com/
git -c http.proxy=http://127.0.0.1:3128 ls-remote https://github.com/nikoano/retriever.git HEAD
```

### 选择路由

| 目标 | 工作方式 |
|---|---|
| SOCKS5 和 HTTP 共用端口 | [`mixed` 入口](examples/configs/multi-mixed.yaml)接受两种协议并共用访问控制。通过 HTTP 访问 HTTPS 时使用 CONNECT。 |
| 多个域名共用 TCP 443 | [五个域名的示例](examples/configs/shared-sni.yaml)包含两个 Telegram WEB 入口、HTTPS 代理、镜像服务和 SmartDNS。Retriever 根据 SNI 选择入口。 |
| 不同端口使用不同服务器 | 在[四台 SSH 服务器示例](examples/configs/multi-ssh.yaml)中，1081–1084 端口各用一个出口。1085 端口在连接失败时尝试下一台服务器。 |
| 访问单个 TCP 服务 | [本地转发](examples/configs/ssh-tunnel.yaml)通过本地端口访问远程服务。[反向转发](examples/configs/ssh-reverse.yaml)在 SSH 服务器上开放端口供访问本地服务。 |
| [VLESS](docs/zh-CN/vless.md) | 客户端和服务器共用保密的 UUID，在 TCP 上使用相同的 TLS 或 REALITY 模式。启用 Vision 时两端均需设置 `flow: xtls-rprx-vision`。 |
| [分流](desktop/README.zh-CN.md#分流) | 在 Windows 和 Linux 上，VPN 可仅接管指定应用、域名和子网，也可将它们排除。断网保护会阻止未获允许的流量绕过 VPN。 |
| [SmartDNS 规则](docs/zh-CN/routing.md) | 按域名、子网或目标 IP 所在国家选择路由。对匹配的网站，Retriever 按 SNI 中的名称转发 TCP 443 上的 TLS 流量。 |

[Desktop VPN 模式](docs/zh-CN/tun.md) 中的普通 [UDP](docs/zh-CN/udp.md) 流量（包括 QUIC）要求首个出口为支持 UDP ASSOCIATE 且未配置 `httpsRelay` 的 SOCKS5。SSH、HTTP(S) 和 VLESS 无法转发这些数据报。Desktop 可通过 [HTTPS 订阅](desktop/README.zh-CN.md#订阅)更新连接。

## 仓库镜像

以下示例使用共用镜像地址 `https://mirror.example.com`。实际部署需要自己的域名和[受信任的证书](docs/zh-CN/configuration.md#镜像服务与-tls)，并将对外地址填入 `mirror.publicUrl`，不含路径和末尾的斜杠。共用地址只支持读取。默认使用用户名 `reader` 和镜像服务的密码登录。

[自动签发 TLS 证书的镜像服务](examples/configs/mirror-acme.yaml)需要一个指向服务器的域名，TCP 443 端口必须直达 Retriever。进程需要绑定端口的权限并能写入持久化目录 `./acme`。以下 Bash 命令在仓库根目录执行，`mirror.example.com` 需替换为实际域名。已有 HTTPS 镜像服务时可跳过此步骤。

```bash
(
  export MIRROR_DOMAIN=mirror.example.com
  read -rs -p 'Mirror password: ' MIRROR_PASSWORD
  export MIRROR_PASSWORD
  retriever run -c examples/configs/mirror-acme.yaml
)
```

### 容器镜像

[Docker](docs/zh-CN/containers.md#docker-engine) 镜像名中，镜像服务主机名后的第一段路径表示原始仓库，可选 `docker.io`、`quay.io`、`ghcr.io` 或 `registry.k8s.io`。`login` 验证凭据，`pull` 验证镜像能否下载。

```sh
docker login mirror.example.com --username reader
docker pull mirror.example.com/docker.io/library/alpine:3.22
docker pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
```

Compose 的 `image` 字段和 Dockerfile 的 `FROM` 指令都可以使用相同的完整镜像名。[BuildKit](https://docs.docker.com/build/buildkit/configure/#registry-mirror) 还支持在构建器中配置镜像服务。[Podman](docs/zh-CN/containers.md#podman-和-cri-o) 使用 `podman login` 和 `podman pull`。CRI-O 需要单独配置 `registries.conf` 和凭据。

### 在 Kubernetes 中拉取镜像

**显式指定镜像地址**时，Pod 使用完整的镜像名和同一命名空间中的[仓库 Secret](https://kubernetes.io/docs/tasks/configure-pod-container/pull-image-private-registry/)。以下 PodSpec 片段中的 `retriever-login` 存放 `mirror.example.com` 的凭据。

```yaml
imagePullSecrets:
  - name: retriever-login
containers:
  - name: app
    image: mirror.example.com/docker.io/library/alpine:3.22
    imagePullPolicy: Always
    command: ["sleep", "3600"]
```

**保留清单中的原始镜像名**时，每个运行工作负载的节点都需要配置镜像服务及凭据。containerd 通过 `ns` 参数向 Retriever 传递原始仓库名。

| 环境 | 镜像服务配置位置 |
|---|---|
| [使用 containerd 的 Kubernetes](docs/zh-CN/containers.md#使用-containerd-的-kubernetes) | CRI `config_path` 目录下每个仓库各有一份 [hosts.toml](docs/zh-CN/containers.md#containerd-和-k0s-的-hoststoml-配置) |
| [k3s](docs/zh-CN/containers.md#k3s) 和 [RKE2](https://docs.rke2.io/install/private_registry) | `/etc/rancher/k3s/registries.yaml` 或 `/etc/rancher/rke2/registries.yaml` 中的 `mirrors` 和 `configs` |
| [k0s](docs/zh-CN/containers.md#使用内置-containerd-的-k0s) | 内置 containerd 的示例使用 `/etc/k0s/containerd.d/certs.d` |
| [MicroK8s 1.23+](https://canonical.com/microk8s/docs/registry-private) | Quay 对应 `/var/snap/microk8s/current/args/certs.d/quay.io/hosts.toml` |

镜像服务出错时，节点可能直接访问原始仓库。节点和 Retriever 的日志可用于[核对拉取路径](docs/zh-CN/containers.md#验证拉取路径)。[Helm](docs/zh-CN/sources.md#helm) 和 [Argo CD](docs/zh-CN/sources.md#argo-cd) 通过镜像服务下载 Chart，清单中的容器镜像由节点拉取。

### 软件包和文件

同一域名下的[请求路径](docs/zh-CN/sources.md#端点)决定软件源。例如，以下用户级 `.npmrc` 配置从环境变量 `MIRROR_PASSWORD` 读取镜像服务密码，仅在 `/npm/` 路径下使用该令牌。

```ini
registry=https://mirror.example.com/npm/
//mirror.example.com/npm/:_authToken=${MIRROR_PASSWORD}
```

pip 使用权限为 `0600` 的 `~/.netrc`，其中包含 `machine mirror.example.com login reader password <密码>`。Windows 上的文件名为 `_netrc`。配置好两个客户端后，以下命令会显示 lodash 的版本，并将 pip 包下载到当前目录。

```sh
npm view lodash version
python3 -m pip download --index-url https://mirror.example.com/pypi/simple/ --no-deps pip
```

| 客户端 | 镜像路径 |
|---|---|
| [Maven 和 Gradle](docs/zh-CN/sources.md#maven-和-gradle) | Maven Central 使用 `/maven/`，插件使用 `/gradle/`，Gradle Wrapper 使用 `/gradle-distributions/` |
| [npm](docs/zh-CN/sources.md#npm-和-pip)、pnpm、Yarn、Bun | `/npm/` |
| [pip](docs/zh-CN/sources.md#npm-和-pip)、uv | `/pypi/simple/` |
| [Cargo 和 Go](docs/zh-CN/sources.md#cargo-和-go) | 稀疏索引使用 `/cargo/`，`GOPROXY` 使用 `/go/` |
| [NuGet、RubyGems、Bundler、Composer](docs/zh-CN/sources.md#nugetrubygems-和-composer) | NuGet 使用 `/nuget/v3/index.json`，RubyGems 和 Bundler 使用 `/gems/`，Composer 使用 `/composer/` |
| [Debian、Ubuntu、Alpine、Fedora](docs/zh-CN/sources.md#系统软件包) | `/debian/`、`/ubuntu/`、`/alpine/`、`/rpm/`，保留原有签名验证 |
| [GitHub Releases](docs/zh-CN/sources.md#github-releases-与固定来源) | 发布文件的链接只需将域名从 `github.com` 换为 `mirror.example.com` |

锁文件中的直接链接、Git 依赖和安装脚本发起的下载可能[绕过镜像服务](docs/zh-CN/sources.md#限制)。

### 私有仓库与发布

`mirror.sources` 下的每个[独立软件源](docs/zh-CN/sources.md#独立软件源与发布)需要设置 `host` 或 `port`，二者只能选一个。Retriever 直接处理 HTTPS 请求，并通过 HTTPS 连接上游。使用独立域名时，需要在 `manual` 模式下配置覆盖所有域名的证书。内网源需要在 `allowedIps` 中指定允许访问的子网。

- `anonymous` 访问上游时不发送凭据。镜像服务是否检查密码取决于 `mirror.auth`。
- `service` 允许持有镜像服务密码的所有用户以服务账号的权限读取内容。
- `passthrough` 将客户端凭据转发给上游。此时 Retriever 不检查镜像服务密码。

[发布](docs/zh-CN/sources.md#发布)默认关闭。写入需要 `passthrough`、`push: true` 和上游写入权限。支持 [Docker 和 Helm OCI](docs/zh-CN/containers.md#使用自己的账号登录和发布)、Maven、Gradle、npm、PyPI、Cargo、NuGet 和 RubyGems。发布的制品保存在上游仓库。

### 磁盘缓存

默认情况下，Retriever 以流式方式传输文件，不写入磁盘。对于从共用地址重复下载的文件，可以在 YAML 顶层配置[缓存](docs/zh-CN/configuration.md#磁盘缓存)，限制大小、保留时间或同时设置两者。

```yaml
cache:
  enabled: true
  directory: ./cache
  maxSize: 2GiB
  ttl: 7d
```

缓存只保留已完整下载且允许缓存的文件。未命中时仍需访问上游。使用 `host` 或 `port` 的独立软件源始终绕过缓存。

## 配置开发工具

[Desktop 的开发工具](desktop/README.zh-CN.md#开发工具)和 [Linux 上的 `retr env`](docs/zh-CN/install.md#终端界面)支持配置 16 种工具。使用已有镜像或代理时，只需提供其地址和必要的凭据，无需启动本地服务或 Hub。

1. Desktop 的“检测”功能会查找程序和配置文件。Linux 下由配置文件的所有者运行 `retr env`，无需 `sudo`。
2. 地址可以手动输入、从配置文件读取，或使用只读令牌从 [Hub 目录](desktop/README.zh-CN.md#hub-目录)获取。例如，Maven 只需镜像地址 `https://mirror.example.com` 和访问凭据。
3. 写入前，向导会显示当前值和建议值。替换操作需要确认。撤销上次更改时，会跳过之后手动修改的字段。

| 工具 | 镜像 | 代理 |
|---|---|---|
| Docker CLI | — | HTTP(S)、SOCKS5（`RUN` 步骤和容器） |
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

`docker pull` 和 `FROM` 的镜像需在 Docker Engine 或 BuildKit 中单独配置。两者以及 Kubernetes 等系统的[模板](desktop/README.zh-CN.md#模板)可以保存到文件，向导不会在服务器上应用配置。

**凭据存储。** Desktop 对备份进行加密。Linux 上的 `retr env` 将表单和备份以明文保存在 `$XDG_CONFIG_HOME/retriever/environment.json` 中（默认为 `~/.config/retriever/environment.json`，权限 `0600`）。工具自身的配置文件也可能含有明文密码。

## 管理与监控

[Desktop](desktop/README.zh-CN.md#统计) 在应用中显示统计信息。Linux 上的 [`retr tui`](docs/zh-CN/install.md#终端界面)可在无需 Telegram 的情况下管理服务、查看日志和统计并执行诊断。`retr setup` 提供 YAML 向导和带自动回滚的试运行。表单重新生成 YAML 时会丢失注释，局部修改可使用向导中的 `$EDITOR`。

### 检查配置和连接

对于本地 `config.yaml`，`check` 离线检查配置和密钥，`doctor` 通过每个出口发送 HTTPS 请求，`health` 检查运行中实例的监听端口。

```sh
retriever check -c config.yaml
retriever doctor -c config.yaml
retriever health -c config.yaml
```

[Linux 服务](docs/zh-CN/install.md)的 `/etc/retriever/config.yaml` 需以服务账号在服务工作目录下检查。若使用环境变量替换，检查时需要提供与服务运行时相同的变量。

```sh
sudo -u retriever sh -c 'cd /var/lib/retriever/config && retriever check -c /etc/retriever/config.yaml' &&
  sudo retr restart
sudo retr status
sudo retr logs
```

`retr update --check` 只检查版本。常规 `sudo retr update` 需要 Cosign 3。`updates` 用于设置来源和路由。

`sudo retr update` 更新所有实例。无法访问 GitHub 时，可以使用[本地文件或镜像](docs/zh-CN/install.md#选择更新来源)更新。`sudo retr uninstall` 卸载服务并保留数据。加上 `--purge` 还会删除已注册实例的配置和工作目录。

### 面板、指标和 Telegram

[面板](docs/zh-CN/dashboard.md)和 [Prometheus 指标](docs/zh-CN/metrics.md)可以分别启用。以下片段置于 YAML 顶层。未启用认证时，所有本机用户都可以查看统计信息。

```yaml
dashboard:
  listen: 127.0.0.1:9091
metrics:
  listen: 127.0.0.1:9090
```

- 图表位于 `http://127.0.0.1:9091/stats`，JSON 位于同一端口的 `/stats.json`，指标位于 `http://127.0.0.1:9090/metrics`。历史记录保存在内存中。
- 实验性的 [Telegram WEB](docs/zh-CN/configuration.md#telegram-web) 入口在独立地址上接受 HTTPS 请求，并通过指定出口连接 Telegram 数据中心。
- [Telegram 机器人](docs/zh-CN/telegram.md)无需入站端口。在私聊中，`/menu` 打开诊断、统计和向导。临时应用配置前，Doctor 会检查路由，可选择五分钟后自动回滚。**导出到 Telegram 的 YAML 包含所有密钥和密码。**
- [Hub](docs/zh-CN/management.md) 通过 HTTPS 接收多个实例的报告。每个 Agent 有独立的令牌和角色，默认只允许监控。额外权限可启用 Telegram 和 Hub 终端管理命令。网页面板始终只读。与 Hub 失联时，Agent 仍会处理流量。

## Retriever 的工作原理

服务器和应用共用 Rust 核心。入口接收客户端请求，出口连接目标。浏览器和 Maven 可以共用一个 [SSH 连接池](docs/zh-CN/ssh.md#连接池)，本地服务则走单独的路由。

```text
Browser ── SOCKS5 ─┐
                   ├── SSH ── OpenSSH ── Internet
Maven ──── Mirror ─┘
App ────── HTTP ────── direct ────────── Internet
```

- **路由。** `via: [a, b]` 指定出口的尝试顺序。[串联两个节点](docs/zh-CN/topology.md)时，第一个节点将第二个节点设为出口。每条通过 SSH 的 TCP 流占用一个通道，连接池随负载增长增加连接。
- **[DNS](docs/zh-CN/configuration.md#dns)。** 在 `auto` 模式下，镜像服务直连时使用系统 DNS，其他出口使用 DoH。若源的 `allowedIps` 非空，该模式下所有出口都使用系统 DNS。普通代理可将域名交给远端解析。
- **[HTTPS Relay](docs/zh-CN/configuration.md#httpsrelay)** 通过中间 HTTPS 代理发起 CONNECT。[TURN Relay](docs/zh-CN/configuration.md#turnrelay) 需要可用的 TURN 服务器和目的端的另一个 Retriever 实例。仅有会议链接无法获得 TURN 访问权限。
- **存储与负载。** 每个进程支持一个镜像服务、一个 SmartDNS 服务以及多个代理和隧道。镜像服务流式传输文件，可按容量和时间限制缓存。[负载测试](docs/zh-CN/load-test.md)列出了特定版本和负载下的吞吐量、延迟和内存用量。

## 与其他工具的比较

| 代理与 VPN | 适用场景 |
|---|---|
| [Retriever](docs/zh-CN/vless.md) | 每个本地端口都能用 `via` 指定出口的尝试顺序。VLESS 使用 TCP，支持 TLS 或 REALITY，两者均可启用 Vision。 |
| [sing-box](https://sing-box.sagernet.org/en/docs/configuration/outbound/hysteria2/) | 已有 Hysteria2 服务器，需要兼容的客户端。 |
| [Xray-core](https://xtls.github.io/en/config/transport.html) | 服务器要求使用 XHTTP、WebSocket 或 gRPC 传输。 |
| [Mihomo](https://wiki.metacubex.one/en/config/proxy-groups/url-test/) | 需要通过 `url-test` 组按访问指定网址的延迟自动选择代理。 |

| 隧道 | 适用场景 |
|---|---|
| [Retriever](docs/zh-CN/ssh.md) | 本地代理、镜像和 TCP 隧道需要共用连接到现有 OpenSSH 服务器的连接池。 |
| [OpenSSH](https://man.openbsd.org/ssh.1) | 临时转发端口只需 `ssh -L` 或 `ssh -R`，本地 SOCKS 代理只需 `ssh -D`。 |
| [autossh](https://www.harding.motd.ca/autossh/) | 已有可用的 `ssh` 命令，只需在断线后自动重启。 |
| [FRP](https://gofrp.org/en/docs/examples/vhost-http/) | 需要用 `frpc` 和 `frps` 通过自有域名发布内网 Web 服务。 |
| [GOST](https://gost.run/en/concepts/chain/) | 每个连接都要依次经过多个代理。Retriever 的 `via` 列出按顺序尝试的备选出口。 |

| 仓库 | 适用场景 |
|---|---|
| [Retriever](docs/zh-CN/sources.md) | 从外部仓库流式下载镜像和软件包，磁盘缓存可选。发布的制品保存在上游仓库。 |
| [Nexus Repository](https://help.sonatype.com/en/privileges.html) | 团队需要将托管仓库和代理仓库编为一组，并为整组设置访问权限。 |
| [Artifactory](https://docs.jfrog.com/artifactory/docs/virtual-repositories) | 需要用虚拟仓库将同一软件包类型的本地和远程仓库合并到一个 URL 下。 |
| [zot](https://zotregistry.dev/v2.1.23/articles/mirroring/) | 本地 OCI 仓库需要定期或按需同步上游镜像。 |
| [Distribution](https://distribution.github.io/distribution/about/deploying/) | 需要自建镜像仓库，用 `docker push` 存储构建产出的镜像。 |

| DNS | 适用场景 |
|---|---|
| [Retriever SmartDNS](docs/zh-CN/smart-dns.md) | 对选定域名返回 Retriever 的地址，服务器按可见的 SNI 转发 TCP 443 端口上的 TLS 流量。 |
| [AdGuard Home](https://github.com/AdguardTeam/AdGuardHome) | 需要为整个网络过滤广告和跟踪域名。 |
| [dnsmasq](https://thekelleys.org.uk/dnsmasq/doc.html) | 路由器通过 DHCP 分配地址，并将设备名称加入本地 DNS。 |
| [SmartDNS](https://github.com/smartdns/smartdns/blob/master/ReadMe_en.md) | 独立的 SmartDNS 项目比较多个 DNS 服务器返回的 IP 地址，选择访问延迟低的地址。 |

## 参考与开发

[配置](docs/zh-CN/configuration.md)按 YAML → `RETR_*` 环境变量 → CLI 的顺序加载，后者覆盖前者。例如，`RETR_CACHE__MAX_SIZE=2GiB` 和 `--set cache.maxSize=2GiB` 设置同一字段。`retriever generate-schema` 输出已安装版本的 [JSON Schema](docs/zh-CN/configuration.md#json-schema)。

- [完整 YAML 配置](examples/values.yaml) · [YAML 和环境变量示例](examples/configs/README.zh-CN.md) · [容器与 Kubernetes](docs/zh-CN/deploy.md)
- [多个 Linux 实例](docs/zh-CN/install.md#多个实例) · [Windows 服务](desktop/README.zh-CN.md#独立的-windows-服务) · [FRP 兼容性](docs/zh-CN/frp.md)
- [安全与版本验证](SECURITY.zh-CN.md) · [构建、测试与贡献](CONTRIBUTING.zh-CN.md) · [打包](packaging/README.zh-CN.md)
- [Apache 2.0 许可证](LICENSE) · [照片作者和许可](assets/credits.zh-CN.md)
