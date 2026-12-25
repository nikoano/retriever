# Retriever 安全指南

[English](SECURITY.en.md) · [Русский](SECURITY.md) · [简体中文](SECURITY.zh-CN.md)

## 报告安全漏洞

请通过 [GitHub 安全公告表单](https://github.com/nikoano/retriever/security/advisories/new)私下报告漏洞。仓库所有者启用[私密漏洞报告](https://docs.github.com/en/code-security/how-tos/report-and-fix-vulnerabilities/configure-vulnerability-reporting/configure-for-a-repository)后，表单才会开放。如果无法使用表单，可以在公开议题中请求私下联系，切勿在议题中披露漏洞细节。

请在私密报告中说明 Retriever 版本、操作系统、处理器架构、安装方式、受影响的运行模式、能复现问题的最小配置，以及预期行为和实际行为。提交前请从示例和日志中删除密码、密钥、令牌、身份验证请求头和带签名的 URL。

## 验证发布版本

对于符合 `vX.Y.Z` 格式的标签，[发布工作流](.github/workflows/build.yml)通过 [Cosign 和 GitHub OIDC](https://docs.sigstore.dev/quickstart/quickstart-ci/) 为两个平台的二进制文件、`install.sh` 和 `SHA256SUMS` 签名。GitHub Releases 会为每个签名文件提供单独的 `.sigstore.json` 签名包。对于 GHCR 上的容器镜像，工作流会为涵盖 amd64 和 arm64 的镜像索引摘要签名。

以下示例需要 [Cosign 3](https://docs.sigstore.dev/cosign/system_config/installation/)，适用于 0.3.0 发布后的 Linux amd64 环境。请把 `tag` 设为要验证的准确版本标签。使用 arm64 时，请改为 `asset=retriever-linux-arm64`。请在空目录中运行这些命令。

```sh
set -eu
tag=v0.3.0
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

验证通过后，可执行 `chmod +x "$asset" && sudo "./$asset" install` 安装本地二进制文件。要验证安装脚本或校验和文件，请将上例中的文件名改为 `asset=install.sh` 或 `asset=SHA256SUMS`，再执行相同的验证步骤。分支上的脚本可能与某个发布版本中的脚本不同。

请在同一个终端会话中沿用上面的 `identity` 和 `issuer` 验证镜像。

```sh
image="ghcr.io/nikoano/retriever:${tag#v}"
cosign verify --certificate-identity "$identity" \
  --certificate-oidc-issuer "$issuer" "$image"
```

部署时建议在镜像引用中固定已验证的摘要。如果签名、工作流路径或标签与预期不符，请停止安装。

从 0.1.2 开始，[安装脚本](docs/zh-CN/install.md)会核对所下载二进制文件的 SHA-256 校验和。如果系统的 `PATH` 中有 Cosign，安装脚本还会验证签名是否来自指定标签和工作流。没有 Cosign 时，脚本会发出警告，仅核对校验和后继续安装。如果需要在运行安装脚本前验证脚本本身，请使用发布版本中的签名包。`retr update` 使用当前安装版本内置的脚本。安装本地二进制文件和运行 Retriever 均无需访问 Sigstore。

## 访问控制

- 为镜像服务、通用代理和 SSH 分别设置凭据。普通代理用户可以连接出口主机能够访问的目标。镜像服务仅允许访问已配置的源。
- 只有镜像服务位于隔离网络中时才应使用 `--no-auth`。对于未加密的 SOCKS5 和 HTTP 连接，请使用安全的网络通道。
- [SSH 客户端](docs/zh-CN/ssh.md#验证主机密钥)根据 `knownHosts`、`knownHostsContent` 或 `serverHostKey` 验证服务器密钥。若三者都未设置，则读取运行用户的 `~/.ssh/known_hosts`。Retriever 会拒绝包含 OpenSSH 标记的 `known_hosts` 列表。
- 服务用户不能拥有对 `authorizedKeys`、`knownHosts`、配置文件及其上级目录的写权限。请勿通过命令行参数传入私钥。公开反向隧道后，任何能够连接转发端口的人都可以访问客户端提供的服务。
- 私钥、ACME 目录、缓存和含密码的配置文件应仅允许服务用户和管理员访问。
- [Prometheus 指标](docs/zh-CN/metrics.md)使用独立的监听端口。绑定非回环地址时必须单独配置凭据。请将访问范围限制在监控网络内，远程采集时应使用 TLS。
- 启用 [UDP](docs/zh-CN/udp.md) 后，客户端可以访问所选出口能够到达的 UDP 目标。请仅向可信客户端开放此功能。
