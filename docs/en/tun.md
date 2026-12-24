# IP tunneling with TUN

[English](tun.md) · [Русский](../tun.md) · [简体中文](../zh-CN/tun.md)

For automatic interface, route, DNS and kill switch configuration on Linux and Windows, see [Desktop VPN](../../desktop/README.en.md#vpn-on-linux-and-windows). The CLI command below is separate.

[Android](../../android/README.en.md) passes VpnService packets to the core using `Vpn::prepare_mobile`. This mode supports one remote upstream, app and destination rules, and optional Hub reporting. On a network change the service keeps the interface open and prepares a new connection. Android controls always-on VPN and blocking connections outside the VPN.

The [macOS system extension](../../desktop/README.en.md#vpn-on-macos) uses `Vpn::prepare_with_dns`. Only port 53 queries addressed to the tunnel DNS servers use the DoH handler. Other destinations follow the usual TCP or UDP rules. This is a full tunnel without a separate kill switch.

[iOS and iPadOS](../../ios/README.en.md) use `Vpn::prepare_mobile_with_dns` and the same `NEPacketTunnelFlow` adapter as macOS. The extension supports one remote upstream, two system tunnel DNS addresses and optional Hub reporting. Portable profiles do not contain split-tunneling rules.

In 0.18.0, the Rust core accepts IP packets from the host platform. On Linux, `retriever tun` attaches to an existing TUN interface. Applications can use Retriever without configuring a proxy if the operating system routes their traffic through that interface.

**The device owner must configure routes, system DNS and a kill switch to block traffic if the tunnel fails.** The command does not enable a VPN in Desktop or change the routing table. The Linux kernel may add an IPv6 link-local route when Retriever attaches to the interface. Stopping Retriever leaves system settings in place. Test routing in a separate network namespace first.

## Running on Linux

You need access to an existing TUN interface without a packet information (PI) header, an MTU of 1280–9000 and the client addresses. When attaching to the device, the library disables TUN segmentation offload. For a local client, a single IPv4 address with a `/32` prefix and a single IPv6 address with a `/128` prefix usually suffice. Only allow sources from trusted networks. Device access and the `--source` filter determine who can use the upstream. The local proxy password does not apply to IP packets.

This example uses a [standard OpenSSH server](ssh.md) with TCP forwarding enabled. Set the environment variables from [ssh-openssh.yaml](../../examples/configs/ssh-openssh.yaml) and substitute your interface name and client addresses. The `check` command validates the profile. The `tun` command validates route names, MTU and TUN options at startup.

```sh
retriever check -c examples/configs/ssh-openssh.yaml
retriever tun -c examples/configs/ssh-openssh.yaml --device retr0 --listener socks \
  --source 10.77.0.2/32 --source fd00:77::2/128
```

The command reads the profile from YAML or the environment and supports `--set` overrides. It uses only the `via` chain of the selected SOCKS5, HTTP(S) or `mixed` listener. Local servers, reverse SSH tunnels, the bot, Hub and Agent stay off in this mode. SIGTERM and Ctrl+C stop the tunnel. If the device disappears, the command exits with an error.

## Choosing an upstream

With no routing rules, all captured connections use the route selected by `--listener`. Each `--route` rule maps a domain suffix or CIDR block to a listener name. In this example, a [profile with multiple upstreams](../../examples/configs/multi-mixed.yaml) routes the specified domains and subnet directly and sends other traffic through SSH.

```sh
retriever tun -c examples/configs/multi-mixed.yaml --device retr0 --listener mixed-relay \
  --source 10.77.0.2/32 --source fd00:77::2/128 \
  --route example.org=socks-local --route 192.0.2.0/24=socks-local \
  --exclude 198.51.100.0/24
```

1. Retriever drops packets from unauthorized sources, IP fragments, multicast traffic and packets destined for networks listed in `--exclude`. To bypass the tunnel for a network, exclude it when configuring the operating system’s routes.
2. For an address learned from an intercepted DNS reply, the most specific domain rule wins. Each rule covers the domain and its subdomains. If different upstream chains apply to the same IP, Retriever blocks new connections until the conflict expires. Existing TCP streams keep their original route.
3. If no domain rule matches, Retriever selects the longest matching network prefix, then falls back to `--listener`. These IP rules also apply when an application connects without DNS or uses its own encrypted DNS.

TCP tries upstreams in order, including an explicitly configured `direct` fallback. Ordinary UDP can use **only the first upstream**, which must be `direct` or a SOCKS5 proxy that successfully negotiates UDP ASSOCIATE. For example, with `via: [ssh, direct]`, Retriever drops datagrams, including QUIC. The listener’s `udp` setting applies to [regular SOCKS5](udp.md) and has no effect on TUN packet handling.

With [`httpsRelay`](configuration.md#httpsrelay) the VPN exemption covers only the first server’s TCP endpoint. If that upstream comes first, ordinary UDP is dropped even with SOCKS5.

With [turnRelay](configuration.md#turnrelay), VPN pins the first hop. Linux and Windows restrict the TURN exception to the selected UDP or TCP port. TLS uses TCP. The VPS receiver is not added to the exceptions. SSH still carries only TCP even with TURN over UDP. Application UDP and QUIC require SOCKS5 UDP ASSOCIATE and `protocol: socks5` on the receiver. VPN cannot start with a selected meeting upstream if the adapter is unavailable.

In applications with an authorized adapter, the core obtains the session endpoint before applying VPN routes. Changing its address, protocol or TLS verification name requires restarting VPN. Existing exceptions are not expanded automatically.

## DNS and loop prevention

Retriever handles DNS on TCP and UDP port 53 separately. The query name selects the route to the DoH server. If no domain rule matches, `--listener` applies. Use the [DNS settings](configuration.md#dns) in `auto` or `doh` mode. The `system` mode is incompatible with TUN. If DoH fails, the client receives SERVFAIL. Retriever never retries the query over unencrypted system DNS.

With domain rules enabled, the core associates addresses from A and AAAA records with a route, following the CNAME chain. The mapping lasts for the shortest TTL in the chain, up to five minutes. The core stores up to 8192 addresses in memory. If the table has no room, it rejects the new response. Queries for HTTPS, SVCB, CNAME and DNAME records receive empty answers to prevent clients from bypassing the selected route via address hints or aliases. Clients with their own DNS or stale cache entries may still match an IP rule. If traffic must go through a proxy, the safer choice is to make the proxy the default upstream.

**Exclude Retriever’s own outbound traffic from capture by the operating system.** This includes SSH connections, proxy endpoints, DoH and initial name resolution. Otherwise, routing loops may interrupt connectivity. The core also drops packets sent to its own ports and known service endpoints, including the Hub. Server IP addresses are resolved at startup. Restart the tunnel if they change. For SOCKS5, the core excludes all UDP traffic to the relay IP because the relay port is dynamic. If the operating system selects a client address as the source for a direct connection, Retriever skips `direct` and all subsequent upstreams in the chain.

## Split tunneling in Desktop

With [Desktop VPN](../../desktop/README.en.md#split-tunneling), the core chooses between the VPN and a direct connection after receiving the packet from TUN. It compares the app and destination against the lists. A match in either list is sufficient. The mode determines which traffic can connect directly. For VPN traffic, the domain and subnet rules then select a `via` chain. The Desktop lists have no effect on the `retriever tun` command.

The core provides `Vpn::prepare_split`, `SplitRules` and `SplitPlatform` for split tunneling. The platform identifies socket owners and opens permitted direct sockets outside TUN capture. Linux uses socket marks and UID-based routing rules. Windows uses the original network interface and dynamic WFP filters. A direct route can keep working when the VPN server is unreachable. Forwarding stops if the TUN device or the Retriever process disappears.

If the destination does not match and the required app identity is unknown, traffic stays on the VPN. Retriever rechecks direct UDP routing in both directions because another process can reuse the local port. Conflicting domain rules on a shared IP block new connections. DNS on port 53 uses DoH. The DNS query itself is routed using the queried name and the socket owner, which may be the system resolver. Apps that use their own DNS may leave the core without a domain mapping. With app rules enabled, Desktop treats the original app as unknown for queries to the tunnel’s system DNS addresses and uses the VPN unless a domain matches.

## Integration

`retriever_core::tun::run` takes a parsed profile, `Options`, a device implementing `AsyncRead` and `AsyncWrite`, and a `CancellationToken`. Each read or write transfers one IPv4 or IPv6 packet. The core uses `ipstack` for TCP and UDP. ICMP and fragment reassembly are unsupported. Up to 512 flow handlers can run concurrently. Queues inside the network stack have no hard memory limit. See [tests/tun.rs](../../tests/tun.rs) for tests using synthetic packets.

Each inbound UDP flow can queue up to 128 datagrams. The aggregate packet limit is 8 MiB divided by the MTU. New datagrams are dropped when the queue is full. Total network stack memory can exceed this input queue budget. Packets with a damaged IPv4 header are dropped before UDP queue accounting.
