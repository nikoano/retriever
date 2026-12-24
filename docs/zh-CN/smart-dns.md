# Android 上的 SmartDNS

[English](../en/smart-dns.md) · [Русский](../smart-dns.md) · [简体中文](smart-dns.md)

Retriever 可单独提供 DNS 解析服务，也可以通过 SmartDNS 选择性地代理 HTTPS。路由规则可按目标域名、网段和国家或地区匹配。对于选中的网站，手机会收到 Retriever 服务器的 IP 地址。Retriever 在 TCP 443 端口上从 TLS ClientHello 中读取网站名称（SNI），检查路由后转发连接。客户端与网站之间的 HTTPS 始终保持加密。手机直接连接其他网站。

**DNS 和 SNI 无需密码。** 默认情况下，能连接到 DoT、DoH 和 SNI 端口的客户端均可使用相应服务。即使客户端使用其他 DNS 解析器，也能通过 SNI 代理访问网站。私有部署应分别限制 DNS 和 SNI 的访问。镜像服务的密码不适用于这些服务。

## 在一台 VPS 上快速部署

1. 用自己管理的主机名替换 `dns.example.com`，并添加指向 VPS 的公共 A 记录。仅当 IPv6 入站连接可用时才添加 AAAA 记录。配置手机前应确保该主机名可以解析。
2. 确保 TCP 443 和 853 的入站连接可到达 Retriever。进程需要绑定这两个端口的权限，以及持久化目录 `./acme` 的写入权限。无需对外开放 53 端口。
3. 将以下内容保存为 `smart-dns.yaml`，替换主机名和示例地址 `203.0.113.10`。`publicIp` 应填写客户端能用来访问 SNI 代理的地址，使用 NAT 端口转发时也应如此。

```yaml
smartDns:
  domain: dns.example.com
  publicIp: 203.0.113.10
  tls:
    mode: auto
    directory: ./acme
  rules:
    proxy:
      profiles: [openai, youtube]
upstreams:
  - type: direct
```

```sh
retriever check --config smart-dns.yaml
retriever run --config smart-dns.yaml
```

`check` 检查配置和本地文件。执行 `run` 启动服务后，请等待证书签发。使用环境变量的示例见 [YAML](../../examples/configs/smart-dns.yaml) 和 [.env](../../examples/configs/smart-dns.env)。示例中的地址和主机名分别由 `SMART_DNS_IP` 和 `SMART_DNS_DOMAIN` 指定。

## 连接手机

