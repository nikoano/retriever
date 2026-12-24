# FRP compatibility

[English](frp.md) · [Русский](../frp.md) · [简体中文](../zh-CN/frp.md)

Both Rust implementations forwarded TCP traffic when paired with the official FRP client or server. **rfrp** provides libraries for both endpoints, but Cargo could not resolve the dependencies of either tested SDK pairing with Retriever. These tests used standalone executables. Retriever does not currently have a built-in FRP transport or FRP configuration options.

## Test coverage

The Linux amd64 test ran in a separate network namespace with only the loopback interface. The SHA-256 of each release archive matched the digest in GitHub Releases.

- [Official frp 0.72.1](https://github.com/fatedier/frp/releases/tag/v0.72.1) provided the Go `frpc` and `frps` binaries.
- [Rust-Frp (NFrp) 0.7.11](https://github.com/Nu0vo1212/Rust-Frp/releases/tag/v0.7.11) also ships executables named `frpc` and `frps`. The `-v` flag reports `0.71.0`, so the project version here comes from the release tag.
- [rfrp 0.3.1](https://github.com/HuChengSheng/rfrp/releases/tag/v0.3.1) ran as `rfrpc` or `rfrps` with `--mode frp`. Its [documented compatibility baseline](https://github.com/HuChengSheng/rfrp/blob/v0.3.1/docs/frp.md) is frp 0.72.0. This test used Go frp 0.72.1.

| Client | Server | FRP v1 | FRP v2 |
|---|---|---|---|
| NFrp 0.7.11 | Go frps 0.72.1 | Passed | Passed |
| Go frpc 0.72.1 | NFrp 0.7.11 | Passed | Passed |
| rfrpc 0.3.1 | Go frps 0.72.1 | Passed | Passed |
| Go frpc 0.72.1 | rfrps 0.3.1 | Passed | Passed |

In each of the eight combinations, the client registered one TCP port on the server. Four concurrent connections to that port each sent 1 MiB of random data to a local service behind the client. On every connection the SHA-256 of the echoed data matched the original.

### Settings and rejection tests

- All tests used TCP multiplexing, a random token and mutual TLS authentication. A temporary CA issued separate certificates for the client and server. The server allowed only the port allocated for the test.
- The client verified the CA and the server name `server.test`. See the [Go frp TLS guide](https://gofrp.org/en/docs/features/common/network/network-tls/) for its settings. On the NFrp client, the test explicitly set `tls_enable = true`, `verifyServerCert = true`, `tls_server_name` and `trustedCaFile`. The [NFrp TLS implementation](https://github.com/Nu0vo1212/Rust-Frp/blob/v0.7.11/common/src/frp/tls.rs#L473-L521) uses a separate flag to enable verification.
- Each combination ran with four separate configuration errors. We changed the client's trusted CA, the expected server name, the client certificate to one signed by a different CA, and the token, one at a time. All 32 cases failed to establish forwarding.
- When the Go client stopped, `rfrps` logged a TLS disconnect without `close_notify`. All transferred data had already been verified. Graceful shutdown during active transfers still needs testing.

## Publishing a Retriever mirror through FRP

We tested the HTTPS mirror in Retriever 0.3.0 with two FRP v2 pairs. The first paired `rfrpc` 0.3.1 with Go `frps` 0.72.1. The second paired Go `frpc` 0.72.1 with `rfrps` 0.3.1. Retriever, the FRP client and the FRP server ran as separate processes. The FRP client forwarded TCP to the mirror's local listener. The test client connected only to the port mapped on the FRP server.

Both pairs used token authentication and mutual TLS for the FRP tunnel. Each request also used HTTPS all the way to Retriever. The test client verified the mirror certificate against a separate CA and checked the name `mirror.test`. TLS 1.3 was negotiated. The results were identical for both pairs.

| `GET /v2/` via the mapped port | Mirror response |
|---|---|
| No credentials | HTTP 401 with a Basic challenge |
| `reader` with an incorrect password | HTTP 401 with a Basic challenge |
| `reader` with the mirror password | HTTP 200 with body `{}` |

All six responses included `Docker-Distribution-Api-Version: registry/2.0` and `Cache-Control: private, no-store`. This checks the OCI API entry point and access control. It does not test downloading a layer through FRP.

When the FRP client and Retriever share a network namespace, bind `mirror.listen` to loopback, for example `127.0.0.1:8443`. The FRP server also exposed the mapped port only on loopback in this test. For public access, keep [HTTPS on the mirror](configuration.md#mirror-and-tls), set `mirror.publicUrl` to the external HTTPS origin, and use a certificate for that hostname. TLS between FRP endpoints does not cover the connection from a package client to the mapped port. Keep mirror authentication enabled and use a different credential for FRP.

## Embedding in Retriever

**NFrp.** Its [server library](https://github.com/Nu0vo1212/Rust-Frp/blob/v0.7.11/server/src/lib.rs) exposes `serve` and `serve_on`. The [client package](https://github.com/Nu0vo1212/Rust-Frp/blob/v0.7.11/client/Cargo.toml) defines only a binary target. The [entry point](https://github.com/Nu0vo1212/Rust-Frp/blob/v0.7.11/client/src/main.rs#L23-L58) exposes the client session only within its own crate. Embedding both endpoints in one executable would require a client library interface.

**rfrp.** Both [rfrp-client 0.3.1](https://crates.io/crates/rfrp-client/0.3.1) and [rfrp-server 0.3.1](https://crates.io/crates/rfrp-server/0.3.1) are available on crates.io. The library targets and exports were checked in both published archives. The [client](https://github.com/HuChengSheng/rfrp/blob/v0.3.1/sdk/rust/client/src/lib.rs) exposes `Client::start_frp`, `status` and `drain`. The [server](https://github.com/HuChengSheng/rfrp/blob/v0.3.1/sdk/rust/server/src/lib.rs) provides `Gateway::load_frp`, `observer` and `serve_network`. Both use the application's Tokio runtime. A successful client startup can precede remote registration. Readiness would need to reflect the status of each mapping.

Two integration issues matter for Retriever. The libraries accept trusted FRP configuration files, so they need to fit Retriever's YAML and environment-based secret handling. The server package includes its own copy of `russh`. The [workspace manifest](https://github.com/HuChengSheng/rfrp/blob/v0.3.1/Cargo.toml) references `vendor/russh`. Updating Retriever's pinned SSH library would leave that copy unchanged. Before adding the SDK, review its dependencies, build it with musl on both architectures and measure the binary size and memory use.

### Dependency check

We ran `cargo generate-lockfile` on a separate copy of the Retriever manifest. The [pinned russh revision](ssh.md#ssh-library-version) requires `ssh-key ^0.7`. Cargo rejected both combinations before compilation.

| Added packages | Conflicting requirement |
|---|---|
| `rfrp-client 0.3.1` and `rfrp-server 0.3.1` | `rfrp-server` pins `ssh-key =0.7.0-rc.13` |
| `rfrp-client 0.3.1` and `nfrp-server 0.7.11` | `nfrp-server` pulls in `russh 0.65.0`, which pins `ssh-key =0.7.0-rc.11` |

With just `rfrp-client 0.3.1`, Cargo resolved 566 packages including Retriever, up from 337. RustSec reported no advisories for the resulting graph, while the repository's license check flagged the BSD-2-Clause requirement of `zstd-sys`. That experiment covered dependency resolution for the client only.

For a single-binary prototype, revisit the rfrp SDK when both sides can use compatible versions of `ssh-key`. Keep the channel cleanup fix in Retriever's SSH library.

Building Retriever with the SDK, sustained load, network reconnection, UDP and other proxy types were outside the scope of this test.
