# SmartDNS 路由

[English](../en/routing.md) · [Русский](../routing.md) · [简体中文](routing.md)

在 [SmartDNS](smart-dns.md) 中，`direct` 返回正常的 DNS 应答，客户端自行连接网站。选择 `proxy` 时，客户端收到 Retriever 的地址，SNI 代理随后通过 `upstreams` 中配置的出口转发连接。即使出口使用 `type: direct`，由 `proxy` 选中的流量仍会经过 Retriever 服务器。

## 路由选择示例

在已有的 SmartDNS 配置中替换 `rules` 部分即可。启用代理需要设置 `smartDns.publicIp`。

```yaml
smartDns:
  rules:
    default: direct
    direct:
      domains: [docs.example.org, github.com]
      cidrs: [192.0.2.128/25]
    proxy:
      profiles: [development]
      domains: [example.org, api.docs.example.org]
      cidrs: [192.0.2.0/24]
```

`example.org` 及其子域名使用代理。例外规则使 `docs.example.org` 及其子域名获得正常应答。`api.docs.example.org` 则有更具体的 `proxy` 规则。`development` 配置覆盖多种服务，但针对 `github.com` 的显式规则优先级更高。

省略 `rules` 将关闭 SNI 代理。该配置段不能为空。默认使用 `default: direct`。设置 `default: proxy` 时，至少需要一条有效的 `direct` 规则，其他符合条件的网站都可通过代理访问。启用此模式前，建议通过 `smartDns.sni.access.allow` 限制客户端访问。路由规则中的 `cidrs` 表示目标地址，客户端访问权限单独配置。

## 匹配优先级

`direct` 和 `proxy` 都支持 `domains`、`profiles`、`files`、`sources`、`cidrs` 和 `countries`。YAML 中的排列顺序不影响优先级。

1. 选择最具体的域名规则。对于 `a.b.example`，依次匹配 `a.b.example`、`*.b.example` 和 `b.example`。普通域名匹配域名本身及所有子域名，以 `*.` 开头的规则仅匹配任意深度的子域名。匹配时忽略大小写和末尾的点。支持国际化域名（IDN）。不允许独立的星号、顶级域名或覆盖整个顶级域的通配符。
2. 若域名未匹配，对每个 IP 选择前缀最长的网络。支持 IPv4 和 IPv6。单个 IP 等价于 `/32` 或 `/128`。例如 `192.0.2.128/25` 优先于 `192.0.2.0/24`。
3. 如果没有匹配的网络，则通过 GeoIP 判断目标地址所在的国家或地区。若无法确定或没有规则匹配，则采用 `default`。

对于相同的条目，`domains` 和 `cidrs` 优先级最高，其次是 `files`，最后是 `profiles` 和 `sources`。优先级相同时选择 `direct`，相同的国家或地区代码也遵循此规则。

若域名未匹配且配置了网络或国家规则，Retriever 会检查 A 和 AAAA 应答中的地址。只要其中一个地址需要 `proxy`，DNS 就会返回 Retriever 的地址。收到 SNI 连接后，Retriever 会重新解析网站域名，并仅连接允许走 `proxy` 的公网地址。对于共用同一 IP 的网站，可通过域名规则区分。

## 内置配置

`profiles` 可以指定整组或单个配置。列表内置于二进制文件中，随 Retriever 的版本更新，覆盖服务的主要域名。其他域名可通过 `domains` 添加。

| 分组 | 配置 |
| --- | --- |
| `ai` | `openai`, `anthropic`, `gemini`, `grok`, `perplexity` |
| `social` | `instagram`, `facebook`, `twitter`, `reddit` |
| `messengers` | `telegram`, `discord`, `whatsapp` |
| `streaming` | `youtube`, `spotify`, `netflix`, `twitch`, `tiktok` |
| `development` | `github`, `docker`, `jetbrains` |

独立配置 `russian-services` 包含 `yandex.ru`、`vk.com` 等选定的服务域名。它不覆盖整个 `.ru` 域，也不根据 IP 地址推断国家或地区。

## 文件与外部列表

```yaml
smartDns:
  rules:
    default: direct
    direct:
      domains: [direct.example.org]
    proxy:
      files: [./domains.txt]
      sources: [https://lists.example.com/domains.txt]
    refreshInterval: 6h
    directory: ./smartdns
```

`files` 接受本地路径，`sources` 接受不含凭据或片段标识符的完整 HTTPS URL。服务器必须直接返回 HTTP 200，不支持重定向。请替换示例中的 URL。列表会影响允许代理访问的目标，因此应选择可信来源。

两种列表都采用 UTF-8 编码，每行一条规则。忽略空行和从 `#` 开始的注释。同一文件可以包含域名、单个 IP 和网络。

```text
example.org
*.example.net
192.0.2.12
2001:db8:40::/48
```

