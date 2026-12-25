# UDP over SOCKS5

[English](udp.md) · [Русский](../udp.md) · [简体中文](../zh-CN/udp.md)

For applications that support [SOCKS5 UDP ASSOCIATE](https://www.rfc-editor.org/rfc/rfc1928.html#section-7), you can enable UDP on the `socks` listener. The default is TCP only. The mirror, HTTP proxy and TCP tunnels operate independently of this setting.

```yaml
socks:
  listen: 127.0.0.1:1080
  udp: true
upstreams:
  - type: direct
```

The equivalent settings are `RETR_SOCKS__UDP=true` and `--set socks.udp=true`. With an explicit `direct` exit, clients can send datagrams to destinations reachable from the Retriever host, including local services. SOCKS5 requires a username and password outside loopback. Restrict access to a trusted network. SOCKS5 itself does not encrypt the password or UDP traffic.

## Exit selection

- `direct` sends UDP from the Retriever host, which resolves destination names locally. Each association allows up to four concurrent name lookups with a five-second timeout. At capacity, it drops additional datagrams addressed by name. Datagrams addressed by IP and incoming replies continue to flow. An unreachable destination does not close the association.
- `socks5` forwards the destination to an external SOCKS5 proxy for remote name resolution. The proxy must support UDP ASSOCIATE. If credentials are configured, username and password authentication is required. The UDP relay address must match the proxy’s TCP peer. An unspecified address or the configured proxy name is also accepted.
- Retriever skips `ssh`, `http` and `https`. Enabling UDP without at least one `direct` or `socks5` exit fails configuration validation.

Each association uses the first compatible exit that connects successfully, in configuration order. Direct traffic requires an explicit `type: direct` entry. If the upstream control connection closes, the client must open a new association.

## Ports and limits

The client completes normal SOCKS5 authentication over TCP and sends UDP ASSOCIATE with its UDP socket’s IP address and port. Clients that do not yet know the endpoint can use zeros. The relay checks the source IP against the TCP peer. If the requested port is zero, the first valid datagram from that IP fixes the port. A change of port requires a new association.

Retriever returns its local interface address and a dynamic UDP port for that association. The client must be able to reach both ports. Publishing only TCP port 1080 or UDP port 1080 in Docker or Kubernetes is insufficient. A local client can use a shared network with direct access to the assigned port. Retriever does not translate the relay address or port for NAT.

- Destinations can be IPv4 addresses, IPv6 addresses or domain names. Retriever drops datagrams with nonzero `FRAG`, malformed headers or sizes above 65,507 bytes including the SOCKS5 header.
- Each process supports up to 128 associations. Each association remembers up to 128 recent destinations. Direct replies must come from the requested IP address and port within 120 seconds of the most recent send to that destination. With an external SOCKS5 proxy, only the selected relay can send replies. The proxy is trusted to resolve domain names. A reply can contain the resolved IP instead of the name, with the same port.
- The association closes when either TCP control connection ends, Retriever shuts down or there have been no successful transfers for five minutes.

## External SOCKS5 test

On isolated loopback, Retriever 0.3.0 relayed ten 256-byte datagrams through a separate sing-box 1.14.11 SOCKS5 server with password authentication. Every response matched. Prometheus recorded 2,560 payload bytes in each direction and zero active associations after the control connection closed. NAT traversal was not tested.
