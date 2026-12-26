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

- [x] 在 CI 中检查标签与 Cargo.toml 版本是否一致。运行 rustfmt、Clippy、ShellCheck 和安装脚本测试。每周执行 RustSec 和 Dependabot 检查。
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
