# Local load tests for Retriever

[English](load.en.md) · [Русский](load.md) · [简体中文](load.zh-CN.md)

## HTTP CONNECT, SSH and the OCI cache

The tests require Linux with `/proc`, Python 3.9 or later, `ssh-keygen`, and about 60 MiB of free space in the temporary directory. They use only the Python standard library. Run these commands from the repository root.

```sh
cargo build --release --locked
python3 tests/load.py
python3 tests/load.py --profile full > result.json
```

The default binary is `target/release/retriever`. To test another build, use a command such as `python3 tests/load.py --binary ./retriever-linux-amd64 --profile ssh-only`.

- `smoke` is the default. It sends 20 requests to `/v2/` and transfers 8 MiB over SSH in one connection. It then runs 16 transfers of 1 MiB each over SSH alongside two reads of the cached OCI layer.
- `full` uses the [documented workload sizes](../docs/en/load-test.md) for short requests, a single large transfer, and mixed traffic. It then starts a fresh Retriever process for the `ssh-only` control run.
- `ssh-only` transfers 4,096 files of 1 MiB each through HTTP CONNECT and SSH without reading the cache.

The script writes progress to stderr and JSON results to stdout. It checks the `/v2/` responses, the byte count and SHA-256 of every transfer, and whether all SSH connections have closed after eight idle seconds. An error causes the script to exit with a nonzero status. Each established connection with the same client endpoint and inode counts once, even if Linux repeats a row while reading `/proc/net/tcp`.

Latencies are in milliseconds. The script reports P95 for samples of at least 20 observations. Peak RSS comes from `VmHWM` for the Retriever process. The script counts SSH connections every half second and at the end of the workload.

## Isolation

The data source, clients, and Retriever communicate over loopback only. The script automatically creates a network namespace with `unshare` (util-linux) and brings up `lo` inside it with `ip` (iproute2). This requires permission to create user namespaces. If the environment already has only a single active loopback interface named `lo`, the script runs without these utilities.

On systems that restrict `unshare` for regular users, an administrator can create the isolated network separately. In this example, Python and Retriever run as the user who invoked `sudo`.

```sh
sudo unshare --net sh -ec '
  ip link set lo up
  exec runuser -u "$SUDO_USER" -- python3 tests/load.py --profile full
' > result.json
```

Each run creates temporary Ed25519 keys, a mirror password, and a cache containing a synthetic OCI layer of 56,210,578 bytes. The registry name forms part of the cache key. The script generates the layer locally and removes the temporary directory when it finishes.

The script pins Retriever to one available logical CPU. The load generator can use all CPUs available to it. The script sets no memory or process count limits. These conditions differ from Docker quotas, so compare runs of this script under the same conditions.

## SmartDNS

