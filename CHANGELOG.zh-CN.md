# 更新日志

[English](CHANGELOG.en.md) · [Русский](CHANGELOG.md) · [简体中文](CHANGELOG.zh-CN.md)

## 1.0.1

- `generate-mobileconfig` 命令为 SmartDNS 描述文件及其 DNS 设置的标识符使用统一的项目前缀 `io.github.nikoano.retriever`。

## 1.0.0

- GitHub Actions 构建 [Retriever Android 版](android/README.zh-CN.md#安装与更新)。GitHub Releases 发布同时支持 ARM64 和 x86-64 的 `retriever-android.apk`、校验和及 Cosign 签名。APK 版本与发布版本一致。
- 标签构建使用 GitHub Secrets 中配置的[固定签名密钥](android/README.zh-CN.md#github-actions-固定签名密钥)为 APK 签名。没有配置任何密钥时，每次构建都会生成新的临时密钥。

## 0.38.0

- Linux 新增[终端界面](docs/zh-CN/install.md#终端界面) `retr tui`、YAML 向导 `retr setup` 及交互式安装 `install -i`，支持服务管理、日志、诊断、统计图表和查看 Hub 代理。
- `retr env` 可批量配置开发工具，支持 16 种客户端、16 种模板、Hub 目录、变更预览和撤销。
- 添加出口时，桌面端和终端向导会在自动生成的 `via` 列表中保留环境变量引用。

## 0.37.0

- 桌面端的[开发工具](desktop/README.zh-CN.md#开发工具)在表单中显示客户端当前设置和建议的更改，并隐藏密码和令牌。
- Docker CLI 支持 IPv4 和 IPv6 CIDR 例外，还可在同一 mixed 端口上同时配置 HTTP 和 SOCKS5。

## 0.36.0

- [Hub](docs/zh-CN/management.md#桌面端服务目录)通过独立读取令牌发布镜像和代理地址，可为每个读取者指定服务列表。
- [桌面端](desktop/README.zh-CN.md#hub-目录)可按需刷新和比较地址，并为客户端或模板选择服务。写入工具设置需要确认。

## 0.35.0

- [桌面端](desktop/README.zh-CN.md#开发工具)新增 pnpm、Yarn 2+、Bun、uv、Cargo、Go、NuGet、Composer、RubyGems 和 Bundler 配置。撤销时会检查多个文件之间的关联设置。
- [模板](desktop/README.zh-CN.md#模板)可生成服务器、容器和 Kubernetes 配置、Poetry 命令及代理变量。导出密钥需要确认。

## 0.34.0

- [桌面端](desktop/README.zh-CN.md#开发工具)新增开发工具页面，可配置 Docker CLI、Gradle、Maven、pip、npm 和 Git。地址可手动输入或从当前配置中获取。
- 写入前可逐项比较设置并选择替换内容。桌面端加密设置保存每个工具的最新备份。

## 0.33.0

- 缺少[会议平台](docs/zh-CN/configuration.md#turnrelaymeetinglink)适配器时，`check` 会发出警告。进入会议超时时，并发请求共享该结果，五秒后可重试。
- [WebRTC 测试](docs/zh-CN/load-test.md#webrtc)覆盖两个参与者通过中间节点交换消息、丢包和一方离开的情况。仍无法通过邀请链接连接 VK 或 Telemost。

## 0.32.0

- VPN 准备过程中固定[会议会话](docs/zh-CN/configuration.md#turnrelaymeetinglink)的地址和传输方式。更改地址或协议后需要重启 VPN。
- Desktop 不会把会议链接作为订阅地址。订阅中的邀请会保存为独立配置。缺少所需的平台适配器时，界面会显示警告。

## 0.31.0

- 核心合并并发的[会议访问](docs/zh-CN/configuration.md#turnrelaymeetinglink)请求，处理网络变化，并在会议结束时关闭连接。临时故障会触发短暂等待。拒绝访问或会议结束后将停止自动请求。
- 即使没有常规出口，Telegram 的 Doctor 也会检查 `turnUdp` 入口。草稿验证不访问网络。

## 0.30.0

- [provider 和 meetingLink](docs/zh-CN/configuration.md#turnrelaymeetinglink) 取代了 `turnRelay.credentials`。Retriever 不再向外部 HTTPS 服务发送邀请链接或令牌。静态 TURN 继续使用 `address` 和 `auth`。
- 可以保存和编辑配置中的邀请链接。连接需要获得授权的平台适配器。应用未内置此适配器，会提示用户并停止连接，不会尝试直连。

## 0.29.2

- [TURN 临时凭据](docs/zh-CN/configuration.md#turnrelaycredentials)正常到期不再增加 SSH 重连延迟，缩短了频繁更新凭据时反向端口转发的中断时间。

## 0.29.1

- [TURN 接收端](docs/zh-CN/configuration.md#turnrelay) 在请求取消时释放 TCP 流，即使本地服务没有响应。正常停止时允许正在进行的传输在 `shutdownTimeout` 内完成。
- 网络变化会使尚未完成的握手失效。选择备用 UDP 出口时会考虑 TURN 连接故障。临时凭据到期前，客户端会通知接收端关闭 QUIC。
- TUN 按协议过滤 TURN 和凭据服务地址。即使后续只有短数据包，UDP 重组也会释放过期分片。

## 0.29.0

- [meetingLink](docs/zh-CN/configuration.md#turnrelaycredentials) 可填写 Yandex Telemost 邀请链接。链接只发送到所选的 HTTPS 服务。配置显示平台名称。此功能不会授予 Yandex TURN 或媒体服务器访问权限。
- 新增双进程模拟丢包的[本地 DataChannel 测试](docs/zh-CN/load-test.md#webrtc)。WebRTC 仅用于测试。

## 0.28.0

- Desktop、Android 和 iOS 可导入 [TURN 出口](docs/zh-CN/configuration.md#turnrelay)。保存前可查看 TURN 服务器、接收端和凭据服务。使用凭据服务的移动配置可手动修改会议链接。
- VPN 固定 TURN 和凭据服务的地址。Windows 和 Linux 仅允许所选的 TURN 协议和端口。出口是否支持 UDP 单独判断。

## 0.27.0

- [turnRelay](docs/zh-CN/configuration.md#turnrelay) 可用 `credentials` 代替固定密码。客户端向指定的 HTTPS 服务请求临时访问权限，仅接受匹配所选 TURN 地址和传输方式的凭据。
- 可在 `meetingLink` 中手动提供 VK 通话邀请链接。链接将发送至支持该集成的凭据服务。仅凭链接无法直接连接 VK。

## 0.26.0

- [turnRelay](docs/zh-CN/configuration.md#turnrelay) 支持 SSH 反向转发、HTTP(S)、SOCKS5 和无 Vision、REALITY 的 VLESS TLS。VPS 上的 `tcp` 模式将数据流转发到固定地址。使用 SOCKS5 UDP 时请选择 `socks5`。
- 切换配置时，接收端和本地 UDP 入口在重启前释放端口。

## 0.25.0

- 新增 [turnUdp 和 turnServer](docs/zh-CN/configuration.md#turnrelay) 入口，通过 TURN 将 UDP 转发到 VPS 上指定的服务。客户端可使用 UDP、TCP 或 TLS 连接 TURN。
- 使用 `turn-keypair` 生成 Ed25519 密钥进行双向身份验证。`doctor` 检查到接收端的连接，`health` 检查本地 UDP 端口。

## 0.24.0

- 为使用 RKN/TSPU 白名单的网络添加 [`httpsRelay`](docs/zh-CN/configuration.md#httpsrelay)。可以通过可访问的自有 HTTPS 中继连接 OpenSSH、HTTP(S)、TCP 模式的 SOCKS5 或未启用 Vision 的 VLESS TLS。默认关闭。
- VPN 固定第一台服务器的地址，继续验证 TLS 和 SSH 主机密钥。中继不可用时，仅尝试已配置的备用出口。CONNECT 不传输 UDP。
- YAML、ENV、配置模式和 Telegram 向导支持中继设置。通过链接或二维码导入时会显示两台服务器的地址。订阅中的中继变更后需要重新选择连接。
- IPv4 头校验失败的数据包不再占用 TUN 的 UDP 队列。Windows VPN 路由明确关闭路由发布和地址自动配置。
- Android 显式将应用数据排除在云备份和设备迁移之外。所选应用计数使用界面语言。
- 手动运行 Release 时可启用 `multilingual_notes`，生成俄语、英语和简体中文发布说明。文档链接指向对应的发布标签。

## 0.23.0

- [iPhone 和 iPad 客户端](ios/README.zh-CN.md)基于共享 Rust 核心，支持通过 Packet Tunnel 建立全隧道 VPN、按需连接和本地代理。安装需要 Apple 签名。
- 支持通过链接、YAML 和二维码导入，使用钥匙串保存配置，提供出口检查、统计及可选的 `monitor` 权限 Agent。扩展只能读取选中的 VPN 连接。
- 桌面端使用 `tree-sitter-yaml` 高亮 YAML 语法。移除 `syntect` 和 `bincode` 依赖。

## 0.22.1

- 修复 OpenSSH 反向转发使用 `localhost` 时的问题。取消请求和关闭反向通道时会唤醒 SSH 队列。被动 Agent 占用通道时，连接池仍可为用户流量增加连接。
- TUN 限制待处理的入站 UDP 数据报，包括 SOCKS5 建连期间收到的报文。修复 DoH 的 IPv4 和 IPv6 超时、故障转移及缓存期限。SmartDNS 检查 DB-IP 缓存完整性，并在停止时结束后台更新。
- 镜像可识别名称以 `.tgz` 结尾的 npm 包，重定向后按最终地址解析相对链接，并避免缓存经过 URL 编码的可变索引。独立源对已识别的元数据会先等待空闲处理名额再连接。
- 修复继承 Hub 时的试用配置校验、Telegram 向导的 SSH 输入、恢复后的统计历史及刷新失败后的图表显示。
- Desktop 重置时清除未保存的偏好和 SSID。修复 Host 排除规则、含 `#` 路径和带 UTF-8 BOM 的 Base64 订阅导入。
- Android 从通知返回时保留所选配置，重启后遵循始终连接 VPN 设置，并在应用被卸载时提示。修复连续停止和启动时的竞态。
- CLI 在整段环境配置之后应用各个字段，报告编码错误时不输出值。无法查询服务状态时安装脚本中止更新。

## 0.22.0

- [Retriever Desktop](desktop/README.zh-CN.md#macos-上的-vpn) — 新增包含 VPN 系统扩展的 macOS 构建，支持通过一个远程上游建立全隧道。安装需要 Developer ID 签名和 macOS 授权。普通 DMG 不含 VPN。

## 0.21.0

- [Retriever Android](android/README.zh-CN.md) 支持 VPN、分流和本地代理。可通过链接、二维码或 YAML 从 Desktop 转移上游。
- 配置使用 Android Keystore 加密。可在手机上填写 Hub 地址和令牌以启用监控。
- Hub 汇总数据包含通过 TUN 的 TCP 连接数和传输字节数。

## 0.20.1

- Wi-Fi 导致配置切换时，[Desktop](desktop/README.zh-CN.md) 会拒绝过期的保存和删除操作。托盘会检查尚未保存的 VPN 设置。macOS 保留网络名称末尾的空格。
- Linux 的新配置存储使用独立密钥。重置后仍能访问其他目录中的配置，包括旧版 v1 文件。即使重新加载了 nftables，VPN 恢复操作也会清理会话路由。使用应用规则时，发往隧道系统 DNS 地址的查询默认通过 VPN。
- 为兼容 GPUI 的 zbus 分支回移了 RUSTSEC-2026-0724 修复。Linux 打包时下载工具失败会重试并打印下载地址。
- `check` 会验证 Agent 试用配置中的文件、SSH 反向转发目标、下载 GeoIP 数据库所需的目录以及 `direct` 和 `tls.mode: off` 中的多余字段。
- 独立 OCI 源会返回下一页链接，改写 npm 元数据时会处理 HTTP 前置条件。SOCKS5 UDP 的 TCP 控制连接遵循代理退避规则。
- Telegram 分批发送过长的告警列表，并显示当前试用配置的出口。切换入口时保留 Agent 历史。修复了使用 CRLF 构建时面板加载失败和压力测试中重复统计 SSH 套接字的问题。

## 0.20.0

- Linux 和 Windows 的 [Retriever Desktop](desktop/README.zh-CN.md) 可以仅让选定的应用、域名和子网通过 VPN，或让它们直连。原有设置仍使用全局 VPN。
- VPN 服务器不可达时，已允许的直连仍可继续。如果本地 TUN 停止工作，断网保护将阻断流量，直到 VPN 恢复或关闭。

## 0.19.0

- Linux 和 Windows 的 [Retriever Desktop](desktop/README.zh-CN.md) 新增基于 TUN 和 Wintun 的全局 VPN，支持域名和子网路由。
- VPN 模式启用断网保护，支持网络变化后恢复。可通过 `--restore-vpn` 清除崩溃后遗留的规则。VPN 模式默认关闭。

## 0.18.0

- 共享核心新增支持 IPv4 和 IPv6 的 [TUN 模式](docs/zh-CN/tun.md)。Linux 上的 `retriever tun` 使用已有接口和配置中的出口链。系统路由及 DNS 需单独配置。
- 按域名和 CIDR 选择 TCP 与 UDP 路由，53 端口的 DNS 使用 DoH。当同一 IP 对应的域名路由冲突时，阻止新连接直至冲突过期。
- TUN 中的普通 UDP 只使用第一个出口，该出口必须是 `direct` 或支持 UDP ASSOCIATE 的 SOCKS5。SSH、HTTP(S) 和 VLESS 不传输数据报。原有 SOCKS5 和 `mixed` 入口行为保持不变。

## 0.17.1

- Telegram 机器人改用消息下方的内联按钮。仅保留 `/start` 和 `/menu` 用于打开主菜单。输入值或导入 YAML 时，向导会将以 `/` 开头的文本作为数据。可点击取消按钮退出输入模式。
- 导航时更新当前消息，向导支持返回上一个问题。通知、文件和后台任务结果单独发送。

## 0.17.0

- Desktop 支持通过 `retriever://` 或二维码分享单个连接，并可导入 `socks5://` 和 `vless://`。添加前可预览协议和地址，新配置不会自动启动。
- HTTPS 订阅更新所选出口前会检查连通性。更新失败时保留原配置。
- Telegram 的 `/qr` 命令经确认后发送个人草稿中单个出口的二维码。链接和二维码可能包含密码、UUID 或 SSH 私钥。
- `generate-mobileconfig` 命令可为 iPhone 和 iPad 生成使用 DoH 或 DoT 的 SmartDNS 描述文件。

## 0.16.2

- Windows MSI 安装向导会显示版本信息并在安装或升级前要求确认。安装后可以选择启动应用。再次运行同一安装包可以修复或卸载。
- Windows 窗口最小化后保留在任务栏。从托盘恢复时会保留最大化状态。

## 0.16.1

- Windows 上的 Retriever Desktop 由 Windows Installer 安装、更新和卸载。首次迁移时，请从托盘退出，卸载旧版 EXE 安装的应用，选择“否”以保留数据，然后安装 MSI。
- 内置更新程序使用 Cosign 验证校验和清单的签名，再核对 MSI 的 SHA-256。免安装运行和管理独立 Windows 服务时，请使用 `retriever-desktop-windows-amd64-portable.exe`。

## 0.16.0

- 新增 `type: mixed` 入口，可在同一端口使用 SOCKS5 和支持 CONNECT 的 HTTP 代理。两种协议共用路由和凭据。监听非回环地址时必须进行身份验证。

## 0.15.1

- GitHub Actions 默认构建 Linux 和 Windows 桌面版。在 Release 工作流中启用 macOS 后，必须同时生成 Intel 和 Apple Silicon 的 DMG 才能发布。
- macOS 桌面版检查更新时会跳过不含当前处理器对应 DMG 的版本。

## 0.15.0

- Hub 的 Telegram 机器人在 `/instances` 中新增客户端管理。Agent 在本地授予权限。默认角色 `monitor` 保持原有行为，不轮询任务。
- `diagnostics`、`control` 和 `admin` 角色逐步开放路由检查、SSH 重连、入口开关和预设本地配置试用。更改需要确认。网络中断时，Agent 的回滚计时器仍会运行。
- 配置、JSON Schema 和 YAML/ENV 示例新增角色、时间间隔和本地配置。Web 面板仍为只读。

## 0.14.0

- 同一 Retriever 实例可启用 Hub、Agent 或两种角色。Agent 通过所选出口使用 HTTPS 上报统计信息，即使 Hub 不可用也会继续服务客户端。
- 统计面板新增实例选择器，Telegram 新增 `/instances`、详情页和通知。远程统计信息仅可查看，历史记录保存在 Hub 内存中。
- 设置 `management.agent.wakeSsh: false` 后，报告只使用已建立的 SSH 会话，不会阻止连接池进入空闲状态。新增 Hub 和两种 Agent 配置的 YAML 和 ENV 示例。

## 0.13.0

- 修复了 `retriever health` 遗漏镜像额外端口的问题。健康检查和启动验证共用一份监听地址列表。
- 新增面向 YAML 编辑器的 `retriever generate-schema` 命令。CLI、Telegram 和桌面版共享字段定义。桌面版配置中的入口禁用逻辑移入核心。现有配置语法保持不变。
- 共享镜像与独立源共用 OCI 处理及元数据遍历逻辑。拒绝含重复认证参数的歧义响应。PyPI HTML 解析器只改写标签中的链接，保留普通文本、注释和脚本。
- Prometheus 指标由 TextEncoder 输出，跳过没有数据的指标族。SSH 与其他连接共用流量统计逻辑。SmartDNS 不再重复解析 DoH 查询。
- 桌面版使用 clap 解析应用和安装程序的参数。Windows 通过 Native Wi-Fi API 读取网络名称，部分系统需授予位置访问权限。
- 使用 uuid 库生成和解析 UUID，仍要求使用带连字符的格式。

## 0.12.0

- 新增使用独立域名或端口的 HTTPS 软件源。上游支持匿名、服务账号或客户端凭据。共享镜像仍为只读。
- 显式允许后，客户端可以通过 OCI、Maven、Gradle、npm、PyPI、Cargo、NuGet 和 RubyGems 发布。独立源不使用磁盘缓存。
- Telegram 向导新增软件源设置，`examples/values.yaml` 提供带注释的完整示例。新增配置、域名、端口、授权以及本地 HTTPS 发布测试。

## 0.11.0

- 桌面版新增 24 小时图表、SSH 连接池和各个会话、TLS 证书有效期、SmartDNS、UDP 与镜像缓存统计。关闭 Web 面板也能查看这些数据。Web 面板和 JSON 接口新增 `1m` 时间范围。
- 从睡眠唤醒或本地 IP 地址变化后，桌面版和 Windows 服务会检查 SSH 会话、清除 DNS 缓存及重试等待时间并恢复 Telegram 轮询。正常的连接会保留。
- Telegram 向导支持为 SSH 出口选择 SSH 代理或填写私钥口令，并检查字段冲突。Telegram 报告新增双向 UDP 计数及更多 SSH 连接池指标。
- GitHub Actions 新增文档链接、翻译、示例和版本检查。

## 0.10.1

- Desktop 在切换端口前检查系统网络配置。启动或保存失败时会尝试恢复之前的工作配置。恢复网络设置失败也可停止服务或退出。
- 从停止状态试运行时，配置也会标记为临时。切换永久配置时 Telegram 跟随所选出口。按 Wi-Fi 切换时保留内存中的 YAML 草稿。
- 应用或回滚配置期间停止服务会遵守 `shutdownTimeout`，受管实例在等待活跃通道结束前撤销就绪状态。
- 版本检查和下载在后台运行。更新程序等待自动连接的配置启动成功，并离线复核签名。修复 Windows 服务停止等待及 EXE 回滚后注册信息不一致的问题。
- 当路径与 GitHub Releases 重叠时，已配置的 `fixed` 和 `helm` 源优先。DNS 和 DoH 遇到 `SERVFAIL` 时尝试备用服务器。HTTPS 总连接数包含握手失败的连接。
- Release 工作流在创建标签前核对服务端与桌面端版本。

## 0.10.0

- 新增基于 Rust 和 GPUI Kit 的 [Retriever Desktop](desktop/README.zh-CN.md)，支持 Windows、Linux 和 macOS。包括设置向导、YAML 编辑器、加密配置文件、托盘、各入口开关和统计图表。可将 Telegram 的临时配置保存为新配置文件。
- 可按需启用系统代理和 DNS、将配置绑定到 Wi-Fi、查询指定出口的 IP、复制客户端设置，或为启动的程序传入代理环境变量。
- SSH 客户端支持带口令的私钥及 SSH Agent，仍需验证主机密钥。
- 服务端 CLI 与桌面应用共用 `retriever_core` 库。保留现有 Linux 命令、配置格式及服务端容器镜像。
- 新增 EXE、DEB、RPM、AppImage 和 DMG 构建、校验签名的更新流程、独立的 Windows 服务，以及 Linux CI 图形界面测试。

## 0.9.1

- 关闭服务时，Retriever 在共用的 `shutdownTimeout` 时限内等待活跃的反向 SSH 通道完成传输。再次发送信号可立即结束等待。
- 调整 YAML 字段顺序或显式填写默认值后，重载配置会保留连接。路由、凭据及密钥文件的变更仍会生效。`check` 可检测同一端口上的地址冲突，包括 `0.0.0.0` 与 `127.0.0.1`。
- Telegram 的 SSH 重连确认会显示出口名称。配置变更后，旧重连按钮失效。
- `health` 通过 procfs 检查 TCP 监听状态，不会建立客户端连接或增加错误计数。修正了面板中 CPU 与 RSS 图表的标签。
- 镜像将 Gradle 插件标记 POM 的签名和校验文件发送到与 POM 相同的仓库。以 `github/` 或 `releases/` 开头的 Helm Chart 相对路径会保留原始来源。
- CI 在 Chromium 中检查界面，使用编译后的 CLI 测试服务管理，并要求 Rust 行覆盖率至少为 85%。

## 0.9.0

- 单进程支持[多个监听入口](docs/zh-CN/configuration.md)，可为每个入口分别设置有序的 `via` 出口列表。指向同一 SSH 出口的端口共用连接池。在非回环地址上开放匿名 SOCKS5 需要显式设置 `auth.enabled: false`。
- 新增内置[只读面板](docs/zh-CN/dashboard.md)，显示图表、监听端口、出口和 SSH 会话。接口为 `/stats` 和 `/stats.json`，可选配用户名和密码。
- [Telegram](docs/zh-CN/telegram.md) 和 Prometheus 按入口名和出口名显示统计信息。机器人可独立选择路由。Doctor 逐条检查路由。应用或回滚配置时，未变更路由上的连接会保留。
- 新增使用一个 Deployment 提供四个 NodePort 的 [Kubernetes 示例](docs/zh-CN/deploy.md#multi-ssh)。安装脚本通过了 Ubuntu 24.04 的 ShellCheck 0.9.0 检查。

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
