# UDP over SOCKS5

[English](udp.md) · [Русский](../udp.md) · [简体中文](../zh-CN/udp.md)

For applications that support [SOCKS5 UDP ASSOCIATE](https://www.rfc-editor.org/rfc/rfc1928.html#section-7), you can enable UDP on the `socks` listener. The default is TCP only. The mirror, HTTP proxy and TCP tunnels operate independently of this setting.

In [TUN mode](tun.md), Retriever uses only the first upstream in the selected chain for ordinary UDP, including QUIC. If that upstream does not support UDP, Retriever drops the datagrams. With split tunneling, permitted direct traffic bypasses the chain.

```yaml
socks:
  listen: 127.0.0.1:1080
  udp: true
upstreams:
  - type: direct
```

The equivalent settings are `RETR_SOCKS__UDP=true` and `--set socks.udp=true`. With an explicit `direct` exit, clients can send datagrams to destinations reachable from the Retriever host, including local services. Outside loopback, set a SOCKS5 username and password. In an isolated trusted network, you can explicitly allow anonymous access with `auth: {enabled: false}` on the `socks` listener. Enforce access restrictions at the network level. SOCKS5 itself does not encrypt the password or UDP traffic.

## Exit selection

- `direct` sends UDP from the Retriever host. It uses the system resolver in `dns.mode: auto` and `system`, and DNS over HTTPS in `doh`.
- `socks5` passes destination names to the external proxy in `auto` mode. In `system` and `doh` modes, Retriever resolves each name according to the [DNS settings](configuration.md#dns) and sends the IP to the proxy. The proxy must support UDP ASSOCIATE. If credentials are configured, username and password authentication is required. The UDP relay address must match the proxy’s TCP peer. An unspecified address or the configured proxy name is also accepted.
- Retriever skips `ssh`, `http`, `https`, `vless` and `socks5` with [`httpsRelay`](configuration.md#httpsrelay). Enabling UDP requires at least one `direct` upstream or a `socks5` upstream without `httpsRelay` on the route.

When Retriever resolves names itself, each association allows up to four concurrent lookups. The timeout for resolution and sending the datagram is five seconds in total. At capacity, Retriever drops additional datagrams addressed by name. Datagrams addressed by IP and incoming replies continue to flow. An unreachable destination does not close the association.

On SOCKS5 and `mixed` listeners, each association uses the first compatible exit that connects successfully, in configuration order. Direct traffic requires an explicit `type: direct` entry on the route. If the upstream control connection closes, the client must open a new association.

If a TCP connection to the SOCKS5 proxy itself fails, Retriever skips that proxy for five seconds when another UDP-capable upstream follows it. Regular TCP connections and UDP ASSOCIATE control connections share this backoff. Retriever tries the last compatible upstream even during backoff.

## turnRelay

To reach SOCKS5 through [TURN](configuration.md#turnrelay), set `udp: true` on the client’s `socks5` or `mixed` listener and add `turnRelay` to the `type: socks5` upstream. On the VPS, set `protocol: socks5` on the `turnServer` listener and set `target` to the IP and port of a SOCKS5 proxy that supports UDP ASSOCIATE, for example `127.0.0.1:1080`.

- The receiver supports both TCP and UDP. The client opens a dedicated QUIC connection to the receiver for each association. The receiver opens the TCP control connection to the proxy and checks the UDP relay address against `target`.
- The receiver sees the SOCKS5 upstream username and password if configured. Use a trusted VPS. The credentials in `turnRelay.auth` are separate and authenticate the client to the TURN server.
- `protocol: tcp` supports TCP connections to SOCKS5 but does not support UDP ASSOCIATE. For UDP datagrams to a single fixed service, pair `turnUdp` with `turnServer` set to `protocol: udp`.

## Ports and limits

The client completes normal SOCKS5 authentication over TCP and sends UDP ASSOCIATE with its UDP socket’s IP address and port. Clients that do not yet know the endpoint can use zeros. The relay checks the source IP against the TCP peer. If the requested port is zero, the first valid datagram from that IP fixes the port. A change of port requires a new association.

Retriever returns its local interface address and a dynamic UDP port for that association. The client must be able to reach both ports. Publishing only TCP port 1080 or UDP port 1080 in Docker or Kubernetes is insufficient. A local client can use a shared network with direct access to the assigned port. Retriever does not translate the relay address or port for NAT.

- Destinations can be IPv4 addresses, IPv6 addresses or domain names. Retriever drops datagrams with nonzero `FRAG`, malformed headers or sizes above 65,507 bytes including the SOCKS5 header.
- Each process supports up to 128 associations. Each association remembers up to 128 recent destinations. Direct replies must come from the requested IP address and port within 120 seconds of the most recent send to that destination. With an external SOCKS5 proxy, only the selected relay can send replies. If the proxy received a domain name in `auto` mode, its reply can contain the resolved IP in place of that name, with the same port.
- The association closes when either TCP control connection ends, Retriever shuts down or there have been no successful transfers for five minutes.

## External SOCKS5 test

On isolated loopback, Retriever 0.3.0 relayed ten 256-byte datagrams through a separate sing-box 1.14.11 SOCKS5 server with password authentication. Every response matched. Prometheus recorded 2,560 payload bytes in each direction and zero active associations after the control connection closed. NAT traversal was not tested.
