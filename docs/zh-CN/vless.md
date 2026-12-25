# VLESS + REALITY + Vision

[English](../en/vless.md) · [Русский](../vless.md) · [简体中文](vless.md)

已验证 Retriever 0.3.0 可以通过单独运行的 Xray-core 或 sing-box 提供的 SOCKS5 端口转发流量。Retriever 的二进制文件中没有内置 VLESS 实现。候选 Rust 实现作为客户端和服务端时均未通过互操作性测试。

如果同一主机上的客户端已提供 SOCKS5 服务，只需在 `upstreams` 中填入它的地址。以下示例使用本机的 1081 端口。

```yaml
socks:
  listen: 127.0.0.1:1080
upstreams:
  - type: socks5
    address: 127.0.0.1:1081
```

示例只配置了一个出口，以免外部客户端不可用时回退到直连。在容器中，`127.0.0.1` 指向容器自身的网络命名空间。

## 互操作性测试

测试在 Linux amd64 上进行，覆盖 [Xray-core 26.12.22](https://github.com/XTLS/Xray-core/releases/tag/v26.12.22)、[sing-box 1.14.11](https://github.com/SagerNet/sing-box/releases/tag/v1.14.11) 和 [xray-rs 3.5.1](https://crates.io/crates/xray-rs/3.5.1)。表格每行对应一个客户端，每列对应一个服务端。

| 客户端 | Xray-core | sing-box | xray-rs |
|---|---|---|---|
| Xray-core | 通过 | 通过 | 失败 |
| sing-box | 通过 | 通过 | 失败 |
| xray-rs | 失败 | 失败 | 失败 |

每组测试都在仅有回环接口的隔离网络中运行。测试使用临时密钥和证书，为 REALITY 提供本地 TLS 服务，并由另一个 HTTPS 服务端返回 256 KiB 的随机数据。测试客户端验证 HTTPS 证书，并逐字节比对完整响应。按照 [Freedom 文档](https://xtls.github.io/en/config/outbounds/freedom.html)，测试中的 Xray-core 出口仅放行所需的本地目标 IP 地址和 TCP 端口。

第一轮请求直接发往各客户端的 SOCKS5 端口。第二轮在该端口前接入 Retriever，重复相同的测试。四组对照组合在两轮中均完成了全部数据传输。xray-rs 客户端连接两种参考服务端时都未通过 REALITY 认证。反向测试中，xray-rs 服务端在 TLS 握手阶段记录了 `BadCertificate`。xray-rs 客户端与自身服务端配对也未能完成传输。现有结果尚不足以确定协议不兼容的具体原因。

在 Linux 上用 Rust 1.100.1 直接构建已发布的 xray-rs 3.5.1 软件包时，编译失败。仅在测试副本中为 `socket2 0.5` 启用了 `all` 特性，并删除了 `proxy/dokodemo/fakeudp_linux.rs` 中未使用的 `Error` 导入。协议逻辑保持原样。Retriever 的发行包不包含该库和这些测试程序。

另一个候选项目 [xray-rust 0.12.0](https://github.com/aimalygin/xray-rust/blob/057316cabe73f88483428a9c1d85f7f870ffc2f0/README.md) 声明支持出站连接，并明确将 Xray 服务端协议排除在项目范围之外。本次只核对了该库文档中列出的功能和接口，未进行网络测试。
