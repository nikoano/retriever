# VLESS、Vision 和 REALITY

[English](../en/vless.md) · [Русский](../vless.md) · [简体中文](vless.md)

Retriever 的客户端和服务端均支持通过 TLS 或 REALITY 传输 VLESS 0，两种方式都可选用 Vision。Rust 二进制文件中集成了用于 Vision 和服务端 REALITY 认证的 [beam-core](https://github.com/DemirSe/beam/tree/8a2edf8e4f78e95898f124825fb8ff6810e5e810/crates/beam-core)，TLS 使用 rustls 和 AWS-LC。 [beam-sys 本地补丁](../../vendor/beam-sys/PATCH.md)添加了 macOS 支持。

## 选择模式

两端应选择表格中的同一行。示例中的服务端监听 TCP 443，客户端在本机 1080 端口为应用程序提供 SOCKS5 服务。如需在同一端口提供网站和 HTTP CONNECT，请参阅单独的 [HTTPS 代理](https.md)。

| 模式 | 服务端 | 客户端 |
|---|---|---|
| TLS | [YAML](../../examples/configs/vless-server.yaml) · [ENV](../../examples/configs/vless-server.env) | [YAML](../../examples/configs/vless-client.yaml) · [ENV](../../examples/configs/vless-client.env) |
| TLS + Vision | [YAML](../../examples/configs/vless-vision-server.yaml) · [ENV](../../examples/configs/vless-vision-server.env) | [YAML](../../examples/configs/vless-vision-client.yaml) · [ENV](../../examples/configs/vless-vision-client.env) |
| REALITY | [YAML](../../examples/configs/vless-reality-server.yaml) · [ENV](../../examples/configs/vless-reality-server.env) | [YAML](../../examples/configs/vless-reality-client.yaml) · [ENV](../../examples/configs/vless-reality-client.env) |
| REALITY + Vision | [YAML](../../examples/configs/vless-reality-vision-server.yaml) · [ENV](../../examples/configs/vless-reality-vision-server.env) | [YAML](../../examples/configs/vless-reality-vision-client.yaml) · [ENV](../../examples/configs/vless-reality-vision-client.env) |

1. 运行一次 `retr uuid`。该命令仅输出一个 UUIDv4。两端使用相同的 `VLESS_UUID`。请妥善保管 UUID。经过认证的客户端可以通过服务器建立 TCP 连接，包括访问服务器可达的内部资源。
2. 将 `UPSTREAM_ADDRESS` 设为 Retriever 服务端的地址和端口，例如 `proxy.example.org:443`。服务端通过 `vless` 配置监听端口，通过 `upstreams` 连接目标地址。客户端使用 `type: vless` 出口。
3. 使用 Vision 时，两端都要设置 `flow: xtls-rprx-vision`。其他情况下省略 `flow`。第三方程序应选择 TCP（raw）。若程序要求配置 VLESS 的 `encryption` 或 `decryption`，则设为 `none`。

支持域名、IPv4 和 IPv6 地址。每条 TCP 流使用独立连接。不支持 UDP 和多路复用。服务端可能会在收到目标的第一批数据后才发送 VLESS 响应。客户端发出请求后，即使认证失败，也不会通过其他出口重放已经建立的数据流。

从 0.8.0 起，如果与 VLESS 服务器建立 TCP 连接失败，且列表中还有下一个出口，Retriever 会在接下来的 5 秒内为新连接跳过该出口。TLS、认证或目标连接错误不会触发这段等待时间。[指标](metrics.md)和 Telegram 都会显示出口模式。

## TLS

示例中的 `VLESS_DOMAIN` 指向服务端，通过 ACME TLS-ALPN-01 自动签发证书。使用已有证书时，可设置 `vless.tls: {mode: manual, cert: /path/fullchain.pem, key: /path/key.pem}`。

如果 `address` 为 IP 地址而证书签发给域名，请在同一出口中将 `serverName` 设为该域名。`caFile` 指定的 PEM 文件会替换该出口的内置可信根证书列表。仍须验证证书名称。

## REALITY

REALITY 使用 TLS 1.3。服务端使用 `vless.reality` 替代 `vless.tls`。在客户端的 `type: vless` 出口中设置 `serverName` 和 `reality` 配置块。该模式不允许使用 `caFile`。请同步两端的时钟。服务端的时间验证窗口为 60 秒。

从 0.8.0 起，`retr reality-keypair` 可生成一对 X25519 密钥和一个短 ID，按 `NAME=value` 格式输出三行。两条生成命令均使用系统随机源，无需外部程序。

在 [Telegram](telegram.md) 的设置中选择“UUID 和密钥”。单独确认后，机器人会发送新的 UUID、密钥对和短 ID。草稿和运行中的服务保持不变。**这些敏感信息会保留在 Telegram 中。** 如需在本地生成，请使用 CLI。

- `REALITY_PRIVATE_KEY` 仅保存在服务端，`REALITY_PUBLIC_KEY` 用于客户端。每个密钥为 32 字节，采用无填充的 Base64URL 编码，共 43 个字符。
- 两端使用相同的 `REALITY_SHORT_ID`。命令生成 16 位十六进制数字。手动填写时，长度必须为 2 至 16 位的偶数。在 YAML 中请加引号，以保留前导零。
- 两端的 `REALITY_SERVER_NAME` 应填写相同的 DNS 名称。服务端的 `REALITY_TARGET` 是提供该域名服务的 HTTPS 服务器的地址和端口。**只能使用自有或已获授权的服务。** 地址不得指回 VLESS 的监听端口。服务端通过已配置的出口，将 SNI 匹配的普通 TLS 连接转发至这个固定地址。其他名称会被拒绝。管理员应对访问权限和该服务承担的负载负责。

端口相同时，`retr check` 会拒绝指向自身监听端口的 IP 地址。若监听回环地址或所有接口，也会拒绝 `localhost`。此检查不会发起 DNS 查询。运行时，Retriever 会检查本地解析得到的所有地址。若域名由远端出口解析，监听端会拒绝同一活动 TLS 请求再次返回。

每个监听端最多允许 64 条并发网站连接。从 0.8.0 起，转发连接在连续空闲 60 秒后关闭。任一方向传输数据都会重置计时器。

## 互操作性测试

[GitHub Actions](../../.github/workflows/build.yml) 在打包前会分别在 Linux amd64 和 arm64 上运行[互操作性测试](../../tests/load.zh-CN.md)。四种模式各测试五组连接，包括 Retriever 自身互连，以及分别与 [Xray-core 26.12.22](https://github.com/XTLS/Xray-core/releases/tag/v26.12.22) 和 [sing-box 1.14.11](https://github.com/SagerNet/sing-box/releases/tag/v1.14.11) 的双向互连。HTTPS 服务校验每个 256 KiB 的 POST 请求体。客户端验证目标证书，并逐字节比对响应。REALITY 测试还验证正常的 HTTPS 请求可以到达授权网站，使用其他 SNI 的请求则会被拒绝。

所有服务均使用回环接口。这些测试无法保证在特定网络中的可用性或在 DPI 环境下的表现。

0.3.0 版本的测试通过 SOCKS5 连接独立运行的客户端。当时 [xray-rs 3.5.1](https://crates.io/crates/xray-rs/3.5.1) 与 Xray-core 和 sing-box 的互操作测试未通过。当前实现不包含该库。
