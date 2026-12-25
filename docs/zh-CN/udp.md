# 通过 SOCKS5 转发 UDP

[English](../en/udp.md) · [Русский](../udp.md) · [简体中文](udp.md)

如果应用支持 [SOCKS5 UDP ASSOCIATE](https://www.rfc-editor.org/rfc/rfc1928.html#section-7)，可在 `socks` 监听端口上启用 UDP。默认只允许 TCP 连接。此设置不影响镜像服务、HTTP 代理或 TCP 隧道。

```yaml
socks:
  listen: 127.0.0.1:1080
  udp: true
upstreams:
  - type: direct
```

等效的环境变量为 `RETR_SOCKS__UDP=true`，命令行选项为 `--set socks.udp=true`。显式配置 `direct` 后，客户端就能向 Retriever 所在主机可达的地址发送数据报，其中也包括本机服务的地址。SOCKS5 监听非回环地址时必须设置用户名和密码。请将访问范围限定在可信网络内。SOCKS5 本身不会加密密码或 UDP 流量。

## 选择出口

- `direct` 由 Retriever 所在主机发送 UDP 数据报并在本机解析目标域名。每个 UDP 关联最多同时解析 4 个域名，每次解析的超时时间为 5 秒。达到上限后，新的以域名寻址的数据报会被丢弃。以 IP 地址寻址的数据报和收到的响应仍会正常处理。单个目标不可达时，关联会保持打开。
- `socks5` 将目标地址交给外部 SOCKS5 代理，由代理解析域名。外部代理必须支持 UDP ASSOCIATE。如果配置了凭据，代理必须使用用户名和密码认证。代理返回的 UDP 中继地址必须与代理 TCP 连接的对端 IP 相同。Retriever 也接受全零地址或配置中指定的代理主机名。
- Retriever 会跳过 `ssh`、`http` 和 `https`。启用 UDP 时，如果出口列表中没有 `direct` 或 `socks5`，配置校验会失败。

建立 UDP 关联时，Retriever 按配置顺序尝试兼容的出口，选用第一个连接成功的出口。只有显式配置 `type: direct` 才会直连。与上游代理的控制连接断开后，客户端需要重新建立关联。

## 端口与限制

客户端通过 TCP 完成常规 SOCKS5 认证，然后发送 UDP ASSOCIATE 请求，其中包含客户端 UDP 套接字的 IP 地址和端口。如果客户端尚不知道这两个值，可以填零。Retriever 会核对数据报的源 IP 是否与 TCP 客户端的 IP 一致。若请求中的端口为零，Retriever 会将该 IP 发来的首个有效数据报的源端口绑定到此关联。更换端口需要重新建立关联。

Retriever 返回本地接口地址和为该关联动态分配的 UDP 端口。客户端必须能直接访问 TCP 控制端口和这个 UDP 端口。在 Docker 或 Kubernetes 中，仅发布 TCP 1080 或 UDP 1080 端口都不够。本地客户端可以和 Retriever 共用一个能直接访问所分配端口的网络。Retriever 不会为 NAT 转换中继地址或端口。

- 目标地址可以是 IPv4 地址、IPv6 地址或域名。如果 `FRAG` 非零、报头格式错误，或数据报连同 SOCKS5 报头在内超过 65,507 字节，Retriever 会丢弃该数据报。
- 每个进程最多支持 128 个关联。每个关联最多记录最近使用的 128 个目标。直连时，Retriever 只接受来自所请求的 IP 和端口的响应，且响应必须在最近一次向该目标发送数据后的 120 秒内到达。通过外部 SOCKS5 代理转发时，只接受来自所选中继的响应。对于以域名寻址的请求，Retriever 信任外部代理的解析结果。响应可以用解析出的 IP 地址代替域名，端口必须一致。
- 任一端的 TCP 控制连接断开、Retriever 停止运行或连续 5 分钟没有成功传输数据时，关联会关闭。

## 外部 SOCKS5 代理测试

在仅有回环接口的隔离网络中，Retriever 0.3.0 通过单独运行、启用了密码认证的 sing-box 1.14.11 SOCKS5 服务端转发了 10 个数据报，每个 256 字节。所有响应的内容均符合预期。Prometheus 指标显示，两个方向各传输了 2,560 字节的有效载荷，控制连接关闭后活动关联数降为零。本次测试未覆盖 NAT 场景。
