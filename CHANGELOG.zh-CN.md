# 更新日志

[English](CHANGELOG.en.md) · [Русский](CHANGELOG.md) · [简体中文](CHANGELOG.zh-CN.md)

## 0.8.0

- 在 [Telegram](docs/zh-CN/telegram.md) 中可以手动运行 Doctor 检查草稿中的每个出口。每次应用前也会自动检查。如果配置的出口全部不可用，现有服务保持不变。部分失败时，机器人会先显示结果，再请求确认。
- 服务在后台切换。试用时可设置定时回滚到上一份可用配置。选择保留配置会取消计时器，新配置仅保存在内存中。
- [REALITY](docs/zh-CN/vless.md) 检查目标是否指向自己的监听端口，网站连接空闲一分钟后才会关闭。连接 VLESS 服务器失败后会短暂退避。统计区分四种 VLESS 模式，CI 使用 Xray-core 和 sing-box 进行互操作测试。
- 可通过 `retr uuid`、`retr reality-keypair` 或 Telegram 配置菜单生成访问凭据。
- [更新](docs/zh-CN/install.md)支持可信的本地二进制文件或 HTTPS 镜像中的版本目录。一次只能执行一个更新任务。

## 0.7.0

- 新增五个[内置网站](docs/zh-CN/https.md)，每个网站都有中、英、俄三种语言，每种语言有 10 个页面，包含目录、插图、文章和计算器。通过 `http.site.theme` 或 `RETR_HTTP__SITE__THEME` 选择主题，仍可使用 `http.site.directory` 提供自己的静态文件。
- [VLESS 客户端和服务端](docs/zh-CN/vless.md) 支持 TLS 和 REALITY，均可选用 Vision。四种组合均通过了与 Xray-core 和 sing-box 的双向互操作测试。可执行 `retriever licenses` 查看 beam 许可说明。
- [Telegram 向导](docs/zh-CN/telegram.md) 支持选择主题和配置 REALITY、Vision。新模式均配有 [YAML 和 ENV 示例](examples/configs/README.zh-CN.md)。
- [负载测试](docs/zh-CN/load-test.md) 覆盖所有内置网站、HTTPS CONNECT 和四种 VLESS 组合。

## 0.6.0

- [HTTPS 代理](docs/zh-CN/https.md)可以在同一端口提供公开静态网站和需要认证的 HTTP CONNECT 服务。HTTPS 出口支持通过 `caFile` 配置私有证书颁发机构。
- 新增 [VLESS 客户端和服务端](docs/zh-CN/vless.md)，支持通过 TLS 传输 TCP 并验证证书。已与 Xray-core 和 sing-box 完成双向互操作测试。
- 可在 [Telegram](docs/zh-CN/telegram.md) 中通过 `/config` 使用模板创建草稿或导入 YAML、验证配置、在服务器上试用并恢复启动设置。切换时会断开现有连接。机器人保留启动时的访问权限和路由。
- 管理员在私聊中确认后，可下载完整的启动配置、临时配置和自己的草稿，包含所有密钥和密码。重启会清除 Retriever 中的临时配置，Telegram 仍可能保留相关消息和文件。

## 0.5.1

- [Telegram](docs/zh-CN/telegram.md) 的 `/sources` 命令按来源显示列表和 GeoIP 状态，分别记录成功检查与观测到的变化。手动刷新在后台运行，每个阶段有独立的超时设置。
- `/why` 只使用符合所选路由的 IP 验证 TLS。Telegram 请求、列表刷新和 GeoIP 下载不再影响客户端连接统计。新增 SNI 传输失败计数。
- 新增 [SmartDNS 的 Compose 和 Kubernetes 部署示例](docs/zh-CN/deploy.md#smartdns)，支持 YAML 和环境变量配置、客户端访问限制以及持久化存储。
- [DNS 负载测试](docs/zh-CN/load-test.md)现已覆盖 A 和 AAAA 查询、GeoIP 路由以及 CIDR 优先级。

## 0.5.0

- [SmartDNS](docs/zh-CN/smart-dns.md) 可以在不配置 `rules` 和 `publicIp` 的情况下仅提供 DNS 解析。可选的普通 DNS 支持 UDP 和 TCP 53 端口。DNS 和 SNI 可分别按客户端 IP 和 CIDR 控制访问。
- [路由规则](docs/zh-CN/routing.md) 使用 `default`、`direct` 和 `proxy`，支持域名、IPv4 和 IPv6 网段、国家、21 个内置配置和五个分组。itdog 别名改为在 `sources` 中填写完整 URL。旧版 `include` 迁移至 `proxy.domains`，`exclude` 迁移至 `direct.domains`。请按新优先级核对重叠规则。
- 仅在按国家路由时自动更新 GeoIP。支持 DB-IP Country Lite、自定义 HTTPS 来源和本地 CSV 文件。下载失败时保留上次有效的副本。
- [Telegram 机器人](docs/zh-CN/telegram.md) 显示实例状态并解释域名路由，支持通知、刷新规则、清理缓存和重新连接 SSH。统计信息仅保存在内存中。机器人默认关闭。
- 新增 DNS 和 SNI 计数器以及 [DNS 负载测试](tests/load.zh-CN.md)。

## 0.4.0

- 新增适用于 Android 和其他 DoT、DoH 客户端的 [SmartDNS](docs/zh-CN/smart-dns.md)。DNS 无需登录。SNI 代理在 TCP 443 端口上转发选定域名的 TLS 流量。DoH、自动证书签发和使用单独主机名的 HTTPS 镜像服务可以共用该端口。
- SmartDNS 规则支持预设配置、子域名、本地与远程列表、额外域名和排除项。列表自动更新，无需重启。更新失败时保留上次有效的副本。
- [共用 DNS 设置](docs/zh-CN/configuration.md#dns)取代了本地构建版本 0.3.1 中的 `mirror.dnsOverHttps`。SmartDNS 和使用远程出口的镜像服务默认使用 DoH，镜像服务直连时使用系统 DNS。可通过 `doh` 或 `system` 模式为所有服务指定解析方式。
- 新增 DNS 故障切换、自定义服务器列表、额外解析器和排除项。[YAML 和环境变量示例](examples/configs/README.zh-CN.md#smartdns)涵盖独立部署和与镜像服务共同部署。

## 0.3.1

- 可通过 `mirror.dnsOverHttps` 启用 [DNS over HTTPS](examples/configs/mirror-doh.yaml)。DNS 查询和下载使用同一出口。镜像服务在连接前会验证解析得到的 IP 是否为公网地址。默认仍使用系统 DNS。`retr doctor` 也会使用镜像服务的 DNS 设置。
- 修复了 OCI 标签列表的分页问题。`rel="next"` 链接指向镜像服务，并保留镜像仓库前缀或 containerd 的 `ns` 参数。
- 按摘要访问同一 OCI 资源时，不同的 `Accept` 请求头不再产生重复的缓存条目。现在可以缓存指定标签的 GitHub Releases 附件。对于 `fixed` 来源，需要由源站指定缓存有效期或设置 `cache.ttl`。
- 即使没有本地监听端口，`retr health` 也会检查[反向 SSH 端口转发](docs/zh-CN/ssh.md)是否已注册。请使用服务账户，在与服务相同的 Linux 网络命名空间中运行此命令。
- CI 在 amd64 和 arm64 上启动构建好的镜像，分别检查两种 Compose 配置和两种 Kubernetes 配置。README 也已改为使用服务账户检查安装后的配置。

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
