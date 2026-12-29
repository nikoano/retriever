# Retriever 任务清单

[English](BACKLOG.en.md) · [Русский](BACKLOG.md) · [简体中文](BACKLOG.zh-CN.md)

## 首个版本

### 代理与隧道

- [x] 将客户端、服务端和镜像服务打包为一个独立的 Rust 可执行文件和一个容器镜像。配置优先级从高到低依次为命令行、环境变量和 YAML。
- [x] 支持独立启用 SOCKS5、支持 CONNECT 的 HTTP 代理、镜像服务以及本地或远程 TCP 端口转发。镜像服务和代理分别使用独立的凭据。
- [x] 支持直连、由远端解析 DNS 的外部 SOCKS5 代理、HTTP CONNECT、HTTPS 代理和 SSH。镜像服务可直接使用出站连接。仅启用镜像服务时，保持 SOCKS5 和 CONNECT 关闭。
- [x] 实现 SSH 客户端和服务端。验证与 OpenSSH 的互操作性，包括在远端未安装 Retriever 时，镜像服务与本地 SOCKS5 监听器共用一个连接池。
- [x] 按列表顺序选择第一个可用的上游。上游发生故障或恢复时，只切换新连接，保留现有数据流。区分上游故障和仓库返回的 401、404 等响应。仅在显式配置后才允许回退到直连。

### 动态 SSH 连接池

- [x] 按 SSH 上游统计活跃的 TCP 转发通道数，将新通道分配给负载最低的连接。限制连接数、通道数、并发握手数和等待队列长度。
- [x] 负载上升时将正在建立的连接计入总数。测试 10,000 个并发请求、过载处理和断线恢复。
- [x] 负载下降时允许活跃通道完成传输。连接数超过下限时，在连接连续空闲达到 `idleTimeout` 后将其关闭。再次使用时重置计时器。
- [x] 设置 `minConnections: 0` 时，空闲期间不在后台建立 SSH 连接，健康检查也不例外。远程端口需要持续可用时，为远程转发保留连接。

### 镜像服务与访问控制

- [x] 在同一域名下提供所有软件源，支持共用基础 URL 或指定路径。OCI 保留标准 `/v2/` 前缀，必要时在仓库名中指定镜像仓库的域名。
- [x] 能够唯一确定软件源时允许使用通用用户名。其他请求必须使用软件源专用的用户名或显式路径。拒绝配置冲突的请求，也不能仅凭镜像名在多个候选仓库中猜测。
- [x] 支持通过各客户端原生的身份验证机制使用同一密码。默认要求身份验证。可通过命令行、环境变量或 YAML 单独关闭镜像服务的身份验证，此时 npm 和 PyPI 必须显式指定路径。
- [x] 将访问镜像服务的凭据与上游凭据分开。仅允许对已配置的软件源进行只读访问。检查目标地址和重定向，禁止任意转发和访问内部服务地址，避免将密钥等敏感信息写入日志或发给第三方。
- [x] 使用大小受限的缓冲区流式传输大文件。重写元数据中的链接并处理 CDN 重定向，使客户端始终通过镜像服务下载制品。

### 软件源与实际客户端测试

