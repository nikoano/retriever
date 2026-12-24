# SmartDNS for Android

[English](smart-dns.md) · [Русский](../smart-dns.md) · [简体中文](../zh-CN/smart-dns.md)

Retriever can run as a DNS resolver or combine DNS with selective HTTPS proxying. SmartDNS rules can match the destination domain, network and country. For selected sites the phone receives the Retriever server’s IP address. On TCP port 443 Retriever reads the site name from the TLS ClientHello (SNI), checks the route and forwards the stream. HTTPS stays encrypted between the client and the site. The phone connects directly to other sites.

**DNS and SNI do not require a password.** By default anyone who can reach the DoT, DoH and SNI ports can use those services. Clients can use the SNI proxy even with their own DNS resolver. Restrict access to both services for a private deployment. The mirror password does not protect them.

## Quick start on one VPS

1. Replace `dns.example.com` with a hostname you control. Publish an A record pointing to the VPS. Add an AAAA record only if inbound IPv6 works. The name must resolve before you configure the phone.
2. Route incoming TCP ports 443 and 853 to Retriever. The process needs permission to bind these ports and write to the persistent `./acme` directory. There is no need to expose port 53.
3. Save the example below as `smart-dns.yaml` and replace the hostname and sample address `203.0.113.10`. Set `publicIp` to the address clients can use to reach the SNI proxy, including when forwarding ports through NAT.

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

`check` validates the settings and local files. After starting `run`, wait for the certificate to be issued. See the [YAML](../../examples/configs/smart-dns.yaml) and [.env](../../examples/configs/smart-dns.env) examples for configuration with environment variables. These examples use `SMART_DNS_IP` and `SMART_DNS_DOMAIN` for the address and hostname.

## Connect the phone

