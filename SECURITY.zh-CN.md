# Retriever 安全指南

[English](SECURITY.en.md) · [Русский](SECURITY.md) · [简体中文](SECURITY.zh-CN.md)

## 报告安全漏洞

请通过 [GitHub 安全公告表单](https://github.com/nikoano/retriever/security/advisories/new)私下报告漏洞。仓库所有者启用[私密漏洞报告](https://docs.github.com/en/code-security/how-tos/report-and-fix-vulnerabilities/configure-vulnerability-reporting/configure-for-a-repository)后，表单才会开放。如果无法使用表单，可以在公开议题中请求私下联系，切勿在议题中披露漏洞细节。

请在私密报告中说明 Retriever 版本、操作系统、处理器架构、安装方式、受影响的运行模式、能复现问题的最小配置，以及预期行为和实际行为。提交前请从示例和日志中删除密码、密钥、令牌、身份验证请求头和带签名的 URL。

## 验证发布版本

Cosign 验证适用于已发布文件。[Mac VPN 构建](desktop/README.zh-CN.md#构建-vpn-版本)需要单独的 Developer ID 签名。请勿随应用分发签名密钥。[Android](android/README.zh-CN.md#安装与更新) 根据 APK 内置签名判断能否直接更新。如果发布说明中标明使用临时密钥，下一次安装需要先卸载旧版本。对于 [iOS 和 iPadOS](ios/README.zh-CN.md)，请用 [verify-signing.sh](ios/verify-signing.sh) 检查应用和扩展的签名、描述文件及共享钥匙串组。

对于 `vX.Y.Z` 格式的标签，[发布工作流](.github/workflows/build.yml)使用 [Cosign 和 GitHub OIDC](https://docs.sigstore.dev/quickstart/quickstart-ci/) 签名。GitHub Releases 会为下列每个文件提供独立的 `<文件名>.sigstore.json` 签名包。

- Linux CLI — `retriever-linux-amd64` 和 `retriever-linux-arm64`。
- Windows 桌面版 — `retriever-desktop-windows-amd64.msi` 和 `retriever-desktop-windows-amd64-portable.exe`。
- macOS 桌面版（启用时）— `retriever-desktop-macos-{amd64,arm64}.dmg`。
- Linux 桌面版 — `retriever-desktop-linux-{amd64,arm64}.{deb,rpm,AppImage}`。
- ARM64 和 x86-64 Android 版 — 从 1.0.0 版起提供 `retriever-android.apk`。
- Linux CLI 安装脚本 `install.sh` 和校验和清单 `SHA256SUMS`。

从 1.3.1 版开始，每个 Linux CLI 二进制文件、桌面版安装包和 APK 都提供两种文件名。例如，`retriever-android.apk` 和 `retriever-android-v1.3.1.apk` 的内容完全相同。安装脚本和自动更新使用不带版本号的文件名。`SHA256SUMS` 列出两种文件名，每个文件名下都有一份相同的 Cosign 签名包。

未启用 macOS 构建的版本不包含 DMG、对应的签名包及 `SHA256SUMS` 中的相应条目。`SHA256SUMS` 还包括 `LICENSE`、`THIRD_PARTY_NOTICES` 和 `image-size.json` 的校验和。这三个文件没有单独的签名包。对于 GHCR 上的容器镜像，工作流会为涵盖 amd64 和 arm64 的镜像索引摘要签名。

验证需要 [Cosign 3](https://docs.sigstore.dev/cosign/system_config/installation/)。请在空目录中用 `sh` 运行下列命令。将 `tag` 设为预期的准确发布标签，将 `asset` 设为单个文件的完整名称。验证桌面版时可使用 `asset=retriever-desktop-windows-amd64.msi` 等文件名。要验证安装脚本或校验和清单，请设置 `asset=install.sh` 或 `asset=SHA256SUMS`。

```sh
set -eu
tag=v0.15.1
asset=retriever-linux-amd64
url="https://github.com/nikoano/retriever/releases/download/$tag"
identity="https://github.com/nikoano/retriever/.github/workflows/build.yml@refs/tags/$tag"
issuer=https://token.actions.githubusercontent.com

curl -fSsL "$url/$asset" -o "$asset"
curl -fSsL "$url/$asset.sigstore.json" -o "$asset.sigstore.json"
cosign verify-blob --bundle "$asset.sigstore.json" \
  --certificate-identity "$identity" \
  --certificate-oidc-issuer "$issuer" "$asset"
```

`chmod +x "$asset" && sudo "./$asset" install` 仅适用于已验证的 Linux CLI 二进制文件。分支上的脚本可能与某个发布版本中的脚本不同。

验证[桌面版](desktop/README.zh-CN.md)安装包后，请按照对应系统的说明安装。桌面版内置更新程序要求 `PATH` 中有 Cosign 3。它会验证所选标签对应的 `SHA256SUMS` 签名，并对照已签名的清单核对安装包的 SHA-256。

请在同一个终端会话中沿用上面的 `identity` 和 `issuer` 验证镜像。

```sh
image="ghcr.io/nikoano/retriever:${tag#v}"
cosign verify --certificate-identity "$identity" \
  --certificate-oidc-issuer "$issuer" "$image"
```

部署时建议在镜像引用中固定已验证的摘要。如果签名、工作流路径或标签与预期不符，请停止安装。

从 0.1.2 开始，[Linux CLI 安装脚本](docs/zh-CN/install.md)会核对所下载二进制文件的 SHA-256 校验和。如果系统的 `PATH` 中有 Cosign，安装脚本还会验证签名是否来自指定标签和工作流。没有 Cosign 时，脚本会发出警告，仅核对校验和后继续安装。如果需要在运行安装脚本前验证脚本本身，请使用发布版本中的签名包。`retr update` 使用当前安装版本内置的脚本。安装本地二进制文件和运行 Retriever 均无需访问 Sigstore。

## 访问控制

- 连接链接和二维码包含敏感信息。导入前请核对上游地址。使用 SSH 时，请为每台设备分配独立密钥并核实 `serverHostKey`。在 Android 和 iOS 本地代理模式下，手机上的其他应用无需密码即可连接 `127.0.0.1:7890`。
- 使用 [`httpsRelay`](docs/zh-CN/configuration.md#httpsrelay) 时请核对两台服务器和固定的 IP，并使用独立凭据。中继能看到目标地址和未加密的内部流量，包括 HTTP 和 SOCKS5 凭据。请使用验证服务器身份的 SSH 或 TLS 保护这一段连接。
- 使用 [turnRelay](docs/zh-CN/configuration.md#turnrelay) 时请通过可信渠道核实双方的公钥。TURN 能看到地址和流量。导出的配置包含客户端私钥、密码和邀请链接，请勿公开。配置无法指定接收邀请链接的外部服务。
- 为镜像服务、通用代理和 SSH 分别设置凭据。普通代理用户可以连接出口主机能够访问的目标。镜像服务仅允许访问已配置的源。
- 只有镜像服务位于隔离网络中时才应使用 `--no-auth`。对于未加密的 SOCKS5 和 HTTP 连接，请使用安全的网络通道。
- [SSH 客户端](docs/zh-CN/ssh.md#验证主机密钥)根据 `knownHosts`、`knownHostsContent` 或 `serverHostKey` 验证服务器密钥。若三者都未设置，则读取运行用户的 `~/.ssh/known_hosts`。Retriever 会拒绝包含 OpenSSH 标记的 `known_hosts` 列表。
- 服务用户不能拥有对 `authorizedKeys`、`knownHosts`、配置文件及其上级目录的写权限。请勿通过命令行参数传入私钥。公开反向隧道后，任何能够连接转发端口的人都可以访问客户端提供的服务。
- 私钥、ACME 目录、缓存和含密码的配置文件应仅允许服务用户和管理员访问。
- [Prometheus 指标](docs/zh-CN/metrics.md)使用独立的监听端口。绑定非回环地址时必须单独配置凭据。请将访问范围限制在监控网络内，远程采集时应使用 TLS。
- 启用 [UDP](docs/zh-CN/udp.md) 后，客户端可以访问所选出口能够到达的 UDP 目标。请仅向可信客户端开放此功能。

## 通过 Hub 访问 Agent

- 为每个 [Agent](docs/zh-CN/management.md) 分配独立的随机令牌。持有令牌者可代表相应的 Agent 上报数据、领取分配给该 Agent 的任务并提交结果。若令牌泄露，请同时更换 `management.hub.clients` 和对应 Agent 中的令牌。面板应使用单独的密码。
- 为每个[目录读取者](docs/zh-CN/management.md#桌面端服务目录)分配独立令牌。禁止记录和缓存 `/v1/services` 的请求和响应。撤销令牌后客户端仍保留已有地址，请另行撤销服务访问权限。
- Hub 监听非回环地址时必须启用 TLS。Agent 通过 HTTPS 连接 Hub。若反向代理负责终止 TLS，请限制对本机 HTTP 端口的访问。请勿在日志中记录 `/v1/report` 和 `/v1/control` 的 `Authorization` 请求头、请求正文和响应正文。
- 报告包含入口名称和地址、路由、软件版本及计数。名称中不要包含敏感信息。Hub 的面板监听非回环地址时必须设置 `dashboard.auth.password`。远程查看时请使用 HTTPS，并将访问限制在可信网络内。
- 在每个客户端上将 `management.agent.role` 设为满足需求的最低权限，默认为 `monitor`。这些权限适用于 Hub 的 Telegram 机器人管理员。确认操作前请核对客户端名称和具体操作。若等待结果超时，请先检查客户端状态。
- 使用 `admin` 时，请仅将审核过的本地配置放入 `management.agent.profiles`。Hub 仅获取配置名称并按名称选择试用。无法通过 Hub 传输 Agent 的 YAML 或执行任意操作系统命令。网页面板保持只读。
- Telegram 管理员可以导出所在实例的本地配置，其中包含所有密钥等敏感信息。在 Hub 上，这也包括 Agent 令牌。请限制对聊天记录和导出文件的访问。

## 独立源

[镜像源设置](docs/zh-CN/sources.md)决定谁可以访问上游仓库。**在 `passthrough` 模式下，即使已启用 `mirror.auth`，Retriever 也不会检查镜像服务密码。** 客户端权限由上游仓库决定。如果仓库允许匿名读取，客户端也可通过此入口匿名读取。请对所有端口实施网络访问控制。同一端口上的多个子域名还可通过可信的前置代理分别设置访问规则。

- 使用 `service` 时，所有持有镜像服务密码的用户都可以使用服务账户的权限读取数据。请仅授予该账户对所需仓库的读取权限。此模式不能与 `--no-auth` 同用。
- 使用 `anonymous` 时，Retriever 访问源时不发送凭据。请确认哪些用户能访问镜像服务本身。
- 发布功能默认关闭。仅为确有需要的 `passthrough` 源启用 `push: true`。写入权限可能允许覆盖标签或版本。Retriever 拒绝 HTTP DELETE 请求。
- 独立源必须使用 HTTPS，并在 Retriever 本身启用 TLS。使用 `host` 时，需在 `manual` 模式下提供 SAN 包含镜像服务和各个独立源域名的证书。仅使用 `port` 时可选择 `auto` 或 `manual`。TLS 在 Retriever 处终止，因此服务器运营者可以看到凭据。请仅使用可信实例。
- 请勿将密码和令牌写入 URL 或明文 YAML。使用环境变量，避免在日志中记录敏感信息，并限制通过 Telegram 导出配置的权限。请核对 `url`、OCI 的 `tokenUrl` 和 PyPI 的 `uploadUrl` 所指定的凭据接收方。
- 未设置 `allowedIps` 时只能访问公网 IP。访问内网仓库时，请为该源设置尽可能小的网段范围，并确认所有目标 IP 都在范围内。可通过 `ca` 字段指定可信的内部证书颁发机构。
- 独立源绕过 Retriever 的磁盘缓存。请同时关闭中间代理的共享缓存，避免将私有响应返回给其他客户端。
