# 更新日志

[English](CHANGELOG.en.md) · [Русский](CHANGELOG.md) · [简体中文](CHANGELOG.zh-CN.md)

## 0.3.0

- 新增 [SOCKS5 UDP ASSOCIATE](docs/zh-CN/udp.md)，支持直连和外部 SOCKS5 代理。UDP 默认关闭。要启用此功能，请设置 `socks.udp: true` 并配置兼容的出口。
- 可通过独立端口的 `/metrics` 路径获取 [Prometheus 指标](docs/zh-CN/metrics.md)，包括连接数、流量、出站连接结果、SSH 连接池和缓存状态。可用 `metrics.listen`、`RETR_METRICS__LISTEN` 或 `--metrics-listen` 启用。
- SSH 连接池在调度时会考虑延迟、通道建立时间、排队情况、传输速率、流量和反复断线的情况。根据[实测结果](docs/zh-CN/ssh.md#测试连接池参数)，保留了原有的默认限制。
- 使用七种客户端测试了[同一主机上的多个用户名](docs/zh-CN/sources.md#同一主机上的多个用户名)。新增使用独立程序测试 [FRP](docs/zh-CN/frp.md) 和 [VLESS + REALITY + Vision](docs/zh-CN/vless.md) 的兼容性报告。本版本未内置这两种传输方式。

## 0.1.4

- SSH 客户端和服务器可通过文件路径读取密钥和信任列表，也可用 `privateKeyContent`、`hostKeyContent`、`knownHostsContent` 和 `authorizedKeysContent` 直接传入文本。Retriever 在内存中解析 YAML 和环境变量中的多行内容，无需创建临时文件。
- 客户端可用 `serverHostKey` 指定已验证的服务器公钥。如果没有设置此字段、`knownHosts` 和 `knownHostsContent`，则读取运行用户的 `~/.ssh/known_hosts`。没有可信密钥时拒绝连接。
- `RETR_UPSTREAMS` 和 `RETR_SERVER` 中新增的密钥字段支持变量替换。新增 [YAML 和环境变量示例](examples/configs/README.zh-CN.md)，并测试了不使用密钥文件的连接。

## 0.1.3

- 收到 SIGTERM 或按下 Ctrl+C 时，Retriever 停止接受新连接，等待正在进行的数据传输完成，包括通过 SSH 通道的传输。默认等待时间从 5 秒延长至 30 秒，可通过 `shutdownTimeout`、`RETR_SHUTDOWN_TIMEOUT` 或 `--shutdown-timeout` 调整。
- 安装命令现在从 GitHub Releases 下载 `install.sh`。重新运行发布工作流可继续处理该工作流创建的草稿，或恢复 `latest` 标签，已发布的文件保持不变。
- 在 `rust-toolchain.toml` 中固定 Rust 版本。CI 会检查依赖项的许可证和 YAML 与环境变量示例的一致性，使用 Pebble 测试证书签发及续期，并通过模拟服务测试发布重试。
- 新增英文指南、错误报告和功能建议表单、可复现的负载测试，以及解析 Helm、npm 和 PyPI 索引时的内存用量测量结果。

## 0.1.2

- SSH 客户端会拒绝含有 OpenSSH 标记（包括 `@revoked`）的 `knownHosts` 文件。文档给出了防止服务用户修改信任文件的权限设置。接受连接时发生临时错误不会再导致所有监听器停止工作。
- 连接某个目标失败时，其他请求会继续使用原有的出口顺序。`health` 命令检查本地隧道时不会连接目标服务。检查配置时会识别同一域名的自动 TLS 配置冲突。
- 启用身份验证的镜像服务会禁止外部缓存复用响应。修复了对条件请求和多个 `Connection` 请求头或响应头的处理。
- 限制了等待上游数据的时间和并行下载元数据的数量。缓存文件被删除或截断后可以恢复。淘汰缓存条目时无需再对所有条目排序。
- 安装脚本以服务用户的权限检查配置。首次检查失败时会撤销准备工作。脚本可防止覆盖其他程序的可执行文件，并在系统中有 Cosign 时验证所下载二进制文件的签名。
- 仅在成功发布版本号最高的稳定版后才更新容器镜像的 `latest` 标签。

## 0.1.1

- 更换自动签发证书和解析时长所用的库，从依赖树中移除了 `chrono` 和 `humantime`。SSH 和缓存的配置格式保持不变。
- TLS `auto` 模式下，新证书使用 ECDSA P-256 密钥。升级后仍可使用已保存的 P-384 证书和 ACME 账户密钥。证书有效期过了三分之二时开始续期，有效期不足十天的证书也遵循此规则。
- 更新 `sha2` 和 `base64`，保留对原有缓存文件名和 OCI 校验和的兼容性。

## 0.1.0

- 同一个二进制文件可运行 SOCKS5、支持 CONNECT 的 HTTP 代理、本地和远程 TCP 端口转发、SSH 服务器及只读制品镜像服务。各服务可共用动态 SSH 连接池。
- 镜像服务支持 OCI 镜像仓库、Helm、Maven、Gradle、npm、PyPI、Cargo、Go Modules、NuGet、RubyGems、Composer、APT、APK、DNF 和 GitHub Releases。文件默认以流式方式传输。可为磁盘缓存设置容量上限、TTL 或同时设置两者。
- 支持通过 ACME 自动签发 TLS 证书，也可使用自备证书。镜像服务和代理可分别设置凭据。
- Linux amd64 和 arm64 安装脚本支持 systemd、OpenRC、命名实例、升级失败时回滚，以及卸载时保留数据。
- 修复了 OpenRC 服务的启动和状态检查问题。固定了 [russh 的提交版本](https://github.com/Eugeny/russh/pull/887)，以防止关闭通道时内存占用持续增长。
- 新增使用 YAML 和环境变量配置 Docker Compose 和 Kubernetes 的示例。Kubernetes 使用 ConfigMap 保存非敏感配置，使用 Secret 保存密码和 TLS 私钥。
