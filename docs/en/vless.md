# VLESS + REALITY + Vision

[English](vless.md) · [Русский](../vless.md) · [简体中文](../zh-CN/vless.md)

Retriever 0.3.0 was tested with a separate Xray-core or sing-box process exposing a SOCKS5 listener. The binary has no built-in VLESS implementation. The Rust candidate failed interoperability tests in both directions.

For a client that already exposes SOCKS5 on the same host, set its address in `upstreams`. This example uses a local client on port 1081.

```yaml
socks:
  listen: 127.0.0.1:1080
upstreams:
  - type: socks5
    address: 127.0.0.1:1081
```

This configuration has a single upstream to prevent direct fallback if the external client is down. In a container, `127.0.0.1` refers to its own network namespace.

## Interoperability test

The Linux amd64 test covered [Xray-core 26.12.22](https://github.com/XTLS/Xray-core/releases/tag/v26.12.22), [sing-box 1.14.11](https://github.com/SagerNet/sing-box/releases/tag/v1.14.11) and [xray-rs 3.5.1](https://crates.io/crates/xray-rs/3.5.1). Rows are clients and columns are servers.

| Client | Xray-core | sing-box | xray-rs |
|---|---|---|---|
| Xray-core | Passed | Passed | Failed |
| sing-box | Passed | Passed | Failed |
| xray-rs | Failed | Failed | Failed |

Each pair ran in an isolated loopback-only network. The test used ephemeral keys and a certificate, a local TLS service for REALITY and a separate HTTPS endpoint serving 256 KiB of random data. The HTTPS certificate and the full response were verified. The test Xray-core outbound explicitly allowed the local destination IP and port as described in the [Freedom documentation](https://xtls.github.io/en/config/outbounds/freedom.html).

Each transfer ran first through the client’s SOCKS5 port and then through Retriever in front of that port. The same four reference pairs passed both runs. The xray-rs client failed REALITY authentication with both reference servers. In the reverse direction, the xray-rs server reported `BadCertificate` during TLS setup. The xray-rs pair also failed to complete the transfer. These tests do not establish the underlying protocol defect.

The published xray-rs 3.5.1 package did not build as shipped on Linux with Rust 1.100.1. In the test copy only, the `all` feature was enabled for `socket2 0.5` and the unused `Error` import was removed from `proxy/dokodemo/fakeudp_linux.rs`. Protocol code was unchanged. Retriever does not ship those dependencies or executables.

The alternative [xray-rust 0.12.0](https://github.com/aimalygin/xray-rust/blob/057316cabe73f88483428a9c1d85f7f870ffc2f0/README.md) targets outbound connections and explicitly excludes Xray server protocols. Only its documented capabilities and interfaces were reviewed. It was not included in the network tests.
