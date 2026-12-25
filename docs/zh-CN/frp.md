# FRP 兼容性

[English](../en/frp.md) · [Русский](../frp.md) · [简体中文](frp.md)

两种 Rust 实现分别与官方 FRP 客户端、服务端配对，均成功转发了 TCP 流量。**rfrp** 为客户端和服务端都提供了库，但本次尝试的两种 SDK 组合都与 Retriever 存在依赖冲突。本次测试使用独立的可执行文件。Retriever 目前没有内置 FRP 传输方式，也没有 FRP 配置项。

## 测试范围

测试在 Linux amd64 的独立网络命名空间中进行，其中只有回环接口。所有下载的发行版压缩包都经过校验，SHA-256 摘要与 GitHub Releases 上公布的值一致。

- [官方 frp 0.72.1](https://github.com/fatedier/frp/releases/tag/v0.72.1) 提供用 Go 编写的 `frpc` 和 `frps`。
- [Rust-Frp (NFrp) 0.7.11](https://github.com/Nu0vo1212/Rust-Frp/releases/tag/v0.7.11) 的可执行文件也叫 `frpc` 和 `frps`。`-v` 选项输出 `0.71.0`，这里的项目版本取自发布标签。
- [rfrp 0.3.1](https://github.com/HuChengSheng/rfrp/releases/tag/v0.3.1) 的 `rfrpc` 和 `rfrps` 均以 `--mode frp` 启动。项目[声明兼容 frp 0.72.0](https://github.com/HuChengSheng/rfrp/blob/v0.3.1/docs/frp.md)。本次测试使用 Go frp 0.72.1。

| 客户端 | 服务端 | FRP v1 | FRP v2 |
|---|---|---|---|
| NFrp 0.7.11 | Go frps 0.72.1 | 通过 | 通过 |
| Go frpc 0.72.1 | NFrp 0.7.11 | 通过 | 通过 |
| rfrpc 0.3.1 | Go frps 0.72.1 | 通过 | 通过 |
| Go frpc 0.72.1 | rfrps 0.3.1 | 通过 | 通过 |

在这 8 种组合中，客户端每次都在服务端注册一个 TCP 端口。测试程序通过该端口建立 4 条并发连接，每条连接向客户端一侧的本地服务发送 1 MiB 随机数据。所有连接收到的回显数据的 SHA-256 摘要均与原始数据一致。

### 配置与拒绝连接测试

- 所有测试均启用 TCP 多路复用，使用随机令牌和双向 TLS 认证。临时证书颁发机构（CA）分别为客户端和服务端签发证书。服务端仅允许映射分配给测试的端口。
- 客户端验证证书颁发机构和服务端名称 `server.test`。Go frp 的设置见 [TLS 指南](https://gofrp.org/en/docs/features/common/network/network-tls/)。测试在 NFrp 客户端显式设置了 `tls_enable = true`、`verifyServerCert = true`、`tls_server_name` 和 `trustedCaFile`。[NFrp 的 TLS 实现](https://github.com/Nu0vo1212/Rust-Frp/blob/v0.7.11/common/src/frp/tls.rs#L473-L521)使用单独的开关控制证书验证。
- 每种组合还分别测试了 4 种错误配置。每次只改一项，依次更换客户端信任的 CA、修改预期的服务端名称、改用其他 CA 签发的客户端证书、替换令牌。32 次测试均未能建立端口转发，符合预期。
- Go 客户端退出时，`rfrps` 记录了 TLS 连接断开前未收到 `close_notify` 的警告。此时所有数据都已校验完毕。传输期间能否优雅关闭连接仍需单独测试。

## 通过 FRP 发布 Retriever 镜像服务

使用两组 FRP v2 客户端和服务端测试了 Retriever 0.3.0 的 HTTPS 镜像服务。第一组由 `rfrpc` 0.3.1 连接 Go `frps` 0.72.1，第二组由 Go `frpc` 0.72.1 连接 `rfrps` 0.3.1。Retriever、FRP 客户端和 FRP 服务端分别在独立进程中运行。FRP 客户端将 TCP 连接转发到镜像服务的本地监听端口。发起请求的测试客户端只连接 FRP 服务端上的映射端口。

两组测试的 FRP 隧道都使用令牌和双向 TLS 认证。此外，每个请求从测试客户端到 Retriever 全程使用 HTTPS。测试客户端使用独立的 CA 验证镜像服务的证书，并核对主机名 `mirror.test`。双方协商使用 TLS 1.3。两组测试结果一致。

| 通过映射端口发送 `GET /v2/` | 镜像服务响应 |
|---|---|
| 未提供凭据 | HTTP 401，要求进行 Basic 认证 |
| `reader` 使用错误密码 | HTTP 401，要求进行 Basic 认证 |
| `reader` 使用正确的镜像服务密码 | HTTP 200，响应体为 `{}` |

6 个响应都包含 `Docker-Distribution-Api-Version: registry/2.0` 和 `Cache-Control: private, no-store`。测试覆盖了 OCI API 入口和访问控制，未测试通过 FRP 下载镜像层。

如果 FRP 客户端和 Retriever 共用网络命名空间，建议将 `mirror.listen` 绑定到回环地址，例如 `127.0.0.1:8443`。测试中的 FRP 服务端也只在回环接口上开放了映射端口。提供公网访问时，应在[镜像服务上启用 HTTPS](configuration.md#镜像服务与-tls)，将 `mirror.publicUrl` 设为对外使用的 HTTPS 源地址，并为该主机名配置证书。FRP 两端之间的 TLS 无法保护包管理器到映射端口之间的连接。请保持镜像服务的认证功能开启，并为 FRP 使用独立的凭据。

## 在 Retriever 中集成

**NFrp** 的[服务端库](https://github.com/Nu0vo1212/Rust-Frp/blob/v0.7.11/server/src/lib.rs)提供 `serve` 和 `serve_on`。[客户端软件包](https://github.com/Nu0vo1212/Rust-Frp/blob/v0.7.11/client/Cargo.toml)只定义了可执行目标。[程序入口](https://github.com/Nu0vo1212/Rust-Frp/blob/v0.7.11/client/src/main.rs#L23-L58)中的客户端会话仅在所属 crate 内部可用。若要在一个可执行文件中集成两端，还需要客户端库接口。

**rfrp** 在 crates.io 上发布了 [rfrp-client 0.3.1](https://crates.io/crates/rfrp-client/0.3.1) 和 [rfrp-server 0.3.1](https://crates.io/crates/rfrp-server/0.3.1)。两份发布包中的库目标和导出接口均已核对。[客户端](https://github.com/HuChengSheng/rfrp/blob/v0.3.1/sdk/rust/client/src/lib.rs)提供 `Client::start_frp`、`status` 和 `drain`，[服务端](https://github.com/HuChengSheng/rfrp/blob/v0.3.1/sdk/rust/server/src/lib.rs)提供 `Gateway::load_frp`、`observer` 和 `serve_network`。两者都使用应用的 Tokio 运行时。客户端成功启动时，远程端口可能尚未注册。因此，就绪检查需要查看每条映射的实际状态。

集成 rfrp 时需要处理两个问题。首先，库从可信的 FRP 配置文件读取设置，需要与 Retriever 通过 YAML 和环境变量管理密钥的方式衔接。其次，服务端软件包自带一份 `russh`，[工作区清单](https://github.com/HuChengSheng/rfrp/blob/v0.3.1/Cargo.toml)引用了 `vendor/russh`。更新 Retriever 锁定的 SSH 库时，这份副本不会随之更新。引入 SDK 前，需要审核其依赖，在两种架构上使用 musl 试编译，并测量二进制文件大小和内存占用。

### 依赖检查

在 Retriever 项目清单的独立副本上运行了 `cargo generate-lockfile`。[锁定的 russh 版本](ssh.md#ssh-库版本)要求 `ssh-key ^0.7`。以下两种组合都在编译前的依赖解析阶段失败。

| 新增软件包 | 冲突的版本要求 |
|---|---|
| `rfrp-client 0.3.1` 和 `rfrp-server 0.3.1` | `rfrp-server` 锁定了 `ssh-key =0.7.0-rc.13` |
| `rfrp-client 0.3.1` 和 `nfrp-server 0.7.11` | `nfrp-server` 引入 `russh 0.65.0`，它锁定了 `ssh-key =0.7.0-rc.11` |

仅添加 `rfrp-client 0.3.1` 时，Cargo 成功解析了依赖。锁文件中的软件包数量（包含 Retriever）从 337 增至 566。RustSec 对该依赖图未报告安全公告，但仓库的许可证检查未通过，原因是 `zstd-sys` 要求的 BSD-2-Clause 不在许可列表中。这次实验仅检查了客户端的依赖解析。

在客户端和服务端能使用兼容的 `ssh-key` 版本后，可以重新评估用 rfrp SDK 构建单一可执行文件的方案。同时需要保留 Retriever 所用 SSH 库中针对通道关闭问题的修复。

本次测试未覆盖将 SDK 编入 Retriever、持续负载、网络重连、UDP 或其他代理类型。