- [x] 在 Docker Hub、Quay、GHCR 和 registry.k8s.io 上测试身份验证、标签、摘要、多架构镜像、清单、镜像层和分段下载。
- [x] 仅当 containerd 的 `ns` 参数指向允许访问的镜像仓库时才接受该参数。验证原始镜像名保持不变。提供 k3s、k0s、使用 containerd 的 Kubernetes、CRI-O、Docker Engine 和 Podman 的配置说明。
- [x] 支持 Maven Central、Gradle Plugin Portal 和 Gradle Distributions，包括通过 Gradle Wrapper 下载发行包。
- [x] 支持 npm 和 PyPI 的元数据和归档文件，包括 Simple API 的 HTML 和 JSON 格式。
- [x] 支持 Helm HTTP 仓库、索引、Chart 归档文件和 OCI 路由。使用 Helm CLI 测试 HTTP 仓库。
- [x] 使用 Helm CLI 通过镜像服务的身份验证并下载 OCI Chart。
- [x] 使用 Argo CD 分别从 Helm 仓库和 OCI 仓库部署应用，验证同步状态、Pod 启动情况和服务响应。
- [x] 支持 Cargo 稀疏索引、Go Modules（GOPROXY）、NuGet、RubyGems 和 Composer。
- [x] 支持 Debian 和 Ubuntu 的 APT、Alpine 的 APK 以及 RPM/DNF。在保留客户端标准签名验证的情况下测试索引更新和软件包安装。
- [x] 将 GitHub 域名替换为镜像服务域名即可按版本或 `latest` 下载 GitHub Releases 附件。由 Retriever 处理重定向。
- [x] 为固定源站提供可配置的 HTTP 反向代理。管理员指定基础 URL 和允许访问的路径，客户端只能请求该源站范围内的资源。启用前验证这些限制。

### 镜像服务的可选磁盘缓存

- [x] 默认不将容器镜像和软件包写入磁盘。支持在命令行、环境变量和 YAML 中设置缓存开关及限制。通用代理和隧道不使用缓存。
- [x] 要求至少设置一项正值限制，可选按 LRU 策略淘汰的容量上限、存活时间（TTL）或两者同时启用。所有格式共用缓存配额并自动清理。
- [x] 按摘要分别管理各个 OCI 对象。超过容量上限的对象直接流式传输，不写入缓存。计算空间用量时考虑并发写入和未完成的写入，并处理大小未知的响应。
- [x] 防止并发请求产生重复的缓存条目。对象写入完成后才可供读取。
- [x] 同一对象未命中缓存时，允许并发请求复用一次成功的下载，最多等待 30 秒。
- [x] 区分不可变文件与标签、元数据。检查可变数据是否仍然有效，遵守 HTTP 缓存限制。返回缓存内容前验证访问权限，隔离权限不同的条目。

### 命令行、TLS 与安装