在 [Android 设置](https://support.google.com/android/answer/9654714)中打开「私人 DNS」，选择「私人 DNS 提供商主机名」，仅输入 `dns.example.com`，不要填写协议、端口或路径。此配置使用 TCP 853 上的 DNS over TLS（DoT）。如果主机名或证书验证失败，或者 853 端口不可达，系统 DNS 查询可能无法正常工作。可选择「自动」恢复原有行为。

替换主机名后，可从另一台机器使用 `kdig` 发起两次查询。

```sh
kdig @dns.example.com -p 853 +tls-ca +tls-hostname=dns.example.com chatgpt.com A
kdig @dns.example.com -p 853 +tls-ca +tls-hostname=dns.example.com example.org A
```

第一次应返回 `publicIp`，第二次应返回 `example.org` 的正常地址。客户端缓存可能导致规则更改延迟生效。

### iPhone 和 iPad

从两种[加密 DNS](https://support.apple.com/guide/deployment/dns-settings-payload-settings-dep86469ba99/web) 描述文件中选择一种。CLI 从 SmartDNS 配置中读取域名和端口。请先设置上例中的环境变量。

```sh
retriever generate-mobileconfig -c examples/configs/smart-dns.yaml > doh.mobileconfig
retriever generate-mobileconfig -c examples/configs/smart-dns.yaml --dot > dot.mobileconfig
```

将文件传到设备，核对服务器并在设置中安装描述文件。文件未签名，适用于所有域名，不含服务器密钥。DoH 使用 `/dns-query`，DoT 需要端口 853。对应服务停用时命令会报错。移除描述文件即可恢复原来的 DNS 设置。

## 端口与证书

- `smartDns.sni.listen` 默认为 `0.0.0.0:443`。对选中的域名，Retriever 根据 `publicIp` 的地址类型返回 A 或 AAAA 记录。若要同时提供两种地址，请在 IPv4 地址之外配置 `publicIpv6`。两个地址都应接受发往 TCP 443 的连接。未配置的地址类型会收到空应答。TTL 为 60 秒。
- 配置 TLS 后，DoT 默认使用 `smartDns.sni.listen` 的 IP 地址和 TCP 853 端口。`smartDns.doh.listen` 默认与 `smartDns.sni.listen` 相同。DNS over HTTPS（DoH）客户端可使用 `https://dns.example.com/dns-query`。GET 和 POST 均使用 `application/dns-message` 格式。可通过 `enabled: false` 禁用单个监听器。`dot`、`doh` 和 `plain` 中至少需要启用一项。
- 设置 `tls.mode: auto` 时，Retriever 使用 `smartDns.domain` 申请和续订 Let’s Encrypt 证书。[TLS-ALPN-01](https://letsencrypt.org/docs/challenge-types/) 验证要求 TCP 443 连接到达 Retriever 的 SNI 监听端口，中间服务器不能终止 TLS。状态保存在 `tls.directory` 中。使用 `manual` 模式时，`tls.cert` 和 `tls.key` 应分别指向包含完整证书链和私钥的 PEM 文件。设备必须信任该主机名对应的证书。
- 与镜像服务共用端口时，请将 `mirror.listen` 和 `smartDns.sni.listen` 设为同一地址，在 `mirror.publicUrl` 中使用 HTTPS，并配置不同的主机名。Retriever 根据 SNI 将连接分配给自身的 DoH 服务、HTTPS 镜像服务或转发代理。手动配置 TLS 的示例见 [YAML](../../examples/configs/smart-dns-shared.yaml) 和 [.env](../../examples/configs/smart-dns-shared.env)。
- 共用端口时，`smartDns.domain` 不能与 `mirror.publicUrl` 的主机名或[镜像源](sources.md)中的任何附加 `host` 相同。Retriever 将这些镜像域名的请求交给镜像服务处理。`smartDns.access` 和 `smartDns.sni.access` 都不限制镜像服务的访问。

## 仅提供 DNS 解析

省略 `smartDns.rules` 时，Retriever 返回正常的 DNS 应答。此时 `publicIp` 可省略，SNI 转发关闭。使用自动证书时，即使关闭 DoH，也需要保留 ACME 验证端口。自动 TLS 的 DoT 和 DoH 示例见 [YAML](../../examples/configs/dns-only.yaml) · [.env](../../examples/configs/dns-only.env)。

添加 `plain` 即可启用未经加密的 UDP 和 TCP DNS。两种协议共用同一个监听地址，默认为 `127.0.0.1:53`。以下配置可以启动本地解析器。未设置 TLS 时，DoT 和 DoH 默认关闭，且无需服务器域名。

```yaml
smartDns:
  plain:
    listen: 127.0.0.1:53
upstreams:
  - type: direct
```

[YAML](../../examples/configs/dns-plain.yaml) · [.env](../../examples/configs/dns-plain.env)

## 客户端 IP 访问控制

Retriever 检查直接连接的客户端 IP。若前方有负载均衡器，看到的就是负载均衡器的地址。HTTP 请求头不参与判断。列表中的每项可以是单个 IP 或 CIDR 网段。指定 `allow` 后，仅允许列出的地址，`allow: []` 禁止所有地址。省略 `allow` 时默认允许所有地址。`deny` 始终优先。

可将下面的片段合并到 VPS 配置中。`smartDns.access` 适用于所有入站 DNS 查询。`plain.access` 可进一步限制明文 DNS。在回环地址之外启用 `plain` 时，至少要在其中一层设置限定范围的 `allow` 列表。`sni.access` 单独控制对 SNI 代理的访问。

在 Windows 上，`smartDns.plain.listen` 需要使用回环地址或指定网络接口的 IP。请将下例中的 `0.0.0.0:53` 改为该接口的地址并保留端口 53。Windows 下此处也不支持 `[::]:53`。

```yaml
smartDns:
  access:
    allow: [192.168.1.0/24, 198.51.100.5]
    deny: [192.168.1.20]
  plain:
    listen: 0.0.0.0:53
    access:
      allow: [192.168.1.0/24]
  sni:
    access:
      allow: [198.51.100.5]
```

在此示例中，除 `192.168.1.20` 外，局域网内的客户端都可以使用明文 DNS。`198.51.100.5` 可以使用 DoT、DoH 和 SNI 代理。要访问选中的网站，设备需要同时有权使用 DNS 和 SNI。共用端口上的 ACME 验证和 HTTPS 镜像服务仍可正常工作。

## 规则与更新

选择性代理需要非空的 `smartDns.rules` 和 `publicIp` 地址。`proxy` 和 `direct` 两个分组均支持预设列表、域名、文件、远程列表 URL、CIDR 网段和 GeoIP 国家或地区代码。解析器自身的域名始终返回正常的 DNS 应答。设置 `default: proxy` 时尤其需要限制 SNI 访问。有关优先级、列表更新及 GeoIP 设置，请参阅[路由规则](routing.md)。

- 域名列表见 [YAML](../../examples/configs/smart-dns-lists.yaml) · [.env](../../examples/configs/smart-dns-lists.env)
- GeoIP 示例见 [YAML](../../examples/configs/smart-dns-countries.yaml) · [.env](../../examples/configs/smart-dns-countries.env)

## DNS 与出站连接

在[通用 DNS 设置](configuration.md)中，`auto` 和 `doh` 模式均使用 DoH 处理常规 SmartDNS 查询和查找网站的真实 IP。在 `system` 模式下，Retriever 会将客户端查询转发到系统的 DNS 服务器，最多使用前三个地址。Linux 和 macOS 从 `/etc/resolv.conf` 读取服务器地址，Windows 从活动网络适配器的设置中读取。网站域名由系统解析。请避免本地解析器将查询再次发回 SmartDNS。

SNI 代理通过选定的出口重新解析网站域名，验证 IP 是否为公网地址，并拒绝连接自身的地址。若要经其他服务器转发，可将 `upstreams` 中的 `direct` 替换为 [SSH](ssh.md) 或受支持的代理。SSH 服务器或代理自身的主机名必须能在本地解析。

SmartDNS 同时处理最多 128 个需要上游解析的客户端查询。按 CIDR 或 GeoIP 选择路由时，每个查询可能并行发出 A 和 AAAA 请求，最多产生 256 个并发上游请求。过载时向客户端返回 `SERVFAIL`。每个出口最多缓存 128 条不超过 4 KiB 的有效 DoH 应答。缓存时间取 DNS 记录的 TTL 与 5 分钟中的较短值。

## 限制

此模式处理 TCP 443 上带有可见 SNI 的 TLS 连接。网络提供商可能看到该主机名。ECH 也可能使 Retriever 无法读取所需的 SNI。对于选中的域名，HTTPS/SVCB 查询返回空应答。不转发 UDP 443、QUIC 或 HTTP/3 流量。使用自带 DNS、已缓存地址或直接连接 IP 的应用可能绕过规则。修改 A 和 AAAA 记录也会影响同一主机名上的其他端口，因此某些服务可能需要配置例外。
