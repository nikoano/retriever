# Retriever 配置示例

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

每个场景均提供两种等效的配置方式。可以使用完整的 YAML 文件，也可以使用列出环境变量的 `.env` 文件。一个 Retriever 进程可以同时监听多个端口。

[examples/values.yaml](../values.yaml) **将所有设置汇总到一个文件中**，注释为俄文。默认配置在 `127.0.0.1:1080` 提供 SOCKS5，在 `127.0.0.1:3128` 提供 HTTP 代理，均使用直连出口。请先复制该文件，再删除所需配置块每行开头的 `#` 及其后的一个空格，保留其余缩进。为每个镜像源选择 `host`（单独的域名）或 `port`（同一域名下的其他端口）。启动前请替换示例地址，设置相应的环境变量并检查配置。

```sh
retriever check -c examples/values.yaml
retriever run -c examples/values.yaml
```

[代理](#代理) · [多端口](#多端口) · [DNS](#dns) · [SmartDNS](#smartdns) · [Telegram](#telegram) · [SSH 和 TCP 隧道](#ssh-和-tcp-隧道) · [TURN](#turn) · [镜像服务](#镜像服务) · [镜像缓存](#镜像缓存) · [环境变量](#环境变量)

## 快速开始

请在仓库根目录执行以下命令。两种示例均会在 `127.0.0.1:1080` 启动本地 SOCKS5 代理。请确认端口 1080 空闲，并清除之前运行时留下的 `RETR_CONFIG` 和其他 `RETR_*` 环境变量。

**使用配置文件**

```sh
retriever check -c examples/configs/socks.yaml
retriever run -c examples/configs/socks.yaml
```

**使用环境变量**

```sh
(
  set -ea
  . ./examples/configs/socks.env
  retriever check
  retriever run
)
```

Retriever 不会自动读取 `.env` 文件。`.` 命令会在当前 shell 中执行文件内容，请在执行前检查文件。`-a` 选项用于导出变量，圆括号将其作用范围限定在本次运行中。

在另一个终端中测试连接。

```sh
curl --proxy socks5h://127.0.0.1:1080 https://example.com/
```

要试用其他示例，请将文件名中的 `socks` 替换为相应的配置名称，并在启动 Retriever 前设置下表列出的环境变量。例如，[本地镜像服务](mirror-local.yaml)只需要一个密码。执行以下 Bash 命令时，终端会提示输入密码。

```bash
read -rs -p 'Mirror password: ' MIRROR_PASSWORD
export MIRROR_PASSWORD
retriever check -c examples/configs/mirror-local.yaml
retriever run -c examples/configs/mirror-local.yaml
```

在另一个终端中运行 `curl -fu reader http://127.0.0.1:8080/v2/` 测试镜像服务。出现提示时，请输入相同的密码。

在 Compose 中，请通过服务的 `env_file` 字段加载 `.env` 文件。`docker run --env-file` 对引号和变量替换的处理方式有所不同。请参阅 [Docker 和 Podman 命令](../../docs/zh-CN/deploy.md)及[上级目录中的部署清单](../)。

## 代理

除非另有说明，SOCKS5 和 HTTP 代理分别监听回环地址的 1080 和 3128 端口。名称中包含 `via` 的示例以最后一段标识上游类型。`proxy-tls`、`proxy-acme` 和 `proxy-site` 示例会加密客户端与 Retriever 之间的连接。

| 场景 | 配置 | 环境变量 |
|---|---|---|
| 本地 SOCKS5 代理监听端口 1080，直接连接目标 | [socks.yaml](socks.yaml) · [.env](socks.env) | — |
| 使用 DoH 的 SOCKS5，含额外的首选解析器和排除列表 | [proxy-dns.yaml](proxy-dns.yaml) · [.env](proxy-dns.env) | — |
| 本地 SOCKS5 代理监听端口 1080，支持 [UDP ASSOCIATE](../../docs/zh-CN/udp.md)，直接连接目标 | [socks-udp.yaml](socks-udp.yaml) · [.env](socks-udp.env) | — |
| 本地 HTTP 代理监听端口 3128，支持 CONNECT | [http.yaml](http.yaml) · [.env](http.env) | — |
| SOCKS5 和 HTTP 代理监听回环地址，使用用户名 `proxy` 和密码 | [proxy-auth.yaml](proxy-auth.yaml) · [.env](proxy-auth.env) | `PROXY_PASSWORD` |
| HTTPS 代理监听端口 8443，使用用户名 `proxy`，从 PEM 文件读取证书 | [proxy-tls.yaml](proxy-tls.yaml) · [.env](proxy-tls.env) | `PROXY_PASSWORD`, `TLS_CERT`, `TLS_KEY` |
| HTTPS 代理监听端口 443，使用用户名 `proxy`，自动申请证书 | [proxy-acme.yaml](proxy-acme.yaml) · [.env](proxy-acme.env) | `PROXY_PASSWORD`, `PROXY_DOMAIN` |
| [公开网站和 HTTPS 代理](../../docs/zh-CN/https.md)共用 443 端口，代理用户名为 `upstream`，自动申请证书 | [proxy-site.yaml](proxy-site.yaml) · [.env](proxy-site.env) | `PROXY_DOMAIN`, `UPSTREAM_PASSWORD`, `SITE_DIRECTORY` |
| HTTPS 代理监听 443 端口，使用内置网站 `ceramics`、用户名 `upstream` 和自动签发的证书 | [proxy-theme.yaml](proxy-theme.yaml) · [.env](proxy-theme.env) | `PROXY_DOMAIN`, `UPSTREAM_PASSWORD` |
| HTTP 代理监听端口 3128，通过端口 1081 上需要身份验证的 SOCKS5 代理出站 | [proxy-via-socks5.yaml](proxy-via-socks5.yaml) · [.env](proxy-via-socks5.env) | `UPSTREAM_PASSWORD` |
| SOCKS5 代理监听端口 1080，通过端口 3129 上的 HTTP CONNECT 代理出站 | [proxy-via-http.yaml](proxy-via-http.yaml) · [.env](proxy-via-http.env) | — |
| SOCKS5 代理监听端口 1080，通过需要身份验证的 HTTPS 代理出站 | [proxy-via-https.yaml](proxy-via-https.yaml) · [.env](proxy-via-https.env) | `UPSTREAM_ADDRESS`, `UPSTREAM_PASSWORD` |
| [基于 TLS 的 VLESS 服务器](../../docs/zh-CN/vless.md)监听 443 端口，自动申请证书 | [vless-server.yaml](vless-server.yaml) · [.env](vless-server.env) | `VLESS_DOMAIN`, `VLESS_UUID` |
| 本地 SOCKS5 监听 1080 端口，通过基于 TLS 的 VLESS 出站 | [vless-client.yaml](vless-client.yaml) · [.env](vless-client.env) | `UPSTREAM_ADDRESS`, `VLESS_UUID` |
| VLESS 服务器监听 443 端口，使用 TLS 和 Vision，自动申请证书 | [vless-vision-server.yaml](vless-vision-server.yaml) · [.env](vless-vision-server.env) | `VLESS_DOMAIN`, `VLESS_UUID` |
| 本地 SOCKS5 监听 1080 端口，通过使用 TLS 和 Vision 的 VLESS 出站 | [vless-vision-client.yaml](vless-vision-client.yaml) · [.env](vless-vision-client.env) | `UPSTREAM_ADDRESS`, `VLESS_UUID` |
| VLESS 服务器监听 443 端口，使用 REALITY | [vless-reality-server.yaml](vless-reality-server.yaml) · [.env](vless-reality-server.env) | `VLESS_UUID`, `REALITY_PRIVATE_KEY`, `REALITY_SHORT_ID`, `REALITY_SERVER_NAME`, `REALITY_TARGET` |
| 本地 SOCKS5 监听 1080 端口，通过使用 REALITY 的 VLESS 出站 | [vless-reality-client.yaml](vless-reality-client.yaml) · [.env](vless-reality-client.env) | `VLESS_UUID`, `REALITY_PUBLIC_KEY`, `REALITY_SHORT_ID`, `REALITY_SERVER_NAME`, `UPSTREAM_ADDRESS` |
| VLESS 服务器监听 443 端口，使用 REALITY 和 Vision | [vless-reality-vision-server.yaml](vless-reality-vision-server.yaml) · [.env](vless-reality-vision-server.env) | `VLESS_UUID`, `REALITY_PRIVATE_KEY`, `REALITY_SHORT_ID`, `REALITY_SERVER_NAME`, `REALITY_TARGET` |
| 本地 SOCKS5 监听 1080 端口，通过使用 REALITY 和 Vision 的 VLESS 出站 | [vless-reality-vision-client.yaml](vless-reality-vision-client.yaml) · [.env](vless-reality-vision-client.env) | `VLESS_UUID`, `REALITY_PUBLIC_KEY`, `REALITY_SHORT_ID`, `REALITY_SERVER_NAME`, `UPSTREAM_ADDRESS` |
| 两个本地监听端口，主上游为 SOCKS5 代理，备用上游为 HTTP 代理 | [proxy-failover.yaml](proxy-failover.yaml) · [.env](proxy-failover.env) | — |

## 多端口

| 场景 | 配置 | 环境变量 |
|---|---|---|
| 四个 SSH 服务器、五个本地 SOCKS5 端口、一个机器人和共享面板 | [multi-ssh.yaml](multi-ssh.yaml) · [.env](multi-ssh.env) | `SSH_HOST_DE`, `SSH_HOST_FI`, `SSH_HOST_NL`, `SSH_HOST_US`, `SSH_USER`, `SSH_KEY`, `SSH_KNOWN_HOSTS`, `TELEGRAM_TOKEN`, `TELEGRAM_ADMIN_ID` |
| 支持 UDP 的 SOCKS5、共用同一端口且需要密码的 SOCKS5 和 HTTP、HTTP、HTTPS、TCP 隧道、Prometheus 和面板 | [multi-mixed.yaml](multi-mixed.yaml) · [.env](multi-mixed.env) | `SSH_HOST`, `SSH_USER`, `SSH_KEY`, `SSH_KNOWN_HOSTS`, `PROXY_PASSWORD`, `TLS_CERT`, `TLS_KEY`, `TUNNEL_TARGET`, `DASHBOARD_PASSWORD` |
| [共用 TLS 端口](../../docs/zh-CN/configuration.md#共用-tls-端口) | [shared-sni.yaml](shared-sni.yaml) · [.env](shared-sni.env) | `TG_WEB_DOMAIN`, `TG_WEB_DOMAIN_2`, `TG_WEB_SECRET_1`, `TG_WEB_SECRET_2`, `PROXY_DOMAIN`, `PROXY_PASSWORD`, `MIRROR_DOMAIN`, `MIRROR_PASSWORD`, `SMART_DNS_DOMAIN`, `SMART_DNS_IP` |

`multi-ssh` 在 `127.0.0.1` 上监听 1081、1082、1083 和 1084 端口，分别使用 `de`、`fi`、`nl` 和 `us`。这些端口各自只有一个出口。如果 `de` 不可用，端口 1081 上的新连接将失败。端口 1085 按 `via: [de, fi, nl, us]` 指定的顺序尝试各个出口。引用同一 SSH 出口的监听器共享连接池。`SSH_KNOWN_HOSTS` 指定的文件需要包含四个服务器已核实的公钥。机器人使用独立的出口顺序 `[fi, de]`。可通过 `http://127.0.0.1:9091/stats` 免密访问面板。

在 `multi-mixed` 中，端口 1080 无需密码，可直连目标并支持 UDP。端口 1081 的 SOCKS5 和 HTTP 以及 8443 的 HTTPS 要求用户名 `proxy` 和密码 `PROXY_PASSWORD`。这两个入口与端口 3128 的 HTTP 以及从端口 15432 到 `TUNNEL_TARGET`（如 `db.example.org:5432`）的 TCP 隧道共用 `relay` SSH 连接池。只有 HTTPS 和端口 9091 的面板监听所有网络接口。面板接受任意用户名，密码为 `DASHBOARD_PASSWORD`。可在本机通过 `http://127.0.0.1:9090/metrics` 获取指标。

使用 `multi-mixed.env` 时，Retriever 在解析 `RETR_LISTENERS` 列表后才替换密码。使用 shell 时，请先导出 `PROXY_PASSWORD`。使用 Compose 时，需要将该变量显式传给容器。

```yaml
env_file:
  - ./examples/configs/multi-mixed.env
environment:
  - PROXY_PASSWORD
```

`shared-sni` 中的五个域名都指向同一 IP 地址。`tg-phone` 使用 `TG_WEB_DOMAIN` 和 `TG_WEB_SECRET_1`，`tg-laptop` 使用 `TG_WEB_DOMAIN_2` 和 `TG_WEB_SECRET_2`。两个入口分别使用不同的 [Telegram WEB 密钥](../../docs/zh-CN/configuration.md#telegram-web)。进程环境需要包含这两个密钥变量，使用 Compose 时通过 `environment` 传入。

HTTPS 代理的用户名为 `proxy`，镜像服务为 `reader`。DoH 和 SNI 的两个 `allow` 列表中的 `198.51.100.5` 均需改为客户端 IP。`SMART_DNS_IP` 为客户端可访问的服务器 IPv4 地址。DoT 已关闭。所有服务均使用直连出口。

## DNS

两个示例均提供 DNS 服务，保留原始地址。`dns-plain` 需要可用的 UDP 和 TCP 53 端口。在回环地址之外监听时，必须通过 `smartDns.access.allow` 或 `smartDns.plain.access.allow` 限制客户端地址。入站查询与[出站 DNS](../../docs/zh-CN/configuration.md#dns) 分开配置。

| 场景 | 配置 | 环境变量 |
|---|---|---|
| 在 `127.0.0.1:53` 上通过 UDP 和 TCP 提供未加密的 DNS 服务 | [dns-plain.yaml](dns-plain.yaml) · [.env](dns-plain.env) | — |
| DoT 使用 853 端口，DoH 使用 443 端口，自动申请证书，不启用 SNI 代理 | [dns-only.yaml](dns-only.yaml) · [.env](dns-only.env) | `SMART_DNS_DOMAIN` |

## SmartDNS

选择性代理的设置见 [Android 配置](../../docs/zh-CN/smart-dns.md)和[路由规则](../../docs/zh-CN/routing.md)。DNS 和 SNI 均无需密码。使用 `smart-dns-countries` 前，请将两个 `allow` 列表中的示例网段替换为实际客户端的地址。`direct.cidrs` 和 `direct.countries` 指的是目标地址。

| 场景 | 配置 | 环境变量 |
|---|---|---|
| DoT 使用 853 端口，DoH 和 SNI 共用 443 端口，自动申请证书，使用内置的 `openai` 和 `youtube` 配置 | [smart-dns.yaml](smart-dns.yaml) · [.env](smart-dns.env) | `SMART_DNS_DOMAIN`, `SMART_DNS_IP` |
| 通过 `proxy.sources` 中的完整 HTTPS URL 获取 itdoginfo 域名列表，每 6 小时更新一次，两种路由均有本地规则 | [smart-dns-lists.yaml](smart-dns-lists.yaml) · [.env](smart-dns-lists.env) | `SMART_DNS_DOMAIN`, `SMART_DNS_IP` |
| 默认使用代理，按国家或地区、内置配置和网段设置例外，分别限制 DNS 和 SNI 的客户端 | [smart-dns-countries.yaml](smart-dns-countries.yaml) · [.env](smart-dns-countries.env) | `SMART_DNS_DOMAIN`, `SMART_DNS_IP` |
| SmartDNS 与需要密码的 HTTPS 镜像服务共用 443 端口，分别使用不同的域名和证书 | [smart-dns-shared.yaml](smart-dns-shared.yaml) · [.env](smart-dns-shared.env) | `SMART_DNS_DOMAIN`, `SMART_DNS_IP`, `SMART_DNS_CERT`, `SMART_DNS_KEY`, `MIRROR_DOMAIN`, `MIRROR_PASSWORD`, `TLS_CERT`, `TLS_KEY` |

自动申请证书需要持久化且可写的 `./acme` 目录。`smart-dns-lists` 和 `smart-dns-countries` 还需要可写的 `./smartdns` 目录，以保存上一次有效的外部列表或 GeoIP 数据库。

## Telegram

[监控多个实例](../../docs/zh-CN/management.md)。只有 Hub 需要机器人，每个 Agent 使用独立令牌。

通过 [Telegram 管理 Retriever](../../docs/zh-CN/telegram.md) 时，请使用未启用 Webhook 的专用机器人。机器人只在私聊中回复管理员，无需入站端口。要将其添加到其他示例中，可复制 `telegram` 配置段或 `RETR_TELEGRAM__*` 环境变量。

可以通过向导中的按钮创建配置或导入 YAML。临时配置仅保存在内存中，恢复启动配置或重启进程后失效。机器人继续使用启动时的 `telegram` 配置和通信路径。导出完整的启动配置、临时配置或草稿 YAML 需要单独确认。发送到 Telegram 的文件包含所有密钥和密码。

| 场景 | 配置 | 环境变量 |
|---|---|---|
| [Telegram WEB 通过 SSH 出站，TCP 443 提供 TLS 和内置网站](../../docs/zh-CN/configuration.md#telegram-web) | [telegram-web.yaml](telegram-web.yaml) · [.env](telegram-web.env) | `TG_WEB_DOMAIN`, `TG_WEB_SECRET_1`, `TG_WEB_SECRET_2`, `SSH_HOST`, `SSH_USER`, `SSH_KEY`, `SSH_KNOWN_HOSTS` |
| 本地 SOCKS5 使用 1080 端口，Telegram 机器人通过指定的 `upstreams` 发送通知 | [telegram.yaml](telegram.yaml) · [.env](telegram.env) | `TELEGRAM_TOKEN`, `TELEGRAM_ADMIN_ID`, `INSTANCE_NAME`, `SERVER_IP` |
| HTTPS Hub、本地面板和一个机器人 | [management-hub.yaml](management-hub.yaml) · [.env](management-hub.env) | `TLS_CERT`, `TLS_KEY`, `DESKTOP_TOKEN`, `BRANCH_TOKEN`, `DASHBOARD_PASSWORD`, `TELEGRAM_TOKEN`, `TELEGRAM_ADMIN_ID` |
| 桌面端目录、外部镜像和两个局域网代理 | [management-catalog.yaml](management-catalog.yaml) · [.env](management-catalog.env) | `LAN_IP`, `TLS_CERT`, `TLS_KEY`, `MIRROR_URL`, `CATALOG_TOKEN`, `GUEST_TOKEN`, `PROXY_PASSWORD`, `UPSTREAM_ADDRESS`, `UPSTREAM_PASSWORD` |
| 本地 SOCKS5，直接上报 | [management-agent.yaml](management-agent.yaml) · [.env](management-agent.env) | `HUB_URL`, `DESKTOP_TOKEN` |
| 通过已有的 SSH 会话上报 | [management-agent-ssh.yaml](management-agent-ssh.yaml) · [.env](management-agent-ssh.env) | `HUB_URL`, `BRANCH_TOKEN`, `SSH_HOST`, `SSH_USER`, `SSH_KEY`, `SSH_KNOWN_HOSTS` |
| Agent 支持 Doctor 和路由检查 | [management-diagnostics.yaml](management-diagnostics.yaml) · [.env](management-diagnostics.env) | `HUB_URL`, `DESKTOP_TOKEN` |
| Agent 支持切换两个本地入口 | [management-control.yaml](management-control.yaml) · [.env](management-control.env) | `HUB_URL`, `DESKTOP_TOKEN` |
| Agent 使用本地试用配置，五分钟后自动回滚 | [management-admin.yaml](management-admin.yaml) · [.env](management-admin.env) | `HUB_URL`, `DESKTOP_TOKEN` |

## SSH 和 TCP 隧道

要连接两个 Retriever 实例，请使用 `server` 和 `client`。要连接现有的 OpenSSH 服务器，请使用 `ssh-openssh` 或 `mirror-via-ssh`。有关密钥生成和指纹验证的说明，请参阅 [SSH 指南](../../docs/zh-CN/ssh.md)。

| 场景 | 配置 | 环境变量 |
|---|---|---|
| Retriever SSH 服务端监听端口 2222，用户名为 `relay`，禁用反向转发 | [server.yaml](server.yaml) · [.env](server.env) | [SSH 服务端](#环境变量) |
| SSH 服务端监听端口 2222，用户名为 `relay`，从环境变量读取密钥 | [server-content.yaml](server-content.yaml) · [.env](server-content.env) | `SSH_HOST_KEY_CONTENT`, `SSH_AUTHORIZED_KEYS_CONTENT` |
| SSH 服务端仅允许在回环地址上进行反向转发 | [server-reverse.yaml](server-reverse.yaml) · [.env](server-reverse.env) | [SSH 服务端](#环境变量) |
| SSH 服务端允许客户端在服务器的外部网络接口上打开端口 | [server-gateway.yaml](server-gateway.yaml) · [.env](server-gateway.env) | [SSH 服务端](#环境变量) |
| SOCKS5 和 HTTP 代理通过端口 2222 上的标准 OpenSSH 服务器出站 | [ssh-openssh.yaml](ssh-openssh.yaml) · [.env](ssh-openssh.env) | [SSH 客户端](#环境变量) |
| 通过自有 HTTPS 中继连接 OpenSSH 的本地 mixed 代理 | [ssh-https-relay.yaml](ssh-https-relay.yaml) · [.env](ssh-https-relay.env) | [SSH 客户端](#环境变量), `HTTPS_RELAY_ADDRESS`, `HTTPS_RELAY_IP`, `HTTPS_RELAY_PASSWORD` |
| SOCKS5 代理通过端口 2222 上的 SSH 服务出站，指定受信任的服务器公钥 | [ssh-server-host-key.yaml](ssh-server-host-key.yaml) · [.env](ssh-server-host-key.env) | `SSH_HOST`, `SSH_USER`, `SSH_CLIENT_KEY`, `SSH_SERVER_HOST_KEY` |
| SOCKS5 代理通过端口 2222 上的 SSH 服务出站，从环境变量读取 `known_hosts` | [ssh-known-hosts-content.yaml](ssh-known-hosts-content.yaml) · [.env](ssh-known-hosts-content.env) | `SSH_HOST`, `SSH_USER`, `SSH_CLIENT_KEY`, `SSH_KNOWN_HOSTS_CONTENT` |
| SOCKS5 代理通过 Retriever 的 SSH 连接池出站，连接数为 1 到 8 | [ssh-pool.yaml](ssh-pool.yaml) · [.env](ssh-pool.env) | [SSH 客户端](#环境变量) |
| 从端口 15432 直接转发 TCP 流量到 `db.example.org:5432`。请替换示例目标地址 | [tunnel.yaml](tunnel.yaml) · [.env](tunnel.env) | — |
| 通过 SSH 建立两条 TCP 隧道，分别连接到服务器的 5432 和 6379 端口 | [ssh-tunnel.yaml](ssh-tunnel.yaml) · [.env](ssh-tunnel.env) | [SSH 客户端](#环境变量) |
| 从服务端的 127.0.0.1:18080 反向转发到客户端的 127.0.0.1:8080 | [ssh-reverse.yaml](ssh-reverse.yaml) · [.env](ssh-reverse.env) | [SSH 客户端](#环境变量) |
| 在服务端指定的地址和端口上进行反向转发 | [ssh-gateway.yaml](ssh-gateway.yaml) · [.env](ssh-gateway.env) | [SSH 客户端](#环境变量), `REVERSE_LISTEN` |
| SOCKS5、HTTP 代理和镜像服务共用 Retriever 的 SSH 连接池，空闲时可关闭全部连接 | [client.yaml](client.yaml) · [.env](client.env) | [SSH 客户端](#环境变量), `MIRROR_PASSWORD` |

`HTTPS_RELAY_ADDRESS` 是可信 HTTPS 代理的名称和端口，例如 `edge.example.org:443`。`HTTPS_RELAY_IP` 是其 IP。使用 `ssh-https-relay.env` 时，Retriever 在解析 `RETR_UPSTREAMS` 后才展开 `HTTPS_RELAY_PASSWORD`。请先导出此变量，或通过容器的 `environment` 传入。 [设置 httpsRelay](../../docs/zh-CN/configuration.md#httpsrelay).

### 通过环境变量传入 SSH 密钥

这三个示例以文本形式读取密钥内容，换行处需使用实际的换行符。请使用未设置口令的 OpenSSH 私钥，并优先通过密钥管理系统注入这些值。容器的环境变量和 `docker compose config` 的输出都可能包含密钥。

- 在客户端，`SSH_CLIENT_KEY` 保存客户端私钥。要连接 `server-content`，请将 `SSH_HOST` 设为不含端口的主机名，并设置 `SSH_USER=relay`。
- 对于 `ssh-server-host-key`，请将 `SSH_SERVER_HOST_KEY` 设为已经核实的服务器公钥。公钥应写在一行内（`ssh-ed25519 AAAA…`），省略主机名。此配置无需 `known_hosts` 文件。
- 对于 `ssh-known-hosts-content`，请将 `SSH_KNOWN_HOSTS_CONTENT` 设为已经核实的 `known_hosts` 文件内容。文件中应包含类似 `[ssh.example.org]:2222` 的条目。主机名必须与 `SSH_HOST` 一致。
- 在服务端，`SSH_HOST_KEY_CONTENT` 保存服务器私钥。请将允许登录的客户端公钥填入 `SSH_AUTHORIZED_KEYS_CONTENT`，每行一个。客户端和服务端应各自保管自己的私钥。

在客户端的 `.env` 文件中，`$` 前的反斜杠会将密钥替换推迟到 Retriever 启动时。例如，`\${SSH_CLIENT_KEY}` 传入 `RETR_UPSTREAMS` 后会变成 `${SSH_CLIENT_KEY}`。Retriever 会先解析列表，再替换密钥。使用 sh 或 Bash 时，请在启动 Retriever 前导出密钥变量。

在 Compose 中，仅设置 `env_file` 无法将 Retriever 解析这些占位符所需的宿主机变量传入容器。请在 `environment` 下列出两个密钥变量的名称。以下服务配置片段假定 Compose 文件位于仓库根目录。

```yaml
env_file:
  - ./examples/configs/ssh-server-host-key.env
environment:
  - SSH_CLIENT_KEY
  - SSH_SERVER_HOST_KEY
```

使用 `ssh-known-hosts-content.env` 时，请将 `SSH_SERVER_HOST_KEY` 替换为 `SSH_KNOWN_HOSTS_CONTENT`。在 `server-content.env` 中，shell 或 Compose 会直接给 `RETR_SERVER__HOST_KEY_CONTENT` 和 `RETR_SERVER__AUTHORIZED_KEYS_CONTENT` 赋值。请勿在 `environment` 中列出原始变量。如果已在 shell 中导出这些变量，则需在子 shell 中执行 `unset SSH_HOST_KEY_CONTENT SSH_AUTHORIZED_KEYS_CONTENT`。请在加载 `server-content.env` 之后、启动 Retriever 之前执行该命令。

## TURN

通过 [TURN 建立隧道](../../docs/zh-CN/configuration.md#turnrelay)需要一台允许向 VPS 转发数据的独立 TURN 服务器。请在 VPS 和客户端上分别运行一次 `retriever turn-keypair`。各自的私钥保留在本机。双方只需交换公钥，并通过可信渠道核对。

| 场景 | 配置 | 环境变量 |
|---|---|---|
| VPS 接收端，从 UDP 端口 56000 转发到本地服务 `127.0.0.1:51820` | [turn-server.yaml](turn-server.yaml) · [.env](turn-server.env) | `TURN_SERVER_PRIVATE_KEY`, `TURN_CLIENT_PUBLIC_KEY` |
| 客户端，从 `127.0.0.1:9000` 经 TURN 转发到接收端 | [turn-udp.yaml](turn-udp.yaml) · [.env](turn-udp.env) | `TURN_ADDRESS`, `TURN_USERNAME`, `TURN_PASSWORD`, `TURN_PEER`, `TURN_CLIENT_PRIVATE_KEY`, `TURN_SERVER_PUBLIC_KEY` |
| VPS 接收端通过 TCP 连接到 `127.0.0.1:2222` 上的 OpenSSH | [turn-server-tcp.yaml](turn-server-tcp.yaml) · [.env](turn-server-tcp.env) | `TURN_SERVER_PRIVATE_KEY`, `TURN_CLIENT_PUBLIC_KEY` |
| 本地 `mixed` 入口从 `127.0.0.1:7890` 经 TURN 连接 OpenSSH | [turn-ssh.yaml](turn-ssh.yaml) · [.env](turn-ssh.env) | [SSH 客户端](#环境变量), `TURN_ADDRESS`, `TURN_USERNAME`, `TURN_PASSWORD`, `TURN_PEER`, `TURN_CLIENT_PRIVATE_KEY`, `TURN_SERVER_PUBLIC_KEY` |
| 在本地检查 SSH 出口的邀请链接格式，不建立连接 | [turn-meeting.yaml](turn-meeting.yaml) · [.env](turn-meeting.env) | [SSH 客户端](#环境变量), `TURN_MEETING_LINK`, `TURN_PEER`, `TURN_CLIENT_PRIVATE_KEY`, `TURN_SERVER_PUBLIC_KEY` |

UDP 服务请配对使用 `turn-server` 和 `turn-udp`。OpenSSH 请配对使用 `turn-server-tcp` 和 `turn-ssh`。两个接收端示例都使用 UDP 端口 56000。要同时运行，请在 VPS 上设置不同的 `listen` 端口，并在客户端设置对应的 `TURN_PEER`。

使用 `turn-udp` 和 `turn-ssh` 时，将 `TURN_ADDRESS` 设为 TURN 服务器地址（如 `turn.example.org:3478`），并将 `TURN_USERNAME` 和 `TURN_PASSWORD` 设为 TURN 用户名和密码。`TURN_PEER` 填写接收端的公网 IP 和 UDP 端口，例如 `192.0.2.10:56000`。如果服务监听其他地址，请修改 VPS 上的 `target`。

[turn-meeting 示例](../../docs/zh-CN/configuration.md#turnrelaymeetinglink)仅用于通过 `retriever check` 进行本地验证。默认使用 `provider: vk`。如需使用 Yandex Telemost 的邀请链接，请改为 `provider: telemost`。通过 `TURN_MEETING_LINK` 传入自己的会议链接。当前版本无法通过邀请链接连接。

使用 `.env` 文件时，Retriever 会在解析 `RETR_LISTENERS` 或 `RETR_UPSTREAMS` 后展开 `TURN_*` 变量。请在启动前导出这些变量。使用 Compose 时，通过服务的 `environment` 传入相同的变量。在 `turn-ssh` 和 `turn-meeting` 中，`SSH_HOST` 必须与 `SSH_KNOWN_HOSTS` 中的记录匹配。TCP 连接的实际目标由 VPS 上的 `target` 指定。

## 镜像服务

所有镜像配置都支持内置软件源。Docker、Maven、npm、PyPI 等客户端通过[同一镜像服务上的不同端点](../../docs/zh-CN/sources.md)访问各自的软件源。除非另有说明，镜像服务监听 `127.0.0.1:8080`。请使用用户名 `reader` 并显式指定路径。

| 场景 | 配置 | 环境变量 |
|---|---|---|
| 本地镜像服务监听端口 8080，启用密码验证，直接连接软件源 | [mirror-local.yaml](mirror-local.yaml) · [.env](mirror-local.env) | `MIRROR_PASSWORD` |
| 本地镜像服务监听端口 8080，Prometheus 指标端点监听端口 9090，分别使用不同的密码 | [metrics.yaml](metrics.yaml) · [.env](metrics.env) | `MIRROR_PASSWORD`, `METRICS_PASSWORD` |
| 镜像服务运行在容器内或反向代理后，提供 Argo Helm 仓库和 Node.js 下载 | [mirror.yaml](mirror.yaml) · [.env](mirror.env) | `MIRROR_URL`, `MIRROR_PASSWORD` |
| 本地镜像服务仅绑定到 127.0.0.1，关闭身份验证 | [mirror-no-auth.yaml](mirror-no-auth.yaml) · [.env](mirror-no-auth.env) | — |
| HTTPS 镜像服务监听端口 8443，从文件读取证书和密钥 | [mirror-tls.yaml](mirror-tls.yaml) · [.env](mirror-tls.env) | `MIRROR_DOMAIN`, `MIRROR_PASSWORD`, `TLS_CERT`, `TLS_KEY` |
| 镜像服务监听端口 443，自动申请证书 | [mirror-acme.yaml](mirror-acme.yaml) · [.env](mirror-acme.env) | `MIRROR_DOMAIN`, `MIRROR_PASSWORD` |
| 镜像服务通过端口 1081 上的 SOCKS5 代理出站 | [mirror-via-socks5.yaml](mirror-via-socks5.yaml) · [.env](mirror-via-socks5.env) | `MIRROR_PASSWORD` |
| 镜像服务和 DNS over HTTPS 共用 1081 端口上的 SOCKS5 代理 | [mirror-doh.yaml](mirror-doh.yaml) · [.env](mirror-doh.env) | `MIRROR_PASSWORD` |
| 镜像服务通过端口 3129 上的 HTTP CONNECT 代理出站 | [mirror-via-http.yaml](mirror-via-http.yaml) · [.env](mirror-via-http.env) | `MIRROR_PASSWORD` |
| 镜像服务通过需要身份验证的 HTTPS 代理出站 | [mirror-via-https.yaml](mirror-via-https.yaml) · [.env](mirror-via-https.env) | `MIRROR_PASSWORD`, `UPSTREAM_ADDRESS`, `UPSTREAM_PASSWORD` |
| 镜像服务通过端口 2222 上的 OpenSSH 服务器出站，无需启动本地代理 | [mirror-via-ssh.yaml](mirror-via-ssh.yaml) · [.env](mirror-via-ssh.env) | [SSH 客户端](#环境变量), `MIRROR_PASSWORD` |
| 主上游为端口 2222 上的 SSH 服务，备用上游为端口 1081 上的 SOCKS5 代理 | [mirror-failover.yaml](mirror-failover.yaml) · [.env](mirror-failover.env) | [SSH 客户端](#环境变量), `MIRROR_PASSWORD` |

## 镜像缓存

以下示例中的本地镜像服务均将文件保存在 `./cache` 中。如果省略 `cache` 配置，Retriever 会以流式方式传输文件，不在本地存储。只设置生存时间（TTL）不会限制缓存大小，请预留足够的磁盘空间。

| 场景 | 配置 | 环境变量 |
|---|---|---|
| 缓存上限为 2 GiB，按最近最少使用（LRU）策略淘汰文件 | [mirror-cache-lru.yaml](mirror-cache-lru.yaml) · [.env](mirror-cache-lru.env) | `MIRROR_PASSWORD` |
| 最长保留 1 天，大小不限 | [mirror-cache-ttl.yaml](mirror-cache-ttl.yaml) · [.env](mirror-cache-ttl.env) | `MIRROR_PASSWORD` |
| 总大小上限为 2 GiB，最长保留 7 天 | [mirror-cache.yaml](mirror-cache.yaml) · [.env](mirror-cache.env) | `MIRROR_PASSWORD` |

## 环境变量

- **使用密钥文件的 SSH 客户端**。将 `SSH_HOST` 设为不含端口的主机名，`SSH_USER` 设为用户名，`SSH_KEY` 设为未设置口令的私钥文件路径，`SSH_KNOWN_HOSTS` 设为已核实的 known_hosts 文件路径。连接示例中的 Retriever 服务端时，需要设置 `SSH_USER=relay`，并在 known_hosts 中添加 `[host]:2222` 条目。OpenSSH 示例使用端口 2222。
- **使用密钥文件的 SSH 服务端**。将 `SSH_HOST_KEY` 设为服务器私钥文件的路径，`SSH_AUTHORIZED_KEYS` 设为列出已授权客户端公钥的文件路径。所有示例中的服务端均监听 `0.0.0.0:2222`。
- **反向隧道**。客户端的 `ssh-reverse` 与服务端的 `server-reverse` 配套使用。要允许从回环接口以外的网络访问端口，请使用 `ssh-gateway` 和 `server-gateway`。将 `REVERSE_LISTEN` 设为服务端的 IP 地址和端口。若设置为 `0.0.0.0:18080`，任何能连接该服务器端口的人都可以访问客户端的本地服务。
- **代理**。用户名为 `proxy` 的示例使用 `PROXY_PASSWORD` 中的密码。对于需要身份验证的上游代理，示例使用用户名 `upstream` 和 `UPSTREAM_PASSWORD` 中的密码。如果上游是 HTTPS 代理，请将 `UPSTREAM_ADDRESS` 设置为不含协议前缀的地址，例如 `proxy.example.org:443`。使用 `127.0.0.1:1081` 和 `127.0.0.1:3129` 的示例均假设相应端口已有代理在监听。
- **HTTPS 和网站**。`proxy-theme` 或 `proxy-site` 服务端与 `proxy-via-https` 客户端使用相同的 `UPSTREAM_PASSWORD`。客户端的 `UPSTREAM_ADDRESS` 包含 `PROXY_DOMAIN` 指定的域名和端口，例如 `proxy.example.org:443`。`proxy-theme` 使用内置网站 `ceramics`。`proxy-site` 的 `SITE_DIRECTORY` 应指向包含 `index.html` 的独立公开目录。在仓库根目录运行时可使用 `examples/site`。自定义目录适用于 Linux 和 macOS，Windows 请使用 `proxy-theme`。
- **VLESS**。选择前缀相同的 `-server` 和 `-client` 文件，两端共用一个随机生成的保密 `VLESS_UUID`。使用 TLS 时，`VLESS_DOMAIN` 指定不含端口的域名。客户端的 `UPSTREAM_ADDRESS` 指定服务器地址和端口。若 HTTPS 代理和 VLESS 使用同一 IP，则需要分配不同端口。
- **REALITY**。两组示例的服务端和客户端都需要配置相同的 `REALITY_SERVER_NAME` 和 `REALITY_SHORT_ID`。私钥 `REALITY_PRIVATE_KEY` 保留在服务端，客户端使用对应的公钥 `REALITY_PUBLIC_KEY`。在服务端按 `主机:端口` 格式设置 `REALITY_TARGET`。
- **镜像服务**。为 `MIRROR_PASSWORD` 设置专用密码。`mirror` 配置要求 `MIRROR_URL` 包含协议前缀，末尾不带斜杠。此配置在 `0.0.0.0:8080` 接收 HTTP 请求。请在宿主机上限制对该端口的访问，或将镜像服务部署在 HTTPS 反向代理后面。如果只需从本机访问，请使用 `mirror-local`。
- **监控指标**。`metrics` 示例使用用户名 `prometheus` 和 `METRICS_PASSWORD` 中的专用密码。可运行 `curl -fu prometheus http://127.0.0.1:9090/metrics` 检查端点。监听非回环地址时必须启用身份验证。
- **DNS 和 SmartDNS**。`SMART_DNS_DOMAIN` 为服务器主机名，不带协议或端口。启用代理时，`SMART_DNS_IP` 填写客户端可访问的 SNI 代理 IP 地址。在 `smart-dns-shared` 中，`SMART_DNS_CERT` 和 `SMART_DNS_KEY` 指向 SmartDNS 的 PEM 证书链和私钥文件，镜像服务则使用 `TLS_CERT` 和 `TLS_KEY`。`MIRROR_DOMAIN` 必须与 `SMART_DNS_DOMAIN` 不同。
- **Telegram**。`TELEGRAM_TOKEN` 存放机器人的私密令牌，`TELEGRAM_ADMIN_ID` 是 Telegram 用户的正整数 ID。示例中的 `INSTANCE_NAME` 和 `SERVER_IP` 用于在消息中标识服务器名称和 IP。
- **TLS**。将 `TLS_CERT` 和 `TLS_KEY` 设为相应的 PEM 文件路径。将 `MIRROR_DOMAIN` 和 `PROXY_DOMAIN` 设为不含协议前缀和端口的域名。使用 ACME 时，服务器必须允许外部客户端连接 TCP 端口 443，且 Retriever 进程必须对 `./acme` 有写入权限。测试证书签发时，请设置 `staging: true` 并使用单独的目录。详情请参阅 [TLS 设置](../../docs/zh-CN/configuration.md#镜像服务与-tls)。

请将完整的 `upstreams` 和 `tunnels` 列表分别赋给 `RETR_UPSTREAMS` 和 `RETR_TUNNELS`。在 `.env` 文件中，列表中的变量通常由 shell 或 Compose 展开。[SSH 密钥](#通过环境变量传入-ssh-密钥)、[TURN](#turn) 和部分密码由 Retriever 展开。如果其他值包含单引号或换行符，请改用同一示例的 YAML 文件。Retriever 会先解析 YAML 再展开变量。请勿将真实密码和密钥写入仓库。
