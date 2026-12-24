# SmartDNS routing

[English](routing.md) · [Русский](../routing.md) · [简体中文](../zh-CN/routing.md)

In [SmartDNS](smart-dns.md), `direct` returns the normal DNS answer. The client connects to the site itself. For `proxy`, the client receives Retriever’s address. The SNI proxy then forwards the connection through a configured exit in `upstreams`. Even with `type: direct` as the exit, traffic selected by `proxy` passes through Retriever.

## Choosing a route

In a working SmartDNS configuration, replace the `rules` section. Proxying requires `smartDns.publicIp`.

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

Requests for `example.org` and its subdomains use the proxy. The exception `docs.example.org` and its subdomains receive normal answers. The more specific `proxy` rule applies to `api.docs.example.org`. The `development` profile covers several services, but the explicit rule for `github.com` takes precedence.

Omitting `rules` disables the SNI proxy. An empty section is invalid. The default is `default: direct`. With `default: proxy`, at least one effective `direct` rule is required, and the proxy is available for all other eligible sites. Before enabling this mode, restrict client access using `smartDns.sni.access.allow`. The `cidrs` lists in routing rules refer to destinations. Client access is configured separately.

## Precedence

Both `direct` and `proxy` accept `domains`, `profiles`, `files`, `sources`, `cidrs` and `countries`. YAML order does not determine precedence.

1. The most specific domain rule wins. For `a.b.example` the order is `a.b.example`, `*.b.example`, then `b.example`. A plain name includes the domain and all subdomains. A leading `*.` matches only subdomains at any depth. Case and a trailing dot do not matter. IDNs are supported. Standalone wildcards, top-level domains and wildcards covering an entire top-level domain are rejected.
2. If the name does not match, the longest network prefix wins for each IP. Both IPv4 and IPv6 are supported. An individual IP is equivalent to `/32` or `/128`. For example, `192.0.2.128/25` takes precedence over `192.0.2.0/24`.
3. If no network matches, Retriever checks the destination country using GeoIP. If the country is unknown or no rule matches, `default` applies.

For identical entries, `domains` and `cidrs` take precedence over `files`, followed by `profiles` and `sources`. A tie goes to `direct`. This also applies to identical country codes.

When no domain rule matches and network or country rules exist, Retriever checks addresses from both A and AAAA responses. If any address requires `proxy`, DNS returns Retriever’s address. On the incoming SNI connection, Retriever resolves the site again and connects only to a public address allowed by `proxy`. Domain rules are useful for distinguishing sites on the same IP.

## Built-in profiles

`profiles` accepts both groups and individual profiles. The lists are part of the binary, change with Retriever releases and cover the main service domains. Add other names to `domains`.

| Group | Profiles |
| --- | --- |
| `ai` | `openai`, `anthropic`, `gemini`, `grok`, `perplexity` |
| `social` | `instagram`, `facebook`, `twitter`, `reddit` |
| `messengers` | `telegram`, `discord`, `whatsapp` |
| `streaming` | `youtube`, `spotify`, `netflix`, `twitch`, `tiktok` |
| `development` | `github`, `docker`, `jetbrains` |

The separate `russian-services` profile includes selected names such as `yandex.ru` and `vk.com`. It does not cover the whole `.ru` zone or infer a country from an IP address.

## Files and external lists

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

Use local paths in `files` and full HTTPS URLs without credentials or fragments in `sources`. Retriever expects a direct HTTP 200 response and rejects redirects. Replace the example URL. Choose trusted sources because the lists influence proxy access.

Both kinds of list use UTF-8 with one rule per line. Blank lines and comments starting with `#` are ignored. A file can contain domains, individual addresses and networks together.

```text
example.org
*.example.net
192.0.2.12
2001:db8:40::/48
```

The two branches together can use up to 32 files and 32 URLs. Each list is limited to 4 MiB. Local and downloaded lists each have a separate total limit of 16 MiB. The combined rules allow up to 100,000 unique domain entries and 100,000 networks.

`check` validates local files and URL syntax. Without a saved copy, all lists must download successfully within 30 seconds at startup. The copy in `directory`, by default `./smartdns`, is tied to the URLs, their order and the destination routes. Retriever uses a valid copy immediately and refreshes it in the background. Remote lists require write access to this directory.

Local files and remote lists are refreshed on the `refreshInterval` schedule, every `6h` by default. DNS and SNI switch to the new rules together. The previous set stays active if a read fails, a list is empty or invalid, or all `direct` exceptions would disappear with `default: proxy`. Changes to the configuration itself require a restart.

Examples with lists are available in [YAML](../../examples/configs/smart-dns-lists.yaml) and [.env](../../examples/configs/smart-dns-lists.env). For country rules, see [YAML](../../examples/configs/smart-dns-countries.yaml) and [.env](../../examples/configs/smart-dns-countries.env).

### Source status

The [Telegram bot](telegram.md) identifies each file and URL by route and position in the corresponding list, starting at 1. It displays `direct.files`, `direct.sources`, `proxy.files` and `proxy.sources` in that order. Reports omit paths and URLs.

- **Attempt** measures time since Retriever started its most recent check of that source. **Success** measures time since the last successful read and parse. Errors preserve that timestamp. If the overall download deadline passes before a check starts, both timestamps stay unchanged.
- **Change** measures time since Retriever observed a difference in the bytes of two valid versions. Even a comment edit counts as a file change. The first read has no history, shown as `—`. The file modification time (`mtime`) or the origin’s `Last-Modified` header is shown separately when available. A timestamp change alone does not reset the age of the content.
- If one source fails, Retriever still checks the others. “Not applied” means that new content differs from the active copy and the full set has not yet been updated. The SmartDNS summary tracks changes to the effective rule set during the current process lifetime.

For remote lists, Retriever saves timestamps with the last successfully applied copy. Reading it at startup does not count as a new HTTPS check. For older cache files only the age of the cache file is known. Local list history and failed attempts stay in memory until restart.

## GeoIP

In the [Telegram bot](telegram.md), **SmartDNS → Источники** (Sources) lists GeoIP separately. A change means that ranges or country codes changed. Recompressing the same CSV or updating the file timestamp does not reset this counter. At restart, a cached database shows the age of the copy until the first network check. GeoIP observations stay in memory.

A database is loaded only when `countries` is configured. The default source is the monthly [DB-IP Country Lite](https://db-ip.com/db/download/ip-to-country-lite) database by [DB-IP](https://db-ip.com/), licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Retriever checks for updates daily. If the current month returns HTTP 404, it requests the previous month.

GeoIP describes the IP address. A site owner may be based elsewhere, and CDN locations can be imprecise. IPv4 and IPv6 records for a single name can map to different countries. Use two-letter ISO 3166-1 codes or `XK`. A `ZZ` record in the database means the country is unknown.

Retriever saves the validated database in `smartDns.rules.directory`, which defaults to `./smartdns`. For downloads, `check` rejects an empty directory path. If the source becomes unavailable, Retriever keeps the last valid copy. The first run without a cache requires a successful download.

Use `geoIp.url` for a custom HTTPS source or `geoIp.file` for a local file. These settings are mutually exclusive. A local database needs no GeoIP cache directory. The `check` command validates the file contents.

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

Use CSV or CSV.gz without a header. Each row contains an inclusive start address, an inclusive end address and a country code, for example `192.0.2.0,192.0.2.255,DE`. For each IP family, ranges must be sorted in ascending order and must not overlap. The limits are 24 MiB per download, 96 MiB decompressed and 1.5 million records. All lookups are local. Retriever never sends site addresses to DB-IP.