- [x] 提供 `retriever` 及其符号链接 `retr`，支持配置检查、生成示例、输出版本和就绪检查。
- [x] 实现 `retr doctor`，在不泄露敏感信息的前提下检查配置、DNS、上游和仓库连通性以及 TLS。
- [x] 支持通过 ACME 自动申请和续订证书（电子邮件地址可选）、从文件加载证书与私钥，或在外部 TLS 代理后使用 HTTP。重启后保留 ACME 状态。
- [x] 使用本地 Pebble ACME 服务器测试证书签发、重启后加载缓存的证书和续订。
- [x] 替换被 RustSec 标记为无人维护的依赖。检查 SSH 和缓存的时长格式。在 0.1.0 上申请证书，使用同一证书和账户密钥重启到 0.1.1，完成续订并确认再次重启后使用新证书。
- [ ] 使用真实域名和 Let’s Encrypt 测试环境验证公网 DNS 和 443 端口。
- [x] 构建 Linux amd64 和 arm64 版本。在 systemd 和 OpenRC 环境中支持通过一条 `install.sh` 命令完成安装或更新，并验证 SHA-256。
- [x] 构建并运行两种架构的独立可执行文件和 OCI 镜像。在实际运行 systemd 和 OpenRC 的系统上，使用本地托管的发布文件测试安装。
- [x] 仓库所有者发布的 0.1.1 版已通过 [GitHub Actions 的 amd64 和 arm64 构建](https://github.com/nikoano/retriever/actions/runs/51591290952)。发布步骤已跳过。
- [x] 已验证通过 [GitHub Actions](https://github.com/nikoano/retriever/actions/runs/51692457684) 发布的 0.3.0 版本。[发布文件](https://github.com/nikoano/retriever/releases/tag/v0.3.0)的五项 SHA-256 校验和均一致。两个二进制文件、安装脚本和 `SHA256SUMS` 均通过了[使用 GitHub OIDC 的 Cosign 签名验证](SECURITY.zh-CN.md#验证发布版本)。验证时，[GHCR](https://github.com/nikoano/retriever/pkgs/container/retriever) 中的 `0.3.0` 和 `latest` 标签指向同一个已签名的镜像摘要。
- [x] 支持通过命令行使用 `start`、`stop`、`restart`、`status`、`logs`、`enable` 和 `disable` 管理服务。支持默认实例和通过 `--instance` 指定的命名实例。
- [x] 支持通过 `install.sh uninstall` 卸载，以及通过 `retr uninstall` 离线卸载。默认保留配置和密钥，只有指定 `--purge` 才会删除 Retriever 的数据。

### 文档与发布

- [x] 在 CI 中检查标签与 Cargo.toml 版本是否一致。运行 rustfmt、Clippy、ShellCheck 和安装脚本测试。每周对照 RustSec 数据库检查漏洞并检查依赖项的许可证。
- [x] 使用 Cosign 为两个可执行文件、安装脚本、SHA256SUMS 和多架构 OCI 索引签名。提供[签名验证](SECURITY.zh-CN.md#验证发布版本)和[本地检查](CONTRIBUTING.zh-CN.md#本地检查)说明。
- [x] 提供英语、俄语和简体中文 README，并添加语言切换链接。
- [x] 在 README 中加入[由 21 张狗狗照片组成的 GIF](assets/retriever.gif)，列出[作者、来源和许可证](assets/credits.zh-CN.md)。
- [x] 在 README 开头介绍 Retriever 的两种用途。说明镜像和软件包默认以流式方式传输，不写入磁盘，关闭缓存后下载时必须能连接到源站。
- [x] 提供 Docker、Compose、Podman、Kubernetes 以及直接安装在主机上的示例。说明客户端配置、身份验证限制和故障处理方式。
- [x] 在限制 CPU 和内存的情况下，测量大文件传输时的负载、内存和磁盘用量。
- [ ] 将本地测量结果与资源有限的真实 VPS 上的结果进行比较。

### 本地验证

- 0.3.0 版的 37 组 YAML 和环境变量配置通过了 sh、Bash 和 Compose 检查。`promtool` 3.17.0 验证了实际 SSH 和 UDP 流量产生的指标。UDP 测试使用运行在回环接口上的 sing-box 1.14.11 作为外部 SOCKS5 代理。测试还包括[完整的负载测试](docs/zh-CN/load-test.md#030-版本实测)和空闲一分钟后再次并发打开 32 条通道。

- 0.1.4 版从环境变量读取密钥并通过 SSH 传输数据，工作目录中没有密钥文件。OpenSSH 测试覆盖了 `serverHostKey`、`knownHostsContent` 和用户的默认文件。反向配对时，OpenSSH 客户端也能正常连接。全部 35 个示例通过了 YAML、sh、Bash 和 Compose 检查。

- 仓库包含[负载生成器](tests/load.zh-CN.md)、[配置检查脚本](tests/config_examples.py)和[元数据处理的内存测试](docs/zh-CN/load-test.md#重写元数据时的内存占用)。0.1.3 版测试了活跃隧道的关闭、HTTP 长连接的关闭，以及监听器停止接受新连接后 SSH 通道能否完成传输。

- [0.1.1 和 0.1.2 的负载对比](docs/zh-CN/load-test.md)涵盖短连接、SSH 传输、缓存命中时的读取和缓存已满时的淘汰。

- 在 0.1.0 版中，启用 ThinLTO 并剥离符号后，Linux amd64 musl 可执行文件从 15.75 MiB 缩小到 12.74 MiB。在同一台主机上，全新构建耗时从 55.5 秒增加到 58.2 秒。通过本地 HTTP CONNECT 和 SSH 进行了三轮测试，每轮发出 6,400 个短请求，吞吐量中位数从每秒 3,311 个请求提升到 3,525 个。
- 使用临时 Cosign 密钥为测试发布文件和本地仓库中的镜像索引签名。原始文件和两个镜像标签均通过了验证，修改后的可执行文件未通过验证。
- 在限制为 1 个 CPU 核心和 256 MiB 内存的隔离容器中，HTTP CONNECT 和 SSH 先传输了 1 GiB，随后在 5 分钟内又传输了 36.5 GiB，未出现错误。16 个客户端通过 SSH 完成了 26,624 次传输，每次 1 MiB。另有 4 个客户端共从已预热的缓存读取了 200 次同一个 53.6 MiB 的 Quay 镜像层。所有传输均通过 SHA-256 校验。RSS 峰值为 13.1 MiB，缓存保持在 56,210,816 字节。SSH 客户端和服务端运行在同一进程中，另一个进程生成负载。测试走回环接口，不计外部网络延迟。

- 在 Linux amd64 上，glibc 和 musl 版本均通过了全部 70 项检查，包括 [Pebble 测试](docs/zh-CN/configuration.md)。在 arm64 musl 上，43 个单元测试在 QEMU 中运行，另有 27 个集成测试在宿主机上通过 QEMU 启动 ARM 可执行文件。两种架构的镜像均通过了 `--version` 和 `check` 检查。
- 在内存为 448 MiB 的虚拟机中测试了安装脚本。Ubuntu 22.04、Debian 12 和 Rocky Linux 9 使用 systemd，Alpine 3.22 和 3.24 使用 OpenRC。测试涵盖双实例、服务管理、更新和卸载。Debian 和 Alpine 还通过了启动失败后的回滚测试。发布文件由本地 HTTPS 服务器提供。
- 使用 containerd 2.4.2，通过启用身份验证的本地 HTTPS 镜像服务，从四个镜像仓库下载了清单、配置和镜像层。
- 在隔离的 K3s v1.33.6+k3s1 集群中，Argo CD 3.1.7 部署了两个 Podinfo 6.7.1 实例。Retriever 使用 Basic Auth，通过 HTTPS 和 OCI 提供 Chart。两个应用都达到了 `Synced` 和 `Healthy` 状态，Pod 均已就绪（1/1），且 `/healthz` 均有响应。容器镜像已提前导入虚拟机。详见 [Argo CD 配置说明](docs/zh-CN/sources.md#argo-cd)。
- 在同一进程中通过 HTTP CONNECT 和 SSH 发出 48,000 个短请求时，使用已发布的 russh 0.67.1 测得 RSS 峰值为 44.9 MiB。在相同条件下，应用[通道清理修复](https://github.com/Eugeny/russh/pull/887)后峰值降至 9.7 MiB。4 条 SSH 连接为 16 个并发客户端提供服务。Cargo.lock 锁定了提交 `f176bac2`。
- 在 tmpfs 仅有 1 MiB 可写空间、缓存配额为 64 MiB 的情况下，客户端收到了 53.6 MiB 的 Quay 镜像层，校验和正确。未留下不完整的文件。下一个较小的镜像层成功写入缓存。
- 在本地运行两个 Retriever 进程，打开 10 条通道，每条连接的目标为 2 条通道，连接上限为 4，`idleTimeout: 2s`。SSH 连接数从 0 增至 4，一秒后再次出现突发负载时仍为 4，空闲 4 秒后降至 0。
- 在一次 Linux amd64 musl 测试中，本地 SSH 客户端和服务端用 5.7 秒传输了一个 56,210,578 字节的 Quay 镜像层。命中缓存时耗时 0.11 秒。两次 SHA-256 校验和一致。12 个并发缓存读取请求使客户端 RSS 达到约 12 MiB。缓存为空时同时发出 8 个请求，其中 1 个从源站读取，7 个从缓存读取，8 次校验和均一致。该测试只涉及一个镜像层，未覆盖大型索引，无法据此确定最低内存要求。

## 其他传输方式的测试

- [x] [基于 TLS 的 VLESS](docs/zh-CN/vless.md) 支持 TCP。Retriever 作为客户端和服务端都已与 Xray-core 和 sing-box 完成互操作测试。
- [x] 0.7.0 的 [VLESS、Vision 和 REALITY](docs/zh-CN/vless.md)。已与 Xray-core 和 sing-box 完成双向互操作测试。先前对独立库 `xray-rs` 的评估结果保留在测试历史中。
- [x] [FRP](docs/zh-CN/frp.md)。分别测试了 NFrp、rfrp 与官方 frp 0.72.1 的双向互操作性。协议 v1 和 v2 均通过了 TCP 和双向 TLS 测试。在独立的 FRP v2 隧道后部署 Retriever 镜像服务也能正常工作。

## 0.3.0 已实现的功能

- [x] [动态 SSH 连接池](docs/zh-CN/ssh.md#根据负载选择连接)在选择连接时会考虑 RTT、通道建立耗时、排队时间、传输速率、流量和断线频率。
- [x] [测试连接池参数](docs/zh-CN/ssh.md#测试连接池参数)对首次请求延迟、重复突发负载和内存用量的影响。保留了 0–16 条连接的范围，每条连接的目标为 8 条通道，空闲超时为 5 分钟。
- [x] [SOCKS5 UDP ASSOCIATE](docs/zh-CN/udp.md) 需显式启用，提供来源验证、空闲超时和地址数量限制。直连和外部 SOCKS5 上游支持 UDP，SSH 和 HTTP CONNECT 仅支持 TCP。
- [x] [Prometheus](docs/zh-CN/metrics.md) 使用独立端口。验证了与镜像服务的隔离、TLS 和 Basic Auth，并用 `promtool` 检查了指标输出格式。
- [x] [同一主机上的多个用户名](docs/zh-CN/sources.md#同一主机上的多个用户名)。已测试 curl、pip、npm、Helm、Maven、Gradle 和 Docker。对于每台主机只保存一个用户名的客户端，使用显式路径和用户名 `reader`。

## 等待兼容的依赖版本

- [ ] 等到 russh 发布包含[通道清理修复](https://github.com/Eugeny/russh/pull/887)的版本后，将锁定的 Git 提交替换为正式版本。重新进行回归测试，比较持续负载下的内存用量。
- [ ] 等 GPUI Kit、GPUI 和字体库不再依赖 `paste` 与 `ttf-parser` 后，升级到兼容版本。检查桌面版三种语言的文字渲染效果。
- [ ] 等 `ksni` 和 GPUI 的 Linux 依赖迁移到 `zbus` 6 或更高版本后，确认桌面版依赖树中不再包含 `zbus_names`、`zvariant` 和 `zvariant_derive`。重新测试 Linux 系统托盘和界面无障碍功能。全部依赖支持 6.9.0 或更高版本后，移除 `vendor/zbus` 补丁并更新 D-Bus 测试依赖。

## 监控与客户端

- [x] 0.14.0 — [Hub 和 Agent](docs/zh-CN/management.md)。多个实例通过 HTTPS 使用独立令牌上报统计信息。通过同一个 Telegram 机器人和网页面板可查看各 Agent 的状态。设置 `wakeSsh: false` 时，上报不会唤醒 SSH 连接池。
- [x] 0.15.0 — [通过 Hub 的 Telegram 机器人远程管理](docs/zh-CN/management.md)。每个 Agent 在客户端上设置角色，默认只读。更高权限允许执行诊断、重新连接 SSH、启停入口及试用本地配置，并支持确认和自动回滚。
- [x] 0.16.0 — [`mixed` 入口](docs/zh-CN/configuration.md)在同一端口支持 SOCKS5 和 HTTP（含 CONNECT）。两种协议共用 `via` 和 `auth`，仅 SOCKS5 支持 UDP。
- [x] 0.16.1–0.16.2 — [Windows 桌面客户端](desktop/README.zh-CN.md)的 MSI 向导支持安装、升级、修复和卸载。便携版 EXE 可免安装运行并管理独立的 Windows 服务。修复了窗口最小化及从系统托盘恢复时的问题。
- [x] 0.17.0 — 通过链接和二维码[传输连接](desktop/README.zh-CN.md)，支持导入 VLESS 和 SOCKS5、HTTPS 订阅、[Telegram 二维码](docs/zh-CN/telegram.md)及 [iPhone 和 iPad 的 SmartDNS 描述文件](docs/zh-CN/smart-dns.md)。[Hub 文档](docs/zh-CN/management.md)介绍了令牌撤销方式和一次性邀请方案。
- [x] 0.17.1 — [Telegram 内联按钮](docs/zh-CN/telegram.md)，在原消息中导航并按字面值接收输入。
- [x] 0.18.0 — [共享 TUN 核心](docs/zh-CN/tun.md)，支持连接 Linux 上已有的 TUN。支持 TCP、UDP、IPv4、IPv6、DoH、域名和子网路由及环路防护。
- [x] 0.19.0 — [Linux 和 Windows 桌面 VPN](desktop/README.zh-CN.md)，支持断网保护、隧道 DNS 和网络恢复。已在 Linux 验证断开和重启。仍需在 Windows 实机上验证。
- [x] 0.20.0 — Linux 和 Windows 支持[分流](desktop/README.zh-CN.md)。可以按应用、域名、IP 和子网指定哪些流量走 VPN 或直连。默认仍为全局 VPN。
- [x] 0.20.1 — 保护 Wi-Fi 切换时的配置，为 Linux 新存储使用独立密钥，修复 VPN 路由恢复、镜像、管理、配置检查和 D-Bus。
- [x] 0.21.0 — [Retriever Android](android/README.zh-CN.md) 支持 VPN、分流和本地代理。可通过链接、二维码或 YAML 从 Desktop 转移上游。
- [x] 0.22.0 — [Retriever Desktop](desktop/README.zh-CN.md#macos-上的-vpn). 新增包含 VPN 系统扩展的 macOS 构建，支持通过一个远程上游建立全隧道。安装需要 Developer ID 签名和 macOS 授权。普通 DMG 不含 VPN。
- [x] 0.23.0 — 新增 [iOS 和 iPadOS 客户端](ios/README.zh-CN.md)，支持 VPN、导入、钥匙串和监控。
- [x] 0.24.0 — 为使用 RKN/TSPU 白名单的网络实现 [`httpsRelay`](docs/zh-CN/configuration.md#httpsrelay)。在本地验证了 OpenSSH 反向转发、HTTP(S)、SOCKS5 TCP、VLESS TLS 及断线恢复。
- [x] 0.25.0 — 两个 Retriever 实例通过 [TURN](docs/zh-CN/configuration.md#turnrelay) 和 QUIC 传输 UDP。
- [x] 0.26.0 — 通过 [turnRelay](docs/zh-CN/configuration.md#turnrelay) 支持 TCP 和 SOCKS5 UDP ASSOCIATE。
- [x] 0.27.0 — 通过可信 HTTPS 服务获取[临时 TURN 凭据](docs/zh-CN/configuration.md#turnrelay)。
- [x] 0.28.0 — 便携配置、VPN 和移动客户端支持 [TURN](docs/zh-CN/configuration.md#turnrelay)。
- [x] 0.29.0 — [凭据服务](docs/zh-CN/configuration.md#turnrelaycredentials) 支持 Telemost 邀请链接，新增本地 WebRTC 实验。
- [x] 0.29.1 — 修复网络变化和流取消时的 [TURN](docs/zh-CN/configuration.md#turnrelay) 恢复行为。
- [x] 0.29.2 — 区分 TURN 临时凭据到期与 SSH 意外断开。
- [x] 0.30.0 — [会议配置](docs/zh-CN/configuration.md#turnrelaymeetinglink)不再使用外部凭据服务。发布的应用不支持直连 VK 和 Telemost。
- [x] 0.31.0 — [嵌入式会议会话](docs/zh-CN/configuration.md#turnrelaymeetinglink)的有效期和撤销。
- [x] 0.32.0 — VPN 固定[会议会话](docs/zh-CN/configuration.md#turnrelaymeetinglink)的端点，手动导入邀请。
- [x] 0.33.0 — 会议配置诊断和[两个 WebRTC 通道的本地测试](docs/zh-CN/load-test.md#webrtc)。

### 发布前检查

- [ ] Android — 在真机上测试后台运行、始终连接 VPN、相机扫码和 Wi-Fi 与移动网络切换。发布前使用所有者的密钥签署 APK。
- [ ] 在 Mac 上验证签名、公证、首次授权、TCP、UDP、DNS、睡眠、网络切换、停止及扩展更新。
- [ ] 为 iOS 和 iPadOS 构建签名，并在真机上验证两个目标的权限、钥匙串共享、连接及网络切换。由所有者负责发布。
- [ ] 在使用白名单的真实网络中检查自有 HTTPS 中继的可达性、数据传输和网络切换后的恢复。结果取决于运营商。

## 移动端和桌面端

- [x] 在 0.10.0 中提供基于 Rust 和 GPUI Kit 的 Windows、Linux 和 macOS 版 [Retriever Desktop](desktop/README.zh-CN.md)。
- [x] [桌面端](desktop/Cargo.toml)已采用 `tree-sitter-yaml`。在 Linux 上验证了编辑和三种语言，完成 Windows 交叉构建和 macOS Rust 检查。依赖树中已无 `bincode`。
- [ ] 在 Windows 和 macOS 实机上验证安装、更新、回滚、托盘、登录自启、系统代理和 DNS。检查 LocalService 权限及用户登录前的服务启动。
- [x] 评估了 Telegram Desktop 的 [Telemt WEB](https://github.com/telemt/telemt/blob/3.5.17/docs/WEB/WEB_PROXY.en.md) 模式。建议使用独立进程。

Telemt 3.5.17 WEB 在外部 TLS 终结器后通过 HTTPS 或 WSS 承载 MTProxy 流量。该协议独立于机器人 API。[软件包](https://github.com/telemt/telemt/blob/3.5.17/Cargo.toml)未提供可用的库。[WEB 模块](https://github.com/telemt/telemt/blob/3.5.17/src/web/mod.rs)依赖自身的会话、配额和管理机制。Retriever 的[站点处理器](src/proxy/site.rs)处理 GET 和 HEAD。WEB 还需要请求代理和 WebSocket Upgrade。建议为 Telemt 单独设置入口，使用外部 TLS 并通过本地 Retriever SOCKS5 出站。分发 Telemt 需遵守 [TELEMT LICENSE 3.3](https://github.com/telemt/telemt/blob/3.5.17/LICENSE)，包括保留声明和说明修改。Retriever 未包含 Telemt 代码。

## 镜像服务的多用户访问控制

- [ ] 为每位用户分配独立的用户名和密码。保留通过[显式路径](docs/zh-CN/sources.md)选择软件源的方式。
- [ ] 支持单独停用某个账户，无需更改其他用户的密码。命中缓存时也要检查访问权限是否已撤销。
- [ ] 分别显示每位用户的流量。
- [ ] 为每位用户设置限速和每月流量配额。合并计算并发下载的带宽和流量。
- [ ] 仅允许明确列出的可信服务器固定 IP 地址免密读取。其他地址仍需验证密码。在 [Docker Engine](docs/zh-CN/containers.md) 中验证通过 `registry-mirrors` 透明拉取镜像，无需更改镜像名称。
