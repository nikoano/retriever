# TUN IP 隧道

[English](../en/tun.md) · [Русский](../tun.md) · [简体中文](tun.md)

要在 Linux 和 Windows 上自动设置接口、路由、DNS 和断网保护，请参阅 [Desktop VPN](../../desktop/README.zh-CN.md#linux-和-windows-上的-vpn)。下文说明独立的 CLI 命令。

[Android](../../android/README.zh-CN.md) 使用 `Vpn::prepare_mobile` 将 VpnService 数据包交给内核。此模式支持单个远程上游、应用和目标分流规则以及可选的 Hub 上报。切换网络时服务保留接口并重新建立连接。始终连接 VPN 及阻止 VPN 之外的连接由 Android 控制。

[macOS 系统扩展](../../desktop/README.zh-CN.md#macos-上的-vpn)使用 `Vpn::prepare_with_dns`。仅发往隧道 DNS 地址端口 53 的查询由 DoH 处理。发往其他地址的流量遵循普通 TCP 或 UDP 规则。该模式为全隧道，没有独立的断网保护。

[iOS 和 iPadOS](../../ios/README.zh-CN.md) 使用 `Vpn::prepare_mobile_with_dns`，与 macOS 共用 `NEPacketTunnelFlow` 适配器。扩展支持单个远程出口、两个隧道系统 DNS 地址以及可选的 Hub 上报。可移植配置不包含分流规则。

从 0.18.0 开始，Rust 核心可以接收系统平台传入的 IP 数据包。在 Linux 上，`retriever tun` 会连接到预先创建的 TUN 接口。只要操作系统将应用的流量路由到该接口，应用就可以直接使用 Retriever，无需配置代理。

**设备所有者需要自行配置路由、系统 DNS 和隧道断开时的流量阻断规则。** 此命令不会在 Desktop 中启用 VPN，也不会修改路由表。连接到接口后，Linux 内核可能会自动添加 IPv6 链路本地路由。停止 Retriever 后，系统设置保持不变。建议先在独立的网络命名空间中测试路由。

## 在 Linux 上运行

需要有权访问已创建且不带数据包信息（PI）头的 TUN 接口，MTU 为 1280–9000，还需知道客户端地址。连接设备时，底层库会关闭 TUN 分段卸载。对于本机客户端，通常只需指定一个前缀长度为 `/32` 的 IPv4 地址和一个前缀长度为 `/128` 的 IPv6 地址。请只允许来自可信网络的源地址。设备访问权限和 `--source` 过滤规则共同决定谁可以使用出口。本地代理密码不适用于 IP 数据包。

以下示例使用已允许 TCP 转发的[标准 OpenSSH 服务器](ssh.md)。请先设置 [ssh-openssh.yaml](../../examples/configs/ssh-openssh.yaml) 中的环境变量，再将接口名称和客户端地址替换为实际值。`check` 命令检查配置文件。`tun` 命令在启动时检查路由中使用的入口名称、MTU 和 TUN 参数。

```sh
retriever check -c examples/configs/ssh-openssh.yaml
retriever tun -c examples/configs/ssh-openssh.yaml --device retr0 --listener socks \
  --source 10.77.0.2/32 --source fd00:77::2/128
```

该命令从 YAML 或环境变量读取配置，并支持使用 `--set` 覆盖参数。对于所选的 SOCKS5、HTTP(S) 或 `mixed` 入口，隧道只使用其 `via` 出口链。此模式下不会启动本地服务器、SSH 反向隧道、机器人、Hub 或 Agent。发送 SIGTERM 或按 Ctrl+C 可停止隧道。设备断开时，命令会报错退出。

## 选择出口

未配置路由规则时，所有被接管的连接都使用 `--listener` 指定的路由。每条 `--route` 规则将域名后缀或 CIDR 网段映射到一个入口名称。以下示例使用[多出口配置](../../examples/configs/multi-mixed.yaml)，指定的域名和网段走直连，其余流量通过 SSH 转发。

```sh
retriever tun -c examples/configs/multi-mixed.yaml --device retr0 --listener mixed-relay \
  --source 10.77.0.2/32 --source fd00:77::2/128 \
  --route example.org=socks-local --route 192.0.2.0/24=socks-local \
  --exclude 198.51.100.0/24
```

1. Retriever 会丢弃源地址未经允许的数据包、IP 分片、组播流量以及目标地址位于 `--exclude` 所列网段内的数据包。要让某个网段绕过隧道，请在配置操作系统路由时排除该网段。
2. 如果地址来自隧道截获的 DNS 应答，则优先采用最具体的域名规则。每条规则均覆盖域名本身及其子域名。当同一个 IP 对应不同的出口链时，Retriever 会阻止新的连接，直到冲突的映射过期。已建立的 TCP 连接保留原路由。
3. 如果没有匹配的域名规则，则优先采用前缀最长的匹配网段。若仍无匹配，则使用 `--listener` 指定的路由。应用不经过 DNS 直接连接或使用自己的加密 DNS 时，也适用这些 IP 规则。

TCP 按顺序尝试各个出口，包括显式配置的备用 `direct` 出口。普通 UDP **只能使用第一个出口**，且该出口必须是 `direct` 或成功建立 UDP ASSOCIATE 关联的 SOCKS5 代理。例如，配置 `via: [ssh, direct]` 时，Retriever 会丢弃所有普通 UDP 数据报，包括 QUIC 流量。入口的 `udp` 设置仅适用于[普通 SOCKS5](udp.md)，不会改变 TUN 对数据包的处理方式。

使用 [`httpsRelay`](configuration.md#httpsrelay) 时，VPN 仅排除第一台服务器的 TCP 地址和端口。若该出口排在首位，普通 UDP 将被丢弃，即使出口为 SOCKS5。

使用 [turnRelay](configuration.md#turnrelay) 时，VPN 会固定第一跳的 IP。Linux 和 Windows 仅放行指定的 TURN UDP 或 TCP 端口。TLS 使用 TCP。VPS 接收端不加入例外。即使以 UDP 连接 TURN，SSH 出口也只传输 TCP。应用 UDP 和 QUIC 需要支持 UDP ASSOCIATE 的 SOCKS5 和配置了 `protocol: socks5` 的接收端。所选会议出口缺少适配器时，VPN 无法启动。

在具有授权适配器的应用中，核心会在设置 VPN 路由前获取会话端点。地址、协议或 TLS 验证名称变化时，需要重启 VPN。现有例外不会自动扩大。

## DNS 与路由环路防护

Retriever 单独处理 TCP 和 UDP 端口 53 上的 DNS 流量。查询的域名决定访问 DoH 服务器时使用的路由。如果没有匹配的域名规则，则使用 `--listener`。请将 [DNS 模式](configuration.md#dns)设为 `auto` 或 `doh`。`system` 模式与 TUN 不兼容。DoH 请求失败时，客户端会收到 SERVFAIL。Retriever 不会将请求转发给未加密的系统 DNS。

启用域名规则后，核心会沿 CNAME 链解析 A 和 AAAA 记录，将地址与路由关联。映射的有效期取链中最短的 TTL，最长为五分钟。内存中最多保存 8192 个地址。空间不足时，核心会拒绝新的应答。针对 HTTPS、SVCB、CNAME 和 DNAME 记录的查询会收到空应答，以防客户端利用地址提示或别名绕过所选路由。客户端使用自己的 DNS 或过期的缓存时，仍可能匹配 IP 规则。如果流量必须经过代理，将代理设为默认出口更安全。

**请在操作系统中将 Retriever 自身的出站流量排除在隧道接管范围之外**，包括 SSH 连接、代理服务器地址、DoH 和初始域名解析。否则可能出现路由环路，导致连接中断。核心还会丢弃发往自身端口和已知服务地址（包括 Hub）的数据包。服务器 IP 地址在启动时解析，地址变化后请重启隧道。由于 SOCKS5 中继端口是动态分配的，核心会排除发往中继 IP 的所有 UDP 流量。如果操作系统选择客户端地址作为直连的源地址，Retriever 将跳过 `direct` 及其后的所有出口。

## Desktop 分流

使用 [Desktop VPN](../../desktop/README.zh-CN.md#分流) 时，核心收到 TUN 传入的数据包后才决定通过 VPN 转发还是直连。应用和目标地址只要匹配任一列表即可。所选模式决定哪些流量可以直连。对于通过 VPN 的流量，核心随后根据域名和网段规则选择 `via` 出口链。Desktop 的列表不影响 `retriever tun` 命令。

核心提供 `Vpn::prepare_split`、`SplitRules` 和 `SplitPlatform` 来实现分流。系统平台负责识别套接字所属的进程，并为获准直连的流量创建不会被 TUN 再次接管的套接字。Linux 使用套接字标记和基于 UID 的路由规则，Windows 使用原网络接口和动态 WFP 筛选器。VPN 服务器不可达时，直连路径仍可能正常工作。如果 TUN 设备或 Retriever 进程消失，转发就会停止。

目标地址未匹配且无法确定所需的应用身份时，流量仍通过 VPN。由于其他进程可能复用本地端口，Retriever 会在收发直连 UDP 数据报时重新检查路由。共享同一 IP 的域名规则相互冲突时，新连接会被阻止。53 端口的 DNS 查询通过 DoH 解析。查询本身的路由取决于查询的域名和套接字所属的进程。该进程可能是系统解析器。如果应用使用自己的 DNS，核心可能无法获得域名映射。设置应用列表后，Desktop 将发往隧道系统 DNS 地址的查询视为来自未知应用，未匹配域名时通过 VPN。

## 集成

`retriever_core::tun::run` 接受解析后的配置、`Options`、实现 `AsyncRead` 和 `AsyncWrite` 的设备以及 `CancellationToken`。每次读写对应一个 IPv4 或 IPv6 数据包。核心通过 `ipstack` 处理 TCP 和 UDP，不支持 ICMP 和 IP 分片重组。最多可同时运行 512 个网络流处理任务。网络协议栈内部队列没有严格的内存上限。使用合成数据包的测试见 [tests/tun.rs](../../tests/tun.rs)。

每条入站 UDP 流最多排队 128 个数据报。总包数上限为 8 MiB 除以 MTU。队列满时丢弃新数据报。协议栈的总内存用量可能高于该入站队列预算。 IPv4 头校验失败的数据包在计入 UDP 队列前即被丢弃。