Run [dns_load.py](dns_load.py) from the repository root on Linux with `/proc` and Python 3.9 or later. It uses the same [network isolation](#isolation) as the SSH tests. The script needs `openssl` to generate a temporary certificate. After building with `cargo build --release --locked`, run the following command.

```sh
python3 tests/dns_load.py --clients 16 --per-client 1000 > dns-result.json
```

In the default `domains` profile each of 16 clients sends 1,000 A queries per protocol. The phases run in sequence over UDP, TCP, DoT and DoH (HTTP/1.1 POST). Clients reuse connections and issue one warm-up query each before timing starts. The script checks answers against 10,000 local domain rules. Use `--binary` to select another executable.

Retriever runs on one logical CPU. The JSON includes query count, elapsed time, queries per second (QPS), P50 and P95 latency in milliseconds for each protocol, and peak RSS in KiB for the entire run. The [results](../docs/en/load-test.md) cover local [SmartDNS](../docs/en/smart-dns.md) rules on loopback. The test excludes external network latency, TLS handshakes, upstream DNS queries, GeoIP lookups and traffic through the SNI proxy.

### GeoIP and a local DNS server

The `geoip` profile measures [country and subnet routing](../docs/en/routing.md#geoip) and queries to a local DNS server. It requires `unshare`, `ip`, `mount` and permission to create user, network and mount namespaces. A temporary file is bind-mounted over `/etc/resolv.conf` only in the isolated child environment. Host settings remain unchanged.

```sh
python3 tests/dns_load.py --profile geoip --clients 16 --per-client 1000 > dns-geoip.json
```

By default the script generates a temporary CSV database of 700,000 ranges split evenly between IPv4 and IPv6. Use `--geo-file /path/to/country.csv.gz` to supply a local DB-IP format CSV or CSV.gz file. The file must contain at least two IPv4 and two IPv6 ranges for each of `DE` and `US`. The JSON fields `geo_source` and `geo_rows` identify the data source and the row count. The timed phase starts after database preparation and Retriever startup.

Clients alternate A and AAAA queries over each of the four protocols. For every query, Retriever uses `dns.mode: system` and requests both records from a test UDP server on loopback. The script checks `direct`, `proxy`, mixed IPv4/IPv6 pairs in both directions and CIDR precedence over GeoIP. Mixed pairs select `proxy`. The `upstream_with_warmup` counts include warm-up, so each address family must receive `clients × (per_client + 1)` queries per protocol.

The local DNS server runs inside the load generator. Throughput depends on both processes. Measurements exclude the external network, TLS handshakes and traffic through the SNI proxy.

## Built-in sites, HTTPS and VLESS

[tests/transport.py](transport.py) requires Linux with `/proc`, Python 3.11 or later, OpenSSL with TLS 1.3 and X25519 support, `unshare`, `ip` and permission to create user and network namespaces. If any interface besides `lo` exists, the script restarts in an isolated network namespace. All connections stay on loopback, including the REALITY target and the test HTTPS service. The script creates disposable keys, certificates and configuration files in a private subdirectory of the system temporary directory and removes them on normal exit.

```sh
cargo build --locked --release
python3 tests/transport.py
python3 tests/transport.py --mode sites --mode https --profile full --json sites.json
python3 tests/transport.py --mode vision --mode reality --mode reality-vision --xray ./xray --sing-box ./sing-box
python3 tests/transport.py --binary ./retriever-linux-amd64 --profile full --json transport.json
```

By default the test runs `target/release/retriever` in all modes. Repeat `--mode` to select a subset.

- `sites` follows links in all five themes in three languages, compares GET and HEAD for pages and assets including photos, then verifies authenticated CONNECT on the same port. The timed GET requests cycle through pages and assets. Each response must match the one from the crawl.
- `https` tests SOCKS5 → HTTPS CONNECT. The remaining modes test VLESS via a local SOCKS5 listener. The `vless` mode uses TLS, `vision` adds Vision to TLS, `reality` uses REALITY, and `reality-vision` uses REALITY with Vision.

Each transfer opens a fresh connection, verifies the destination HTTPS certificate and sends 256 KiB via POST. The service checks the payload and the client verifies the 256 KiB returned. The first transfer of each Retriever pair and the site crawls occur before timing starts. The default `smoke` profile runs two clients with two requests each. The `full` profile runs 16 clients with 32 requests each per theme and transport mode. Each Retriever process uses two Tokio worker threads.

The optional `--xray` and `--sing-box` arguments take local binary paths. For each supplied engine and selected VLESS mode, the script additionally runs one transfer with Retriever as the client and one with Retriever as the server. Use Xray-core 26.12.22 and sing-box 1.14.11 for comparable runs.

[GitHub Actions](../.github/workflows/build.yml) runs the `smoke` profile on Linux amd64 and arm64 before packaging. The build downloads the official [Xray-core 26.12.22](https://github.com/XTLS/Xray-core/releases/tag/v26.12.22) and [sing-box 1.14.11](https://github.com/SagerNet/sing-box/releases/tag/v1.14.11) archives and checks their SHA-256 digests against values pinned in the workflow before extraction. It then runs 16 additional interoperability checks in an isolated network namespace with only the `lo` interface. All four VLESS combinations run with both programs in both directions. A failure stops the build. The Retriever image and release exclude the Xray-core and sing-box binaries.

The JSON report includes executable versions, profile, request count, bytes and peak RSS in KiB per process. Timed runs also include elapsed time, requests per second, MiB/s, median and P95 in ms. Byte counts include request and response bodies in both directions. The script writes the report to stdout or the file specified with `--json`. The generator and the local HTTPS service influence throughput. The [methodology and results](../docs/en/load-test.md) apply to loopback.

In REALITY tests an additional HTTPS request with the allowed SNI passes through the Retriever server to the local target site. The client verifies the certificate against the temporary CA. For a different SNI, the test requires a failed connection and verifies that the target site did not receive a TLS handshake.

## Telegram WEB

The [local test](telegram_web_load.cjs) needs Linux, Node.js 18+, OpenSSL, `ssh-keygen`, `ip` and `unshare`. It generates temporary keys, runs Retriever and a simulated DC in a loopback-only network namespace and sends no traffic to Telegram.

```sh
cargo build --release --locked
node --test tests/telegram_web.cjs
node tests/telegram_web_load.cjs target/release/retriever
```

The test loads the bridge over HTTPS and emulates its WebView boundary. Sessions cycle through ten different keys on one listener. In `https-lanes` mode 16 sessions simultaneously open 32 streams each over SSH. While the receiver pauses a 24 MiB transfer, a 1 KiB echo on the adjacent stream must arrive in less than 900 ms. After resuming, the test verifies all bytes and checks that channels close. In `https` mode it creates and deletes 160 sessions in succession. Reported latencies apply to the local environment.
