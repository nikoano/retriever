# 通过 SOCKS5 转发 UDP

[English](../en/udp.md) · [Русский](../udp.md) · [简体中文](udp.md)

如果应用支持 [SOCKS5 UDP ASSOCIATE](https://www.rfc-editor.org/rfc/rfc1928.html#section-7)，可在 `socks` 监听端口上启用 UDP。默认只允许 TCP 连接。此设置不影响镜像服务、HTTP 代理或 TCP 隧道。

在 [TUN 模式](tun.md)下，普通 UDP 流量（包括 QUIC）只能使用所选出口链中的第一个出口。如果该出口不支持 UDP，Retriever 会丢弃数据报。启用分流时，允许直连的流量会绕过出口链。

```yaml
socks:
  listen: 127.0.0.1:1080
  udp: true
upstreams:
  - type: direct
```

等效的环境变量为 `RETR_SOCKS__UDP=true`，命令行选项为 `--set socks.udp=true`。显式配置 `direct` 后，客户端就能向 Retriever 所在主机可达的地址发送数据报，其中也包括本机服务的地址。SOCKS5 监听非回环地址时，请设置用户名和密码。在隔离的可信网络中，可在 `socks` 入口显式设置 `auth: {enabled: false}` 以允许匿名访问。请通过网络规则限制访问范围。SOCKS5 本身不会加密密码或 UDP 流量。

## 选择出口

- `direct` 由 Retriever 所在主机发送 UDP 数据报。在 `dns.mode: auto` 和 `system` 模式下使用系统 DNS 解析域名，`doh` 模式下使用 DNS over HTTPS。
- `socks5` 在 `auto` 模式下将目标域名交给外部代理解析。在 `system` 和 `doh` 模式下，Retriever 先根据 [DNS 设置](configuration.md#dns)解析域名，再将 IP 发送给代理。外部代理必须支持 UDP ASSOCIATE。如果配置了凭据，代理必须使用用户名和密码认证。代理返回的 UDP 中继地址必须与代理 TCP 连接的对端 IP 相同。Retriever 也接受全零地址或配置中指定的代理主机名。
- Retriever 会跳过 `ssh`、`http`、`https`、`vless` 和使用 [`httpsRelay`](configuration.md#httpsrelay) 的 `socks5`。启用 UDP 的路由必须包含 `direct` 或未设置 `httpsRelay` 的 `socks5` 出口。

由 Retriever 解析域名时，每个 UDP 关联最多可同时解析 4 个域名。解析和发送数据报的总超时时间为 5 秒。达到上限后，新的以域名寻址的数据报会被丢弃。以 IP 地址寻址的数据报和收到的响应仍会正常处理。单个目标不可达时，关联会保持打开。

在 SOCKS5 和 `mixed` 入口建立 UDP 关联时，Retriever 按配置顺序尝试兼容的出口，选用第一个连接成功的出口。只有在路由中显式配置 `type: direct` 才会直连。与上游代理的控制连接断开后，客户端需要重新建立关联。

如果与 SOCKS5 代理本身建立 TCP 连接失败，且列表中后面还有支持 UDP 的出口，Retriever 会在接下来的 5 秒内跳过该代理。普通 TCP 连接和 UDP ASSOCIATE 控制连接共用这段退避时间。即使在退避期间，Retriever 也会尝试最后一个兼容的出口。

## turnRelay

要通过 [TURN](configuration.md#turnrelay) 访问 SOCKS5，请在客户端的 `socks5` 或 `mixed` 入口上启用 `udp: true`，并在 `type: socks5` 出口添加 `turnRelay`。在 VPS 的 `turnServer` 入口上设置 `protocol: socks5`，并将 `target` 设为支持 UDP ASSOCIATE 的 SOCKS5 代理的 IP 和端口，例如 `127.0.0.1:1080`。

- 接收端同时支持 TCP 和 UDP。客户端为每个 UDP 关联建立一条到接收端的独立 QUIC 连接。接收端向代理建立 TCP 控制连接，并根据 `target` 核对 UDP 中继地址。
- 如果为 SOCKS5 出口配置了用户名和密码，接收端可以看到这些凭据。请使用可信的 VPS。`turnRelay.auth` 中的凭据单独用于 TURN 服务器认证。
- `protocol: tcp` 支持到 SOCKS5 的 TCP 连接，但不支持 UDP ASSOCIATE。要向单个固定服务转发数据报，请配对使用 `turnUdp` 和设置了 `protocol: udp` 的 `turnServer`。

## 端口与限制

客户端通过 TCP 完成常规 SOCKS5 认证，然后发送 UDP ASSOCIATE 请求，其中包含客户端 UDP 套接字的 IP 地址和端口。如果客户端尚不知道这两个值，可以填零。Retriever 会核对数据报的源 IP 是否与 TCP 客户端的 IP 一致。若请求中的端口为零，Retriever 会将该 IP 发来的首个有效数据报的源端口绑定到此关联。更换端口需要重新建立关联。

Retriever 返回本地接口地址和为该关联动态分配的 UDP 端口。客户端必须能直接访问 TCP 控制端口和这个 UDP 端口。在 Docker 或 Kubernetes 中，仅发布 TCP 1080 或 UDP 1080 端口都不够。本地客户端可以和 Retriever 共用一个能直接访问所分配端口的网络。Retriever 不会为 NAT 转换中继地址或端口。

- 目标地址可以是 IPv4 地址、IPv6 地址或域名。如果 `FRAG` 非零、报头格式错误，或数据报连同 SOCKS5 报头在内超过 65,507 字节，Retriever 会丢弃该数据报。
- 每个进程最多支持 128 个关联。每个关联最多记录最近使用的 128 个目标。直连时，Retriever 只接受来自所请求的 IP 和端口的响应，且响应必须在最近一次向该目标发送数据后的 120 秒内到达。通过外部 SOCKS5 代理转发时，只接受来自所选中继的响应。在 `auto` 模式下，如果代理收到的是域名，则响应可以使用解析出的 IP 代替该域名，端口必须一致。
- 任一端的 TCP 控制连接断开、Retriever 停止运行或连续 5 分钟没有成功传输数据时，关联会关闭。

## 外部 SOCKS5 代理测试

在仅有回环接口的隔离网络中，Retriever 0.3.0 通过单独运行、启用了密码认证的 sing-box 1.14.11 SOCKS5 服务端转发了 10 个数据报，每个 256 字节。所有响应的内容均符合预期。Prometheus 指标显示，两个方向各传输了 2,560 字节的有效载荷，控制连接关闭后活动关联数降为零。本次测试未覆盖 NAT 场景。
