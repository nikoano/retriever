# Connecting multiple Retriever instances

[English](topology.md) · [Русский](../topology.md) · [简体中文](../zh-CN/topology.md)

**As of 0.29.2.** A Retriever instance can accept connections as a server and connect to the next server as a client. This lets you build a chain from your own nodes. [Hub and Agent](management.md) let you monitor each node and perform the actions it allows. Each node still determines where to send traffic.

## How one connection travels

Suppose an application on a PC needs a Finnish public IP, but the PC can only reach a VPS in Moscow. All three machines run Retriever.

```text
PC ── VLESS/TLS ──► Moscow ── SSH ──► Helsinki ── direct ──► example.org
```

1. **PC** accepts a local connection from the application on a `mixed` listener and forwards it to the [VLESS](vless.md) server in Moscow.
2. **Moscow** accepts VLESS and selects the [SSH upstream](ssh.md) in Helsinki. Moscow acts as a server for the PC and a client of Helsinki.
3. **Helsinki** accepts SSH and opens a TCP connection to `example.org`. The website sees the Finnish node’s public IP.

In the diagram, `direct` means that Helsinki connects directly to the destination. The built-in SSH server opens the socket itself. Its listener has no `via` setting. To extend the chain beyond Helsinki, use a proxy listener there that can select another upstream, such as VLESS or HTTPS, and adapt the connection from Moscow accordingly.

**Chaining and failover use different settings.** With `via: [moscow, helsinki]` on the PC, Retriever tries Moscow first. If that fails, it can connect to Helsinki and bypass Moscow. To make Moscow mandatory, select only `moscow` on the PC and configure the `helsinki` upstream in Moscow. Set any backup for the second leg in Moscow too.

The [integration test](../../tests/proxy.rs) `tunnel_retries_via_http_and_socks_upstreams` covers a similar case. After the first HTTP proxy returns 503, the tunnel selects the second proxy, which forwards the connection to another instance over SOCKS5.

## Other setups

| Goal | Setup |
|---|---|
| Share one VPS among one or more clients | Connect each client to a listener on the VPS using SSH, VLESS, HTTPS, HTTP or SOCKS5. |
| Use different upstreams for different applications | Create [multiple local listeners](configuration.md) with separate `via` lists and point each application to its port. [Desktop VPN](tun.md) can select a listener by domain or subnet. |
| Reach a server through an HTTPS proxy | Set [`httpsRelay`](configuration.md#httpsrelay) on the destination upstream. The proxy uses CONNECT to open a TCP connection to the server. |
| Reach a VPS through TURN | [`turnRelay`](configuration.md#turnrelay) requires a separate TURN server and a Retriever receiver on the VPS with a predefined target. |
| Access a service behind NAT from another device | The home node opens a [reverse SSH tunnel](ssh.md) to the VPS. The other device can reach the forwarded port over SSH to the VPS, so the port can stay bound to loopback. |

These setups do not create a shared IP network among clients. Port forwarding provides access to a specific service. [UDP](udp.md) has its own restrictions. For example, the VLESS → SSH chain above carries only TCP. In TUN mode, ordinary UDP uses only the first upstream of the selected route.

## What the Hub sees

The same chain can use the following management connections.

```text
PC       (Agent) ── HTTPS ──┐
Moscow   (Agent) ── HTTPS ──┼──► Hub
Helsinki (Agent) ── HTTPS ──┘
```

Arrows show who initiates each HTTPS request. An Agent can also reach the Hub through a configured upstream. If the Hub becomes unavailable, nodes continue to serve traffic. Seeing all three agents `online` confirms that reports arrived. It tells you nothing about whether the PC can reach `example.org` through the entire chain.

- **Monitoring.** The dashboard and Telegram show instance status, listener and upstream counters, errors and SSH sessions. The default role is `monitor`.
- **Telegram commands.** `diagnostics` adds Doctor and domain route checks. `control` adds SSH reconnection and listener toggles. `admin` adds trials of locally prepared profiles with confirmation and automatic rollback. Confirmed changes stay in memory until restart. The dashboard is read-only.
- **Scope.** Each agent receives a separate token manually. The node sets its own role. The Hub receives no YAML or keys, establishes no connections between agents and cannot trace an individual flow across nodes. If Moscow runs both Hub and Agent, the upstream Hub receives only Moscow’s own metrics.
- **Clients.** Android and iOS support only `monitor`. Desktop does not run an Agent in VPN mode.

## Proposal for managing routes through the Hub

**For discussion.** An administrator selects the PC, Moscow as a required hop and Helsinki as the exit. The Hub shows which connections exist, what needs to change and where a check failed.

1. **Network map.** Start by letting the administrator associate one instance’s upstream with another’s listener. Show configured links, check results and last report times separately. Several nodes can share a public address, so an IP match alone is insufficient.
2. **Path checks.** Test each leg, then test the full path from the PC to a known destination. If Moscow accepts VLESS but cannot open an SSH session to Helsinki, highlight that leg. Show when the last check ran so stale results are visible.
3. **Route changes.** Allow a primary path and a backup for each leg. Before applying changes, check for loops, protocol compatibility, agent permissions and routes that bypass a required node. Preview changes per instance. Start with locally prepared profiles so keys and passwords stay on the nodes.
4. **Trial and rollback.** Prepare the path from the exit back to the client while keeping the old route available until the new one passes an end-to-end check. Confirm the changes after that check. Each participant should be able to roll back locally if it loses contact with the Hub. Report partial changes per node.

A useful first step is **a network map and diagnostics without configuration changes**. In the example, the map should answer three questions. Which upstream did Moscow select? Can it reach Helsinki through that upstream? Did the PC complete the entire route? Automatic device discovery, key provisioning and a full mesh network each need separate design work.
