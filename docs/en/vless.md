# VLESS, Vision and REALITY

[English](vless.md) · [Русский](../vless.md) · [简体中文](../zh-CN/vless.md)

The Retriever client and server support VLESS 0 over TLS or REALITY, both with optional Vision. The Rust binary includes [beam-core](https://github.com/DemirSe/beam/tree/8a2edf8e4f78e95898f124825fb8ff6810e5e810/crates/beam-core) for Vision and server-side REALITY authentication, and rustls with AWS-LC for TLS. The local [beam-sys patch](../../vendor/beam-sys/PATCH.md) adds support for macOS.

## Choosing a mode

Choose the same row for both peers. The examples listen on TCP 443 on the server and expose local SOCKS5 on port 1080 to client applications. To serve a website and HTTP CONNECT on one port, see the separate [HTTPS proxy](https.md).

| Mode | Server | Client |
|---|---|---|
| TLS | [YAML](../../examples/configs/vless-server.yaml) · [ENV](../../examples/configs/vless-server.env) | [YAML](../../examples/configs/vless-client.yaml) · [ENV](../../examples/configs/vless-client.env) |
| TLS + Vision | [YAML](../../examples/configs/vless-vision-server.yaml) · [ENV](../../examples/configs/vless-vision-server.env) | [YAML](../../examples/configs/vless-vision-client.yaml) · [ENV](../../examples/configs/vless-vision-client.env) |
| REALITY | [YAML](../../examples/configs/vless-reality-server.yaml) · [ENV](../../examples/configs/vless-reality-server.env) | [YAML](../../examples/configs/vless-reality-client.yaml) · [ENV](../../examples/configs/vless-reality-client.env) |
| REALITY + Vision | [YAML](../../examples/configs/vless-reality-vision-server.yaml) · [ENV](../../examples/configs/vless-reality-vision-server.env) | [YAML](../../examples/configs/vless-reality-vision-client.yaml) · [ENV](../../examples/configs/vless-reality-vision-client.env) |

1. Run `retr uuid` once. It prints only a UUIDv4. Set the same `VLESS_UUID` on both peers. Keep it secret. Authenticated clients can establish TCP connections through the server, including to internal resources it can reach.
2. Set `UPSTREAM_ADDRESS` to the Retriever server address and port, such as `proxy.example.org:443`. On the server, `vless` configures the listener and `upstreams` determines how to reach the requested destination. The client uses a `type: vless` upstream.
3. For Vision, set `flow: xtls-rprx-vision` on both peers. Otherwise omit `flow`. With a third-party peer, choose TCP (raw). If the peer requires VLESS `encryption` or `decryption`, set it to `none`.

Destinations can be domains, IPv4 or IPv6 addresses. Each TCP stream uses a separate connection. UDP and multiplexing are unsupported. The server may send the VLESS response with the first data from the destination. Once the client sends the request, an authentication failure does not replay the open stream through another upstream.

Starting in 0.8.0, if the TCP connection to the VLESS server fails, Retriever skips this upstream for new connections for five seconds if another upstream follows it. TLS, authentication and destination errors do not trigger this delay. [Metrics](metrics.md) and Telegram identify the upstream mode.

## TLS

In the examples, `VLESS_DOMAIN` points to the server and ACME TLS-ALPN-01 handles automatic certificate issuance. To use an existing certificate, set `vless.tls: {mode: manual, cert: /path/fullchain.pem, key: /path/key.pem}`.

If `address` contains an IP and the certificate covers a domain name, set `serverName` to that domain in the same upstream. A PEM file in `caFile` replaces the built-in trusted roots for that upstream. Name verification remains mandatory.

## REALITY

REALITY uses TLS 1.3. On the server, `vless.reality` replaces `vless.tls`. On the client, set `serverName` and the `reality` block in the `type: vless` upstream. This mode rejects `caFile`. Synchronize both clocks. The server uses a 60-second time window.

In 0.8.0, `retr reality-keypair` generates an X25519 key pair and a short ID. It prints three lines in `NAME=value` format. Both generation commands use the system source of randomness and require no external tools.

In [Telegram](telegram.md), open Settings and choose UUID and keys. After a separate confirmation, the bot sends a fresh UUID, key pair and short ID. The draft and running services remain unchanged. **The secrets stay in Telegram.** Use the CLI to generate them locally.

- Keep `REALITY_PRIVATE_KEY` on the server and set `REALITY_PUBLIC_KEY` on the client. Each key is 32 bytes encoded as 43 unpadded Base64URL characters.
- Set the same `REALITY_SHORT_ID` on both peers. The generator produces 16 hexadecimal digits. Manual values must have an even length of 2 to 16 digits. Quote the value in YAML to preserve leading zeros.
- Set `REALITY_SERVER_NAME` to the same DNS name on both peers. The server's `REALITY_TARGET` is the address and port of the HTTPS service that serves this name. **Use only a service you own or have permission to use.** The address must not point back to the VLESS listener. The server relays ordinary TLS connections with the expected SNI to this fixed address through its upstreams. Other names are rejected. The administrator is responsible for allowing access and for the load placed on that service.

When the ports match, `retr check` rejects an IP pointing to the same listener. This includes `localhost` when the listener binds to loopback or all interfaces. The check makes no DNS queries. At runtime Retriever checks all addresses it resolves locally. When an upstream handles DNS, the listener rejects a returning copy of the same active TLS request.

Each listener accepts up to 64 concurrent site connections. As of 0.8.0, site relays close after 60 seconds of inactivity. Traffic in either direction resets the timer.

## Interoperability test

[GitHub Actions](../../.github/workflows/build.yml) runs the [interoperability test](../../tests/load.en.md) on Linux amd64 and arm64 before packaging. Each of the four modes covers five pairs. Retriever connects to itself, [Xray-core 26.12.22](https://github.com/XTLS/Xray-core/releases/tag/v26.12.22) and [sing-box 1.14.11](https://github.com/SagerNet/sing-box/releases/tag/v1.14.11). Both external programs also connect to Retriever. The HTTPS service checks each 256 KiB POST body. The client verifies the certificate and compares the response byte for byte. The REALITY tests also check access to the authorized site and rejection of a different SNI.

All services used loopback. These tests do not establish availability on a specific network or behavior under DPI.

The 0.3.0 tests used a separate VLESS client accessed through SOCKS5. At that time, [xray-rs 3.5.1](https://crates.io/crates/xray-rs/3.5.1) failed to interoperate with Xray-core and sing-box. The current implementation does not include that library.
