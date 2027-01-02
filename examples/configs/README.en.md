# Retriever configuration examples

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

Each scenario has a complete YAML file and an equivalent `.env` file. Choose either format. A single Retriever process can run multiple listeners.

[examples/values.yaml](../values.yaml) gathers **all settings in one file** with Russian comments. As supplied, it runs SOCKS5 on `127.0.0.1:1080` and HTTP on `127.0.0.1:3128`, both with direct access. To enable an optional block, copy the file and remove the leading `#` and the following space from each line of that block. Keep the remaining indentation. For a mirror source choose either `host` (a separate hostname) or `port` (same domain, different port). Replace example addresses, set the variables referenced by the block and check the file before starting.

```sh
retriever check -c examples/values.yaml
retriever run -c examples/values.yaml
```

[Proxies](#proxies) · [Multiple ports](#multiple-ports) · [DNS](#dns) · [SmartDNS](#smartdns) · [Telegram](#telegram) · [SSH and tunnels](#ssh-and-tcp-tunnels) · [TURN](#turn) · [Mirror](#mirror) · [Cache](#mirror-cache) · [Environment variables](#environment-variables)

## Quick start

Run the commands from the repository root. Both examples start a local SOCKS5 proxy on `127.0.0.1:1080`. Make sure port 1080 is free and clear any leftover `RETR_CONFIG` or other `RETR_*` variables from previous runs.

**Using a configuration file**

```sh
retriever check -c examples/configs/socks.yaml
retriever run -c examples/configs/socks.yaml
```

**Using environment variables**

```sh
(
  set -ea
  . ./examples/configs/socks.env
  retriever check
  retriever run
)
```

Retriever does not read `.env` files automatically. The `.` command executes the file in the shell, so review it first. The `-a` option exports the variables, and the parentheses keep them local to this run.

Test the connection from a second terminal.

```sh
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
```

To try another example, replace `socks` in the file name with the name of the configuration and set the variables listed in the tables below before starting Retriever. For example, the [local mirror](mirror-local.yaml) requires only a password. The following Bash commands prompt for it.

```bash
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
retriever check -c examples/configs/mirror-local.yaml
retriever run -c examples/configs/mirror-local.yaml
```

Test the mirror from a second terminal with `curl -fu reader http://127.0.0.1:8080/v2/`. Enter the same password when prompted.

In Compose, use the service’s `env_file` field to load the `.env` file. The `docker run --env-file` option handles quoting and substitution differently. See the [Docker and Podman commands](../../docs/en/deploy.md) and the [deployment manifests in the parent directory](../).

## Proxies

Unless otherwise specified, SOCKS5 and HTTP listen on loopback ports 1080 and 3128, respectively. In names containing `via`, the last component identifies the upstream. The `proxy-tls`, `proxy-acme` and `proxy-site` examples encrypt the connection from the client to Retriever.

| Scenario | Configuration | Environment variables |
|---|---|---|
| Local SOCKS5 on port 1080 with direct outbound connections | [socks.yaml](socks.yaml) · [.env](socks.env) | — |
| SOCKS5 with DoH, a preferred extra resolver and exclusions | [proxy-dns.yaml](proxy-dns.yaml) · [.env](proxy-dns.env) | — |
| Local SOCKS5 on port 1080 with [UDP ASSOCIATE](../../docs/en/udp.md) and direct outbound connections | [socks-udp.yaml](socks-udp.yaml) · [.env](socks-udp.env) | — |
| Local HTTP proxy with CONNECT on port 3128 | [http.yaml](http.yaml) · [.env](http.env) | — |
| SOCKS5 and HTTP on loopback with username `proxy` and a password | [proxy-auth.yaml](proxy-auth.yaml) · [.env](proxy-auth.env) | `PROXY_PASSWORD` |
| HTTPS proxy listening on port 8443 with username `proxy` and a certificate from a PEM file | [proxy-tls.yaml](proxy-tls.yaml) · [.env](proxy-tls.env) | `PROXY_PASSWORD`, `TLS_CERT`, `TLS_KEY` |
| HTTPS proxy on port 443 with username `proxy` and automatic certificate issuance | [proxy-acme.yaml](proxy-acme.yaml) · [.env](proxy-acme.env) | `PROXY_PASSWORD`, `PROXY_DOMAIN` |
| [Public website and HTTPS proxy](../../docs/en/https.md) on 443 with proxy username `upstream` and automatic certificates | [proxy-site.yaml](proxy-site.yaml) · [.env](proxy-site.env) | `PROXY_DOMAIN`, `UPSTREAM_PASSWORD`, `SITE_DIRECTORY` |
| HTTPS proxy on 443 with the built-in `ceramics` site, username `upstream` and automatic certificates | [proxy-theme.yaml](proxy-theme.yaml) · [.env](proxy-theme.env) | `PROXY_DOMAIN`, `UPSTREAM_PASSWORD` |
| HTTP on port 3128 through an authenticated SOCKS5 upstream on port 1081 | [proxy-via-socks5.yaml](proxy-via-socks5.yaml) · [.env](proxy-via-socks5.env) | `UPSTREAM_PASSWORD` |
| SOCKS5 on port 1080 through HTTP CONNECT on port 3129 | [proxy-via-http.yaml](proxy-via-http.yaml) · [.env](proxy-via-http.env) | — |
| SOCKS5 on port 1080 through an authenticated HTTPS proxy | [proxy-via-https.yaml](proxy-via-https.yaml) · [.env](proxy-via-https.env) | `UPSTREAM_ADDRESS`, `UPSTREAM_PASSWORD` |
| [VLESS over TLS server](../../docs/en/vless.md) on 443 with automatic certificates | [vless-server.yaml](vless-server.yaml) · [.env](vless-server.env) | `VLESS_DOMAIN`, `VLESS_UUID` |
| Local SOCKS5 on 1080 with a VLESS over TLS upstream | [vless-client.yaml](vless-client.yaml) · [.env](vless-client.env) | `UPSTREAM_ADDRESS`, `VLESS_UUID` |
| VLESS server on 443 with TLS, Vision and automatic certificates | [vless-vision-server.yaml](vless-vision-server.yaml) · [.env](vless-vision-server.env) | `VLESS_DOMAIN`, `VLESS_UUID` |
| Local SOCKS5 on 1080 through VLESS with TLS and Vision | [vless-vision-client.yaml](vless-vision-client.yaml) · [.env](vless-vision-client.env) | `UPSTREAM_ADDRESS`, `VLESS_UUID` |
| VLESS server on 443 with REALITY | [vless-reality-server.yaml](vless-reality-server.yaml) · [.env](vless-reality-server.env) | `VLESS_UUID`, `REALITY_PRIVATE_KEY`, `REALITY_SHORT_ID`, `REALITY_SERVER_NAME`, `REALITY_TARGET` |
| Local SOCKS5 on 1080 through VLESS with REALITY | [vless-reality-client.yaml](vless-reality-client.yaml) · [.env](vless-reality-client.env) | `VLESS_UUID`, `REALITY_PUBLIC_KEY`, `REALITY_SHORT_ID`, `REALITY_SERVER_NAME`, `UPSTREAM_ADDRESS` |
| VLESS server on 443 with REALITY and Vision | [vless-reality-vision-server.yaml](vless-reality-vision-server.yaml) · [.env](vless-reality-vision-server.env) | `VLESS_UUID`, `REALITY_PRIVATE_KEY`, `REALITY_SHORT_ID`, `REALITY_SERVER_NAME`, `REALITY_TARGET` |
| Local SOCKS5 on 1080 through VLESS with REALITY and Vision | [vless-reality-vision-client.yaml](vless-reality-vision-client.yaml) · [.env](vless-reality-vision-client.env) | `VLESS_UUID`, `REALITY_PUBLIC_KEY`, `REALITY_SHORT_ID`, `REALITY_SERVER_NAME`, `UPSTREAM_ADDRESS` |
| Two local listeners with a primary SOCKS5 upstream and an HTTP proxy as fallback | [proxy-failover.yaml](proxy-failover.yaml) · [.env](proxy-failover.env) | — |

## Multiple ports

| Scenario | Configuration | Environment variables |
|---|---|---|
| Four SSH servers, five local SOCKS5 ports, one bot and a shared dashboard | [multi-ssh.yaml](multi-ssh.yaml) · [.env](multi-ssh.env) | `SSH_HOST_DE`, `SSH_HOST_FI`, `SSH_HOST_NL`, `SSH_HOST_US`, `SSH_USER`, `SSH_KEY`, `SSH_KNOWN_HOSTS`, `TELEGRAM_TOKEN`, `TELEGRAM_ADMIN_ID` |
| SOCKS5 with UDP, authenticated SOCKS5 and HTTP on one port, HTTP, HTTPS, TCP tunnel, Prometheus and dashboard | [multi-mixed.yaml](multi-mixed.yaml) · [.env](multi-mixed.env) | `SSH_HOST`, `SSH_USER`, `SSH_KEY`, `SSH_KNOWN_HOSTS`, `PROXY_PASSWORD`, `TLS_CERT`, `TLS_KEY`, `TUNNEL_TARGET`, `DASHBOARD_PASSWORD` |
| [Shared TLS port](../../docs/en/configuration.md#shared-tls-port) | [shared-sni.yaml](shared-sni.yaml) · [.env](shared-sni.env) | `TG_WEB_DOMAIN`, `TG_WEB_DOMAIN_2`, `TG_WEB_SECRET_1`, `TG_WEB_SECRET_2`, `PROXY_DOMAIN`, `PROXY_PASSWORD`, `MIRROR_DOMAIN`, `MIRROR_PASSWORD`, `SMART_DNS_DOMAIN`, `SMART_DNS_IP` |

In `multi-ssh`, ports 1081, 1082, 1083 and 1084 on `127.0.0.1` use `de`, `fi`, `nl` and `us`, respectively. Each of these ports has a single route. If `de` goes down, new connections on 1081 fail. Port 1085 tries the upstreams in the order specified by `via: [de, fi, nl, us]`. Listeners that reference the same SSH upstream share its connection pool. The `SSH_KNOWN_HOSTS` file must contain the verified keys of all four servers. The bot uses its own upstream order `[fi, de]`. The dashboard is available without a password at `http://127.0.0.1:9091/stats`.

In `multi-mixed`, port 1080 allows anonymous connections and uses a direct upstream with UDP support. SOCKS5 and HTTP on shared port 1081 and HTTPS on 8443 require username `proxy` and password `PROXY_PASSWORD`. Both share the `relay` SSH pool with HTTP on 3128 and the TCP tunnel from 15432 to `TUNNEL_TARGET` (for example, `db.example.org:5432`). Only HTTPS and the dashboard on 9091 listen on all network interfaces. For the dashboard, enter any username and the password `DASHBOARD_PASSWORD`. Metrics are available locally at `http://127.0.0.1:9090/metrics`.

With `multi-mixed.env`, Retriever expands the password in `RETR_LISTENERS` after parsing the list. When using a shell, export `PROXY_PASSWORD` first. In Compose, pass the variable to the container explicitly.

```yaml
env_file:
  - ./examples/configs/multi-mixed.env
environment:
  - PROXY_PASSWORD
```

In `shared-sni`, five hostnames point to the same IP address. The `tg-phone` listener uses `TG_WEB_DOMAIN` and `TG_WEB_SECRET_1`. The `tg-laptop` listener uses `TG_WEB_DOMAIN_2` and `TG_WEB_SECRET_2`. Each listener needs its own [Telegram WEB secret](../../docs/en/configuration.md#telegram-web). Both secrets must be exported to the process environment and passed through `environment` in Compose.

The proxy username is `proxy` and the mirror username is `reader`. The client IP replaces `198.51.100.5` in both `allow` lists for DoH and SNI. `SMART_DNS_IP` is the server’s client-facing IPv4 address. DoT is disabled. All services use a direct upstream.

## DNS

Both examples answer DNS queries without rewriting addresses. For `dns-plain`, both UDP and TCP port 53 must be free. To listen outside loopback, restrict client addresses with `smartDns.access.allow` or `smartDns.plain.access.allow`. Incoming queries and [outbound DNS](../../docs/en/configuration.md#dns) are configured separately.

| Scenario | Configuration | Environment variables |
|---|---|---|
| Plain DNS over UDP and TCP on `127.0.0.1:53` | [dns-plain.yaml](dns-plain.yaml) · [.env](dns-plain.env) | — |
| DoT on 853 and DoH on 443 with automatic certificates and no SNI proxy | [dns-only.yaml](dns-only.yaml) · [.env](dns-only.env) | `SMART_DNS_DOMAIN` |

## SmartDNS

For selective proxying, see [Android setup](../../docs/en/smart-dns.md) and [routing rules](../../docs/en/routing.md). DNS and SNI do not require a password. Before using `smart-dns-countries`, replace the example networks in both `allow` lists with your clients’ addresses. The `direct.cidrs` and `direct.countries` fields refer to destinations.

| Scenario | Configuration | Environment variables |
|---|---|---|
| DoT on 853, DoH and SNI on 443, automatic certificates and built-in `openai` and `youtube` profiles | [smart-dns.yaml](smart-dns.yaml) · [.env](smart-dns.env) | `SMART_DNS_DOMAIN`, `SMART_DNS_IP` |
| The itdoginfo list from a full HTTPS URL in `proxy.sources`, refreshed every 6 hours, with local rules for both routes | [smart-dns-lists.yaml](smart-dns-lists.yaml) · [.env](smart-dns-lists.env) | `SMART_DNS_DOMAIN`, `SMART_DNS_IP` |
| Proxy by default with country, profile and network exceptions and separate client allowlists for DNS and SNI | [smart-dns-countries.yaml](smart-dns-countries.yaml) · [.env](smart-dns-countries.env) | `SMART_DNS_DOMAIN`, `SMART_DNS_IP` |
| SmartDNS and a password-protected HTTPS mirror share port 443 with distinct hostnames and certificates | [smart-dns-shared.yaml](smart-dns-shared.yaml) · [.env](smart-dns-shared.env) | `SMART_DNS_DOMAIN`, `SMART_DNS_IP`, `SMART_DNS_CERT`, `SMART_DNS_KEY`, `MIRROR_DOMAIN`, `MIRROR_PASSWORD`, `TLS_CERT`, `TLS_KEY` |

Automatic certificate issuance needs a persistent, writable `./acme` directory. Both `smart-dns-lists` and `smart-dns-countries` also need a writable `./smartdns` directory for the last valid external lists or GeoIP database.

## Telegram

[Monitor multiple instances](../../docs/en/management.md). Only the Hub needs a bot. Give each Agent a separate token.

Use a separate bot with no active webhook for [Telegram management](../../docs/en/telegram.md). The bot only replies to administrators in private chats and needs no incoming port. To add it to another example, copy the `telegram` section or the `RETR_TELEGRAM__*` variables.

The wizard can build a configuration with buttons or import YAML. Temporary settings stay in memory until you restore the original settings or restart the process. The bot keeps the startup `telegram` section and its transport. Exporting the complete YAML for the startup configuration, temporary settings or a draft requires separate confirmation. The file sent to Telegram contains all secrets.

| Scenario | Configuration | Environment variables |
|---|---|---|
| [Telegram WEB over SSH with TLS and a built-in site on TCP 443](../../docs/en/configuration.md#telegram-web) | [telegram-web.yaml](telegram-web.yaml) · [.env](telegram-web.env) | `TG_WEB_DOMAIN`, `TG_WEB_SECRET_1`, `TG_WEB_SECRET_2`, `SSH_HOST`, `SSH_USER`, `SSH_KEY`, `SSH_KNOWN_HOSTS` |
| Local SOCKS5 on 1080 and a Telegram bot with notifications via the configured `upstreams` | [telegram.yaml](telegram.yaml) · [.env](telegram.env) | `TELEGRAM_TOKEN`, `TELEGRAM_ADMIN_ID`, `INSTANCE_NAME`, `SERVER_IP` |
| HTTPS Hub, local dashboard and one bot | [management-hub.yaml](management-hub.yaml) · [.env](management-hub.env) | `TLS_CERT`, `TLS_KEY`, `DESKTOP_TOKEN`, `BRANCH_TOKEN`, `DASHBOARD_PASSWORD`, `TELEGRAM_TOKEN`, `TELEGRAM_ADMIN_ID` |
| Desktop catalog, external mirror and two LAN proxies | [management-catalog.yaml](management-catalog.yaml) · [.env](management-catalog.env) | `LAN_IP`, `TLS_CERT`, `TLS_KEY`, `MIRROR_URL`, `CATALOG_TOKEN`, `GUEST_TOKEN`, `PROXY_PASSWORD`, `UPSTREAM_ADDRESS`, `UPSTREAM_PASSWORD` |
| Local SOCKS5 with direct reporting | [management-agent.yaml](management-agent.yaml) · [.env](management-agent.env) | `HUB_URL`, `DESKTOP_TOKEN` |
| Reports over an existing SSH session | [management-agent-ssh.yaml](management-agent-ssh.yaml) · [.env](management-agent-ssh.env) | `HUB_URL`, `BRANCH_TOKEN`, `SSH_HOST`, `SSH_USER`, `SSH_KEY`, `SSH_KNOWN_HOSTS` |
| Agent with Doctor and route checks | [management-diagnostics.yaml](management-diagnostics.yaml) · [.env](management-diagnostics.env) | `HUB_URL`, `DESKTOP_TOKEN` |
| Agent with two switchable local listeners | [management-control.yaml](management-control.yaml) · [.env](management-control.env) | `HUB_URL`, `DESKTOP_TOKEN` |
| Agent with a local trial profile and a five-minute rollback timer | [management-admin.yaml](management-admin.yaml) · [.env](management-admin.env) | `HUB_URL`, `DESKTOP_TOKEN` |

## SSH and TCP tunnels

Use `server` and `client` to connect two Retriever instances. Use `ssh-openssh` or `mirror-via-ssh` with an existing OpenSSH server. The [SSH guide](../../docs/en/ssh.md) covers key generation and fingerprint verification.

| Scenario | Configuration | Environment variables |
|---|---|---|
| Retriever SSH server on port 2222 for user `relay` with reverse forwarding disabled | [server.yaml](server.yaml) · [.env](server.env) | [SSH server](#environment-variables) |
| SSH server on port 2222 for `relay` with keys from the environment | [server-content.yaml](server-content.yaml) · [.env](server-content.env) | `SSH_HOST_KEY_CONTENT`, `SSH_AUTHORIZED_KEYS_CONTENT` |
| SSH server that allows reverse forwarding only on loopback | [server-reverse.yaml](server-reverse.yaml) · [.env](server-reverse.env) | [SSH server](#environment-variables) |
| SSH server that allows clients to open a remote port on an external interface | [server-gateway.yaml](server-gateway.yaml) · [.env](server-gateway.env) | [SSH server](#environment-variables) |
| SOCKS5 and HTTP through a standard OpenSSH server on port 2222 | [ssh-openssh.yaml](ssh-openssh.yaml) · [.env](ssh-openssh.env) | [SSH client](#environment-variables) |
| Local mixed proxy to OpenSSH through your HTTPS relay | [ssh-https-relay.yaml](ssh-https-relay.yaml) · [.env](ssh-https-relay.env) | [SSH client](#environment-variables), `HTTPS_RELAY_ADDRESS`, `HTTPS_RELAY_IP`, `HTTPS_RELAY_PASSWORD` |
| SOCKS5 over SSH on port 2222 with a pinned server public key | [ssh-server-host-key.yaml](ssh-server-host-key.yaml) · [.env](ssh-server-host-key.env) | `SSH_HOST`, `SSH_USER`, `SSH_CLIENT_KEY`, `SSH_SERVER_HOST_KEY` |
| SOCKS5 over SSH on port 2222 with `known_hosts` from the environment | [ssh-known-hosts-content.yaml](ssh-known-hosts-content.yaml) · [.env](ssh-known-hosts-content.env) | `SSH_HOST`, `SSH_USER`, `SSH_CLIENT_KEY`, `SSH_KNOWN_HOSTS_CONTENT` |
| SOCKS5 through a Retriever pool of 1 to 8 SSH connections | [ssh-pool.yaml](ssh-pool.yaml) · [.env](ssh-pool.env) | [SSH client](#environment-variables) |
| Direct TCP forwarding from port 15432 to `db.example.org:5432`. Replace the example destination | [tunnel.yaml](tunnel.yaml) · [.env](tunnel.env) | — |
| Two TCP tunnels over SSH to ports 5432 and 6379 on the server | [ssh-tunnel.yaml](ssh-tunnel.yaml) · [.env](ssh-tunnel.env) | [SSH client](#environment-variables) |
| Reverse forwarding from 127.0.0.1:18080 on the server to 127.0.0.1:8080 on the client | [ssh-reverse.yaml](ssh-reverse.yaml) · [.env](ssh-reverse.env) | [SSH client](#environment-variables) |
| Reverse forwarding on a specific server address and port | [ssh-gateway.yaml](ssh-gateway.yaml) · [.env](ssh-gateway.env) | [SSH client](#environment-variables), `REVERSE_LISTEN` |
| SOCKS5, HTTP, and a mirror sharing a Retriever SSH pool. The pool can close all connections when idle | [client.yaml](client.yaml) · [.env](client.env) | [SSH client](#environment-variables), `MIRROR_PASSWORD` |

`HTTPS_RELAY_ADDRESS` is the trusted HTTPS proxy name and port, for example `edge.example.org:443`. `HTTPS_RELAY_IP` is its IP. With `ssh-https-relay.env`, Retriever expands `HTTPS_RELAY_PASSWORD` after parsing `RETR_UPSTREAMS`. Export it in advance or pass it in the container’s `environment`. [Settings httpsRelay](../../docs/en/configuration.md#httpsrelay).

### SSH keys from the environment

These three examples take key contents as text with actual line breaks. Use OpenSSH private keys without a passphrase. Prefer injecting these values from a secret manager. The container environment and the output of `docker compose config` may contain keys.

- On the client, `SSH_CLIENT_KEY` holds the client’s private key. To connect to `server-content`, set `SSH_HOST` to the hostname without a port and use `SSH_USER=relay`.
- For `ssh-server-host-key`, set `SSH_SERVER_HOST_KEY` to a single verified server public key line (`ssh-ed25519 AAAA…`) without a hostname. This option requires no `known_hosts` file.
- For `ssh-known-hosts-content`, set `SSH_KNOWN_HOSTS_CONTENT` to the contents of a verified `known_hosts` file with an entry such as `[ssh.example.org]:2222`. The hostname must match `SSH_HOST`.
- On the server, `SSH_HOST_KEY_CONTENT` holds the server’s private key. Set `SSH_AUTHORIZED_KEYS_CONTENT` to the authorized client public keys, one per line. Keep each private key on its own side of the connection.

In the client `.env` files, a backslash before `$` defers key substitution until Retriever starts. For example, `\${SSH_CLIENT_KEY}` reaches `RETR_UPSTREAMS` as `${SSH_CLIENT_KEY}`. Retriever substitutes the key after parsing the list. In sh and Bash, export the key variables before starting Retriever.

In Compose, `env_file` alone does not pass through the host variables that Retriever needs to resolve these placeholders. List both key variables by name under `environment`. This service fragment assumes the Compose file is in the repository root.

```yaml
env_file:
  - ./examples/configs/ssh-server-host-key.env
environment:
  - SSH_CLIENT_KEY
  - SSH_SERVER_HOST_KEY
```

For `ssh-known-hosts-content.env`, replace `SSH_SERVER_HOST_KEY` with `SSH_KNOWN_HOSTS_CONTENT`. In `server-content.env`, the shell or Compose assigns the values directly to `RETR_SERVER__HOST_KEY_CONTENT` and `RETR_SERVER__AUTHORIZED_KEYS_CONTENT`. Omit the source variables from `environment`. If they were exported in the shell, run `unset SSH_HOST_KEY_CONTENT SSH_AUTHORIZED_KEYS_CONTENT` in the subshell after sourcing `server-content.env` and before starting Retriever.

## TURN

A [tunnel through TURN](../../docs/en/configuration.md#turnrelay) requires a separate TURN server that allows traffic to your VPS. Run `retriever turn-keypair` once on the VPS and once on the client. Keep each private key on its own host. Exchange only the public keys and verify them over a trusted channel.

| Scenario | Configuration | Environment variables |
|---|---|---|
| VPS receiver, UDP port 56000 to the local service at `127.0.0.1:51820` | [turn-server.yaml](turn-server.yaml) · [.env](turn-server.env) | `TURN_SERVER_PRIVATE_KEY`, `TURN_CLIENT_PUBLIC_KEY` |
| Client, `127.0.0.1:9000` to the receiver via TURN | [turn-udp.yaml](turn-udp.yaml) · [.env](turn-udp.env) | `TURN_ADDRESS`, `TURN_USERNAME`, `TURN_PASSWORD`, `TURN_PEER`, `TURN_CLIENT_PRIVATE_KEY`, `TURN_SERVER_PUBLIC_KEY` |
| VPS receiver connecting to OpenSSH over TCP at `127.0.0.1:2222` | [turn-server-tcp.yaml](turn-server-tcp.yaml) · [.env](turn-server-tcp.env) | `TURN_SERVER_PRIVATE_KEY`, `TURN_CLIENT_PUBLIC_KEY` |
| Local `mixed` listener on `127.0.0.1:7890` to OpenSSH via TURN | [turn-ssh.yaml](turn-ssh.yaml) · [.env](turn-ssh.env) | [SSH client](#environment-variables), `TURN_ADDRESS`, `TURN_USERNAME`, `TURN_PASSWORD`, `TURN_PEER`, `TURN_CLIENT_PRIVATE_KEY`, `TURN_SERVER_PUBLIC_KEY` |
| Local invitation format check for an SSH upstream, no connection | [turn-meeting.yaml](turn-meeting.yaml) · [.env](turn-meeting.env) | [SSH client](#environment-variables), `TURN_MEETING_LINK`, `TURN_PEER`, `TURN_CLIENT_PRIVATE_KEY`, `TURN_SERVER_PUBLIC_KEY` |

Pair `turn-server` with `turn-udp` for a UDP service or `turn-server-tcp` with `turn-ssh` for OpenSSH. Both receiver examples use UDP port 56000. To run both at once, use different `listen` ports on the VPS and matching `TURN_PEER` values on the clients.

For `turn-udp` and `turn-ssh`, set `TURN_ADDRESS` to the TURN server address, for example `turn.example.org:3478`, and supply your TURN credentials in `TURN_USERNAME` and `TURN_PASSWORD`. Use the receiver's public IP and UDP port for `TURN_PEER`, for example `192.0.2.10:56000`. Change `target` on the VPS if your service listens elsewhere.

The [turn-meeting example](../../docs/en/configuration.md#turnrelaymeetinglink) is only for local validation with `retriever check`. It uses `provider: vk` by default. For Yandex Telemost, set `provider: telemost`. Supply your own meeting link through `TURN_MEETING_LINK`. This build cannot connect using an invitation.

In the `.env` files, Retriever expands `TURN_*` variables after parsing `RETR_LISTENERS` or `RETR_UPSTREAMS`. Export them before startup. In Compose, pass the same variables through the service's `environment`. In `turn-ssh` and `turn-meeting`, `SSH_HOST` must match an entry in `SSH_KNOWN_HOSTS`. The `target` on the VPS determines the TCP destination.

## Mirror

All mirror configurations support the built-in sources. Docker, Maven, npm, PyPI, and other clients use different [endpoints on the same mirror](../../docs/en/sources.md). Unless otherwise specified, the mirror listens on `127.0.0.1:8080`. Use the username `reader` with explicit paths.

| Scenario | Configuration | Environment variables |
|---|---|---|
| Local mirror on port 8080 with password authentication and direct outbound connections | [mirror-local.yaml](mirror-local.yaml) · [.env](mirror-local.env) | `MIRROR_PASSWORD` |
| Local mirror on port 8080 and Prometheus metrics on port 9090 with separate passwords | [metrics.yaml](metrics.yaml) · [.env](metrics.env) | `MIRROR_PASSWORD`, `METRICS_PASSWORD` |
| Mirror in a container or behind a reverse proxy with the Argo Helm repository and Node.js downloads | [mirror.yaml](mirror.yaml) · [.env](mirror.env) | `MIRROR_URL`, `MIRROR_PASSWORD` |
| Local mirror without authentication, bound only to 127.0.0.1 | [mirror-no-auth.yaml](mirror-no-auth.yaml) · [.env](mirror-no-auth.env) | — |
| HTTPS mirror on port 8443 with a certificate and key loaded from files | [mirror-tls.yaml](mirror-tls.yaml) · [.env](mirror-tls.env) | `MIRROR_DOMAIN`, `MIRROR_PASSWORD`, `TLS_CERT`, `TLS_KEY` |
| Mirror on port 443 with automatic certificate issuance | [mirror-acme.yaml](mirror-acme.yaml) · [.env](mirror-acme.env) | `MIRROR_DOMAIN`, `MIRROR_PASSWORD` |
| Mirror through SOCKS5 on port 1081 | [mirror-via-socks5.yaml](mirror-via-socks5.yaml) · [.env](mirror-via-socks5.env) | `MIRROR_PASSWORD` |
| Mirror and DNS over HTTPS through the same SOCKS5 proxy on port 1081 | [mirror-doh.yaml](mirror-doh.yaml) · [.env](mirror-doh.env) | `MIRROR_PASSWORD` |
| Mirror through HTTP CONNECT on port 3129 | [mirror-via-http.yaml](mirror-via-http.yaml) · [.env](mirror-via-http.env) | `MIRROR_PASSWORD` |
| Mirror through an authenticated HTTPS proxy | [mirror-via-https.yaml](mirror-via-https.yaml) · [.env](mirror-via-https.env) | `MIRROR_PASSWORD`, `UPSTREAM_ADDRESS`, `UPSTREAM_PASSWORD` |
| Mirror through OpenSSH on port 2222 without a local proxy | [mirror-via-ssh.yaml](mirror-via-ssh.yaml) · [.env](mirror-via-ssh.env) | [SSH client](#environment-variables), `MIRROR_PASSWORD` |
| Primary SSH upstream on port 2222 with SOCKS5 on port 1081 as fallback | [mirror-failover.yaml](mirror-failover.yaml) · [.env](mirror-failover.env) | [SSH client](#environment-variables), `MIRROR_PASSWORD` |

## Mirror cache

In each example, the local mirror stores files in `./cache`. Without a `cache` section, Retriever streams files without storing them. A TTL alone leaves the cache size unlimited, so allow enough free disk space.

| Scenario | Configuration | Environment variables |
|---|---|---|
| LRU eviction at 2 GiB | [mirror-cache-lru.yaml](mirror-cache-lru.yaml) · [.env](mirror-cache-lru.env) | `MIRROR_PASSWORD` |
| Retention for up to one day with no size limit | [mirror-cache-ttl.yaml](mirror-cache-ttl.yaml) · [.env](mirror-cache-ttl.env) | `MIRROR_PASSWORD` |
| Total limit of 2 GiB and retention for up to 7 days | [mirror-cache.yaml](mirror-cache.yaml) · [.env](mirror-cache.env) | `MIRROR_PASSWORD` |

## Environment variables

- **SSH client with key files.** Set `SSH_HOST` to the hostname without a port, `SSH_USER` to the username, `SSH_KEY` to the path to a private key without a passphrase, and `SSH_KNOWN_HOSTS` to the path to a verified known_hosts file. The Retriever server examples require `SSH_USER=relay` and a `[host]:2222` entry in known_hosts. The OpenSSH examples use port 2222.
- **SSH server with key files.** Set `SSH_HOST_KEY` to the path to the server’s private key and `SSH_AUTHORIZED_KEYS` to the file listing authorized client public keys. The server listens on `0.0.0.0:2222` in all examples.
- **Reverse tunnel.** Pair `ssh-reverse` on the client with `server-reverse` on the server. To expose a port beyond loopback, use `ssh-gateway` and `server-gateway`. Set `REVERSE_LISTEN` to the IP address and port on the server. With `0.0.0.0:18080`, anyone who can reach that server port can access the client’s local service.
- **Proxy.** Examples with username `proxy` use the password in `PROXY_PASSWORD`. For an authenticated upstream proxy, the examples use the username `upstream` and the password in `UPSTREAM_PASSWORD`. For an HTTPS proxy, set `UPSTREAM_ADDRESS` to an address without a scheme, such as `proxy.example.org:443`. Examples that use `127.0.0.1:1081` and `127.0.0.1:3129` assume proxies are already listening on those ports.
- **HTTPS and website.** Use the same `UPSTREAM_PASSWORD` for the `proxy-theme` or `proxy-site` server and the `proxy-via-https` client. On the client, set `UPSTREAM_ADDRESS` to the name from `PROXY_DOMAIN` and a port, such as `proxy.example.org:443`. The `proxy-theme` example selects the built-in `ceramics` site. For `proxy-site`, set `SITE_DIRECTORY` to a dedicated public directory with an `index.html` file. From the repository root, you can use `examples/site`. On Windows, use `proxy-theme`. Custom directories are supported on Linux and macOS.
- **VLESS.** Choose the `-server` and `-client` files with the same prefix. Use one randomly generated secret `VLESS_UUID` on both hosts. For TLS, set `VLESS_DOMAIN` to the domain without a port. Set `UPSTREAM_ADDRESS` to the server address and port on the client. The HTTPS proxy and VLESS need separate ports if they share an IP address.
- **REALITY.** In both pairs of examples, use matching values for `REALITY_SERVER_NAME` and `REALITY_SHORT_ID` on both hosts. Keep `REALITY_PRIVATE_KEY` on the server. Use the corresponding `REALITY_PUBLIC_KEY` on the client. Set `REALITY_TARGET` on the server in `host:port` format.
- **Mirror.** Set `MIRROR_PASSWORD` to a dedicated password. The `mirror` configuration requires a `MIRROR_URL` with a scheme and no trailing slash. This configuration accepts HTTP requests on `0.0.0.0:8080`. Restrict access to the port on the host or put the mirror behind an HTTPS reverse proxy. Use `mirror-local` for access from the same machine.
- **Metrics.** The `metrics` example uses the username `prometheus` and a dedicated password in `METRICS_PASSWORD`. Run `curl -fu prometheus http://127.0.0.1:9090/metrics` to check the endpoint. Authentication is mandatory outside loopback.
- **DNS and SmartDNS.** Set `SMART_DNS_DOMAIN` to the server hostname without a scheme or port. For proxying, `SMART_DNS_IP` is the SNI proxy address clients can reach. In `smart-dns-shared`, set `SMART_DNS_CERT` and `SMART_DNS_KEY` to the PEM certificate chain and key paths for SmartDNS. Use `TLS_CERT` and `TLS_KEY` for the mirror. `MIRROR_DOMAIN` must differ from `SMART_DNS_DOMAIN`.
- **Telegram.** Set `TELEGRAM_TOKEN` to the secret bot token and `TELEGRAM_ADMIN_ID` to a positive numeric Telegram user ID. In this example `INSTANCE_NAME` and `SERVER_IP` identify the server by name and IP in messages.
- **TLS.** Set `TLS_CERT` and `TLS_KEY` to the paths to the PEM files. Set `MIRROR_DOMAIN` and `PROXY_DOMAIN` to domain names without a scheme or port. For ACME, the server must accept external connections on TCP port 443 and the Retriever process must have write access to `./acme`. To test certificate issuance, use `staging: true` and a separate directory. See [TLS settings](../../docs/en/configuration.md#mirror-and-tls) for details.

Set the complete `upstreams` and `tunnels` lists in `RETR_UPSTREAMS` and `RETR_TUNNELS`, respectively. In `.env` files, the shell or Compose expands variables inside the lists. Retriever handles expansion for [SSH keys](#ssh-keys-from-the-environment), [TURN](#turn) and some passwords. For other values containing a single quote or newline, use the YAML file for the same example. Retriever expands variables after parsing the YAML. Keep real passwords and keys out of the repository.