两组规则合计最多可使用 32 个文件和 32 个 URL。单个列表上限为 4 MiB，本地文件和下载数据各自的总量上限为 16 MiB。整套规则最多允许 100,000 条不同的域名规则和 100,000 个网络。

`check` 检查本地文件和 URL 格式。没有可用副本时，启动时必须在 30 秒内成功下载所有列表。`directory` 中的副本与 URL、顺序及对应的路由绑定，默认目录为 `./smartdns`。若存在有效副本，Retriever 会立即使用并在后台刷新。使用远程列表时，进程必须能写入此目录。

本地文件和远程列表按 `refreshInterval` 定期刷新，默认间隔为 `6h`。DNS 与 SNI 同时切换到新规则。如果读取失败、列表为空或格式不正确，或者在 `default: proxy` 模式下更新会使全部 `direct` 例外规则消失，旧规则将继续生效。修改配置本身需要重启。

列表配置示例见 [YAML](../../examples/configs/smart-dns-lists.yaml) 和 [.env](../../examples/configs/smart-dns-lists.env)。按国家或地区选择路由的示例见 [YAML](../../examples/configs/smart-dns-countries.yaml) 和 [.env](../../examples/configs/smart-dns-countries.env)。

### 来源状态

[Telegram 机器人](telegram.md)通过路由和相应列表中的序号标识文件和 URL，序号从 1 开始。显示顺序为 `direct.files`、`direct.sources`、`proxy.files` 和 `proxy.sources`。报告不显示文件路径和 URL。

- **尝试**表示距最近一次开始检查该来源的时间。**成功**表示距上一次成功读取并解析列表的时间。检查失败时保留上次成功的时间。如果下载总时限到期时尚未开始检查该来源，两项时间均保持不变。
- **变更**表示距 Retriever 上次发现两个有效版本的字节不同的时间。即使只修改注释，也算文件变更。首次读取时没有可供比较的历史版本，显示为 `—`。如有文件修改时间 `mtime` 或源站返回的 `Last-Modified`，则另行显示。仅日期变化不会重置内容的存续时间。
- 某个来源失败时，Retriever 仍会检查其他来源。「未应用」表示新内容与当前生效的副本不同，而整套规则尚未成功更新。SmartDNS 摘要记录本次进程运行期间生效规则集的变更。

远程列表的时间信息与上一次成功应用的副本一同保存。启动时读取缓存不会被计为一次新的 HTTPS 检查。对于旧版缓存，只能确定缓存文件的时间。有关本地列表和失败尝试的历史记录仅保存在内存中，重启后清空。

## GeoIP

在 [Telegram 机器人](telegram.md)中点击 **SmartDNS → Источники**（来源），可查看单独列出的 GeoIP 数据库。只有 IP 范围或国家代码发生变化才算更新，重新压缩相同的 CSV 或修改文件时间戳不会重置计时。重启后若从缓存加载数据库，在首次网络检查前会显示缓存副本的存放时间。GeoIP 变化的观测时间只保存在内存中。

仅配置 `countries` 时才加载数据库。默认使用 [DB-IP](https://db-ip.com/) 每月发布的 [DB-IP Country Lite](https://db-ip.com/db/download/ip-to-country-lite)，遵循 [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) 许可协议。Retriever 每天检查更新。当本月的文件返回 HTTP 404 时，会请求上个月的文件。

GeoIP 表示 IP 地址所属的国家。网站所有者可能位于其他地方，CDN 的定位也可能不准确。同一域名的 IPv4 和 IPv6 地址可能对应不同国家。使用 ISO 3166-1 两字母代码或 `XK`，数据库中的 `ZZ` 表示国家未知。

Retriever 将验证通过的数据库保存在 `smartDns.rules.directory` 中，默认目录为 `./smartdns`。从网络下载数据库时，目录路径不能为空，否则 `check` 会报错。来源不可用时，Retriever 会继续使用上一次验证通过的副本。没有缓存时，首次启动需要成功下载。

可通过 `geoIp.url` 指定自定义 HTTPS 来源，或通过 `geoIp.file` 指定本地文件，二者只能设置一个。使用本地数据库时无需配置 GeoIP 缓存目录，`check` 会验证文件内容。

```yaml
smartDns:
  rules:
    default: proxy
    direct:
      countries: [RU, BY]
    geoIp:
      file: ./country.csv.gz
      refreshInterval: 24h
```

支持无表头的 CSV 或 CSV.gz。每行依次指定起始地址、结束地址（包含两端）和国家代码，例如 `192.0.2.0,192.0.2.255,DE`。每个 IP 地址族的范围须升序排列且互不重叠。下载上限为 24 MiB，解压后上限为 96 MiB，最多 150 万条记录。查询在本地完成，不会向 DB-IP 发送网站 IP。