In [Android settings](https://support.google.com/android/answer/9654714), open **Private DNS**, select **Private DNS provider hostname** and enter only `dns.example.com`, without a scheme, port or path. This setup uses DNS over TLS (DoT) on TCP port 853. If hostname or certificate validation fails or port 853 is unavailable, system DNS queries may stop working. Select **Automatic** to revert.

After replacing the hostname, run these two `kdig` queries from another machine.

```sh
kdig @dns.example.com -p 853 +tls-ca +tls-hostname=dns.example.com chatgpt.com A
kdig @dns.example.com -p 853 +tls-ca +tls-hostname=dns.example.com example.org A
```

The first query should return `publicIp`. The second should return the normal address of `example.org`. Client caches can delay the effect of rule changes.

### iPhone and iPad

Choose one of the two [encrypted DNS](https://support.apple.com/guide/deployment/dns-settings-payload-settings-dep86469ba99/web) profiles. The CLI uses the domain and port from SmartDNS settings. Set the environment variables from the example above first.

```sh
retriever generate-mobileconfig -c examples/configs/smart-dns.yaml > doh.mobileconfig
retriever generate-mobileconfig -c examples/configs/smart-dns.yaml --dot > dot.mobileconfig
```

Transfer the file to the device, verify the server and install the profile in Settings. This unsigned file configures DNS for all domains and contains no server keys. DoH uses `/dns-query`. DoT requires port 853. The command fails if the service is disabled. Remove the profile to restore the previous DNS settings.

## Ports and certificates

- `smartDns.sni.listen` defaults to `0.0.0.0:443`. For selected domains Retriever returns A or AAAA records according to the address family of `publicIp`. To serve both, use an IPv4 address and set `publicIpv6` as well. Both addresses must accept connections on TCP port 443. Queries for an unconfigured address family get an empty answer. The TTL is 60 seconds.
- With TLS configured, DoT defaults to TCP port 853 on the IP from `smartDns.sni.listen`. By default `smartDns.doh.listen` matches `smartDns.sni.listen`. DNS over HTTPS (DoH) clients can use `https://dns.example.com/dns-query`. GET and POST use the `application/dns-message` format. Set `enabled: false` to disable a listener. Keep at least one of `dot`, `doh` and `plain` enabled.
- With `tls.mode: auto`, Retriever uses `smartDns.domain` to obtain and renew a Let’s Encrypt certificate. For [TLS-ALPN-01](https://letsencrypt.org/docs/challenge-types/), TCP port 443 must reach Retriever’s SNI listener without TLS termination on the way. State is stored in `tls.directory`. In `manual` mode, point `tls.cert` and `tls.key` to the full certificate chain and key in PEM files. The device must trust the certificate for the server hostname.
- To share the port with the mirror, set `mirror.listen` and `smartDns.sni.listen` to the same address, use HTTPS in `mirror.publicUrl` and choose distinct hostnames. Retriever uses SNI to select its own DoH handler, the HTTPS mirror or forwarding. See the manual TLS examples in [YAML](../../examples/configs/smart-dns-shared.yaml) and [.env](../../examples/configs/smart-dns-shared.env).
- When sharing a port, keep `smartDns.domain` distinct from the hostname in `mirror.publicUrl` and all additional `host` values in [mirror sources](sources.md). Retriever sends requests for those names to the mirror. Neither `smartDns.access` nor `smartDns.sni.access` restricts access to the mirror.

## DNS only

Omit `smartDns.rules` to return ordinary DNS responses. In this mode `publicIp` is optional and SNI forwarding is off. Automatic certificate issuance still requires a port for ACME validation even if DoH is disabled. See the DoT and DoH examples with automatic TLS in [YAML](../../examples/configs/dns-only.yaml) · [.env](../../examples/configs/dns-only.env).

Add `plain` to enable unencrypted DNS over UDP and TCP. Both protocols use the same address, which defaults to `127.0.0.1:53`. The following configuration runs a local resolver. Without TLS, DoT and DoH default to off and the server needs no hostname.

```yaml
smartDns:
  plain:
    listen: 127.0.0.1:53
upstreams:
  - type: direct
```

[YAML](../../examples/configs/dns-plain.yaml) · [.env](../../examples/configs/dns-plain.env)

## Client IP access rules

Retriever checks the IP of its immediate peer. Behind a load balancer it sees the load balancer’s address. HTTP headers have no effect. Each list entry can be an individual IP or a CIDR network. An explicit `allow` permits only listed addresses and `allow: []` blocks everyone. Omitting `allow` permits all addresses. A matching `deny` always wins.

Merge this example into the VPS configuration. `smartDns.access` applies to all inbound DNS requests. `plain.access` further restricts plain DNS. Outside loopback, `plain` requires a restricted `allow` list at one or both levels. `sni.access` independently controls access to the SNI proxy.

On Windows, `smartDns.plain.listen` requires loopback or the IP of a specific interface. Replace `0.0.0.0:53` below with the interface address and port 53. Windows also rejects `[::]:53` here.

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

Here the local subnet can use plain DNS except for `192.168.1.20`. The client at `198.51.100.5` can use DoT, DoH and the SNI proxy. To reach selected sites, a device needs access to both DNS and SNI. ACME validation and HTTPS mirror access still work on the shared port.

## Rules and updates

Selective proxying requires nonempty `smartDns.rules` and a `publicIp` address. The `proxy` and `direct` sections accept profiles, domain names, files, remote list URLs, CIDR networks and GeoIP country codes. The resolver’s own hostname always gets a normal DNS answer. Restricting SNI access is especially important with `default: proxy`. See [routing rules](routing.md) for priorities, list updates and GeoIP settings.

- Domain lists in [YAML](../../examples/configs/smart-dns-lists.yaml) · [.env](../../examples/configs/smart-dns-lists.env)
- GeoIP examples in [YAML](../../examples/configs/smart-dns-countries.yaml) · [.env](../../examples/configs/smart-dns-countries.env)

## DNS and outbound connections

In the [shared DNS settings](configuration.md), `auto` and `doh` use DoH both for ordinary SmartDNS replies and for looking up the site’s real IP. In `system` mode, Retriever forwards client queries to DNS servers from `/etc/resolv.conf` on Linux and macOS or from active network adapters on Windows. It uses up to the first three addresses. The system resolves site names. Make sure the local resolver never sends queries back to SmartDNS.

The SNI proxy resolves the site name again through the selected exit, checks that the IPs are public and rejects its own addresses. To forward through another server, replace `direct` in `upstreams` with [SSH](ssh.md) or a supported proxy. The SSH or proxy hostname itself must resolve locally.

SmartDNS handles up to 128 concurrent client queries requiring upstream resolution. CIDR or GeoIP routing can issue A and AAAA in parallel for each one, for up to 256 concurrent upstream queries. Overload returns `SERVFAIL`. Each exit caches up to 128 successful DoH responses of at most 4 KiB each, for the shorter of the DNS TTL and five minutes.

## Limitations

This mode handles TLS with visible SNI on TCP port 443. The network provider may see the hostname. ECH can hide the required SNI from Retriever too. Selected domains get empty HTTPS/SVCB replies. UDP port 443, QUIC and HTTP/3 traffic are not forwarded. Apps with their own DNS, cached addresses or direct IP connections can bypass the rules. Changing A and AAAA also affects other ports on the same hostname, so individual services may need exclusions.
