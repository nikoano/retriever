# Load testing Retriever

[English](load-test.md) · [Русский](../load-test.md) · [简体中文](../zh-CN/load-test.md)

Versions 0.1.1 and 0.1.2 completed every transfer without errors. Under a one-core CPU limit, version 0.1.2 delivered 265–269 MiB/s in the mixed workload. Peak process RSS stayed at or below 14.14 MiB in both main runs of 0.1.2. Cache reads had lower P95 latency but higher median latency. SSH transfers took longer while the mirror was serving cached files. Account for both types of traffic when setting resource limits.

## SSH recovery over TURN in 0.29.2

The Linux test used OpenSSH 9.6p1, coturn 4.6.1, a local HTTPS credential service and one SSH session with reverse forwarding and `maxConnections: 1`. All 18 scheduled rotations with a two-second TTL succeeded, six each over UDP, TCP and TLS. The reverse port became available again 0.39–0.42 s after release. Each rotation was followed by a 256 KiB transfer in both the forward and reverse directions.

When coturn stopped for about a second, the previous session held the reverse port until QUIC timed out. Registration retries delayed successful transfer until about 34.4 s after coturn restarted. This was measured over UDP with a static password and with a 120-second temporary credential. Applications must reopen interrupted connections.

## WebRTC

The 0.29.0 [experiment](../../tests/webrtc.rs) exchanged SDP locally between two Linux processes and carried WebRTC DataChannel traffic over loopback. Each mode sent 128 messages of 1,024 bytes. Dropping every 17th large client packet yielded 128 replies with a P95 of 9.94 ms on the reliable channel and 121 replies with a P95 of 1.23 ms without retransmission. Both modes delivered all messages without simulated loss.

The established reliable channel without loss achieved a 0.37 ms median RTT for 64 bytes and 9.78 MiB/s for 1 MiB in both directions. The Rust [str0m](https://github.com/algesten/str0m) library is a development dependency. This test connects two peers directly. It does not measure external SFUs, mobile power consumption or video tracks.

The 0.33.0 test adds a bridge. Two participants and the bridge share a process and use four loopback UDP sockets. Each participant has a separate reliable DataChannel to the bridge, which sees complete messages. In one run all 128 messages of 1,024 bytes received a reply. P95 RTT was 1.69 ms without loss and 10.55 ms when each participant dropped every 17th large packet (7 of 135 each). Both channels closed within 201 ms of a participant leaving and subsequent sends failed. This test does not cover joining a VK or Telemost call, an SFU or access to a platform TURN server.

```sh
cargo test --locked --test webrtc -- --nocapture
```

## Transport choice for 0.26.0

We compared QUIC (Quinn 0.11.12) with DTLS 1.2 + KCP + smux v2 on a local emulator without TURN. Eight streams each sent 256 KiB and received a one-byte reply. Median times over five runs at 20 Mbit/s, 80 ms RTT and 1% packet loss in each direction were 1.29 s for QUIC BBR, 5.50 s for QUIC CUBIC and 1.47 s for KCP. At 40 Mbit/s and 20 ms RTT without loss, CUBIC was faster than BBR (509 vs 687 ms).

Retriever uses QUIC BBR with a 12,000-byte initial window and a 512 KiB send window to limit bursts in the emulator’s 200 ms queue. The send window may limit throughput on high-latency paths. These measurements only compare local implementations. Carrier and conferencing service performance remains untested.

## TURN in 0.25.0

The [coturn test](../../tests/turn.py) used a Linux amd64 debug build on loopback with coturn 4.6.1. Median round-trip times over UDP, TCP and TLS to TURN were 0.66 / 0.58 / 0.66 ms. Aggregate throughput for 1 MiB in both directions was 5.14 / 9.40 / 7.39 MiB/s. Peak RSS stayed below 36.5 MiB for the client and 34.4 MiB for the receiver. All ten 65,507-byte datagrams made the round trip in each mode. The test covered incorrect keys and recovery after restarting TURN. Latency and packet loss may differ on external networks.

## 0.24.0 regression run

Ran the [full profile](../../tests/load.en.md) on Linux amd64 with musl over loopback. For SSH and OCI, Retriever was pinned to one logical CPU. The run covered 16,000 short requests, one 1 GiB transfer and a mix of 4,096 SSH transfers and 80 OCI cache reads. Mixed throughput was 270.9 MiB/s, SSH P95 was 449 ms and peak RSS was 23.7 MiB. A separate 4,096-transfer SSH run yielded 173.4 MiB/s. Both runs ended with zero SSH sessions after eight idle seconds.

The tests checked the contents of 2,560 website responses and 2,560 transfers over HTTPS and four VLESS modes. Another 16 checks covered interoperability with Xray-core 26.12.22 and sing-box 1.14.11. SmartDNS handled 128,000 queries excluding warm-up. UDP, TCP, DoT and DoH each ran 16,000 queries against 10,000 domain rules and another 16,000 against 700,000 synthetic GeoIP ranges.

In a separate [`httpsRelay`](configuration.md#httpsrelay) test, OpenSSH carried 96 requests at 12 concurrent connections with 96 KiB in each direction per request. When the relay stopped, `health` detected the outage. The connection recovered 1.48 s after the relay restarted. These numbers come from one local run. Test VPS performance and carrier reachability separately.

The Linux arm64 binary also passed 26 site and transport scenarios under QEMU, including the same 16 interoperability checks. Performance under emulation was not compared.

## 0.8.0 regression run

The Linux amd64 musl release binary completed the full profile on loopback. Each of 16 clients made 32 requests per scenario. The websites served 2,560 downloads. HTTPS CONNECT and the four VLESS modes transferred 1.25 GiB in 2,560 sessions. All payloads matched. REALITY with Vision handled 353 requests/s with a P95 of 53 ms. Peak server process RSS across all scenarios was 14.13 MiB.

A separate run checked 64,000 DNS queries, 16,000 each over UDP, TCP, DoT and DoH. Native amd64 and emulated arm64 under QEMU each passed 26 site and transport checks, including 16 pairs with Xray-core and sing-box on each architecture. These runs did not load test public VLESS servers or a remote VPS.

## Websites and transports in 0.7.0

Two full runs on Linux amd64 with the musl release binary. In each mode 16 clients made 32 requests each. Website tests alternated pages and assets. Proxy tests transferred 256 KiB each way over HTTPS and checked the contents. Each transfer opened a new connection. Each process used two Tokio workers without CPU pinning. [Method and commands](../../tests/load.en.md)

| Site or transport | Requests/s | P95, ms | Peak server RSS, MiB | MiB/s both ways |
|---|---:|---:|---:|---:|
| Grain Index | 385.6–387.7 | 48.5–49.1 | 14.1 | — |
| Endgrain | 385.1–396.2 | 47.5–48.7 | 13.9 | — |
| Fallow Clay | 394.2–397.3 | 47.5–47.7 | 14.0 | — |
| Alder Fold | 383.2–388.0 | 49.3–49.8 | 14.0 | — |
| Oblique | 380.5–390.8 | 47.5–49.4 | 13.6 | — |
| HTTPS CONNECT | 282.2–296.7 | 87.5–91.1 | 12.9 | 141.1–148.3 |
| VLESS + TLS | 272.6–284.5 | 89.7–90.9 | 12.9 | 136.3–142.3 |
| VLESS + TLS + Vision | 356.5–366.1 | 49.9–50.9 | 12.6 | 178.2–183.1 |
| VLESS + REALITY | 308.7–352.9 | 78.2–79.2 | 13.0 | 154.3–176.4 |
| VLESS + REALITY + Vision | 351.8–358.4 | 48.4–51.2 | 12.7 | 175.9–179.2 |

The two runs completed 5,120 website downloads and 5,120 proxy transfers successfully. The proxies carried 2.5 GiB of payload. The table shows the range across the two runs and the highest server process RSS. Timings include the generator and local HTTPS service. Loopback measurements allow comparisons within this environment. Measure on the target network to estimate VPS throughput.

Sending small TLS records separately introduced a delay. Enabling `TCP_NODELAY` reduced median time for REALITY with Vision from 132.0–132.7 to 43.1–45.4 ms under the same conditions.

## Running the tests

Run the [local load generator](../../tests/load.py) from the repository root on Linux. It requires procfs (`/proc`), Python 3.9 or later, `ssh-keygen`, and about 60 MiB of temporary disk space. Unless the only network interface is an active loopback device, the generator also needs `unshare`, `ip`, and permission to create user and network namespaces.

```sh
cargo build --release --locked
python3 tests/load.py --profile smoke
```

The `smoke` profile runs a short check. For the full workload, including a separate SSH-only control run, use the following command.

```sh
python3 tests/load.py --profile full > result.json
```

To run just the SSH control, use `python3 tests/load.py --profile ssh-only`. The generator runs `target/release/retriever` by default. Pass `--binary` to select another executable.

The generator seeds the cache with a synthetic OCI layer and pins Retriever to one logical CPU. It sets no memory limit. The historical measurements below came from a separate Docker setup with explicit resource limits. For a meaningful comparison, run both versions under the same conditions.

### DNS and GeoIP in 0.5.1

The [`geoip` profile](../../tests/load.en.md) ran on a Linux amd64 musl release build pinned to one logical CPU. A local loopback DNS server returned A and AAAA records sampled from [DB-IP Country Lite](https://db-ip.com/db/download/ip-to-country-lite), December 2026, with 711,243 ranges. Data by [DB-IP](https://db-ip.com/) under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The test checked direct and proxied routes, mixed addresses and CIDR overrides of country rules.

Each client made 1,000 queries per protocol over warmed connections. All 320,000 answers passed validation across the 16- and 64-client runs. Retriever’s peak RSS with DB-IP was 31.06 MiB. A separate run with 700,000 synthetic ranges also validated 320,000 answers. The table shows the DB-IP results.

| Protocol | 16 clients, queries/s | P95, ms | 64 clients, queries/s | P95, ms |
| --- | ---: | ---: | ---: | ---: |
| UDP | 9637 | 1.77 | 9891 | 7.64 |
| TCP | 9257 | 2.26 | 10364 | 7.94 |
| DoT | 9073 | 2.31 | 10333 | 8.03 |
| DoH (HTTP/1.1) | 8508 | 2.33 | 9790 | 8.88 |

Timings include client overhead, both upstream lookups for each query and local database matching. They exclude the Internet, database loading, TLS setup and SNI forwarding. The 0.5.0 domain-only test below did not contact an upstream DNS server, so the two workloads are not directly comparable.

### Version 0.5.0 reference run

The [SmartDNS test](../../tests/load.en.md#smartdns) used a Linux amd64 musl release build pinned to one logical CPU. Each client issued 1,000 sequential queries per protocol over loopback against 10,000 local rules. Connections were warmed up before timing. All 448,000 answers passed validation. Retriever’s peak RSS across the four runs was 15.45 MiB.

For 16 clients, each metric is the median across three runs. The 64-client test ran once. P95 is in milliseconds. These results include client overhead and exclude TLS setup, upstream DNS latency, GeoIP lookups and SNI forwarding.

| Protocol | 16 clients, queries/s | P95, ms | 64 clients, queries/s | P95, ms |
| --- | ---: | ---: | ---: | ---: |
| UDP | 38647 | 0.47 | 39911 | 1.67 |
| TCP | 69840 | 0.43 | 78708 | 0.85 |
| DoT | 40502 | 0.43 | 45604 | 1.45 |
| DoH (HTTP/1.1) | 36573 | 0.47 | 40439 | 1.63 |

In a separate check with four clients and 50 queries each, writing the DNS length prefix and payload together reduced median TCP latency from 41.27 to 0.23 ms and DoT latency from 41.62 to 0.11 ms.

The full proxy and mirror test completed without errors. The 16,000 short requests ran at 3860 requests/s. A single 1 GiB SSH transfer took 6.53 s. The mixed workload of 4,096 SSH transfers and 80 OCI cache reads reached 315.9 MiB/s with a peak RSS of 17.25 MiB. The SSH-only run reached 204.9 MiB/s.

### Version 0.3.0 reference run

The Linux amd64 release binary completed the full test on loopback with CPU affinity set to one logical CPU. The 16,000 short requests ran at 3,887 requests/s, and a single 1 GiB transfer took 6.84 s. The mixed workload delivered 309.3 MiB/s. P95 latency was 425 ms for 4,096 SSH transfers and 512 ms for 80 cached reads. Peak process RSS was 15.30 MiB. All four SSH sessions closed after eight seconds of inactivity with a five-second test idle timeout. In the SSH-only run, throughput was 201.8 MiB/s and P95 was 100 ms.

The generator verified every payload. Metrics and UDP were disabled during this benchmark and tested separately. The [SSH pool test](ssh.md#testing-pool-settings) covers cold connections and repeated bursts. Large package indexes can require much more memory, as shown in the [metadata measurements](#memory-use-when-rewriting-metadata).

### Version 0.1.3 reference run

A single [full test](../../tests/load.en.md) completed 16,000 short requests at 3,737 requests/s, a 1 GiB transfer in 6.97 s, and a mixed workload at 308.7 MiB/s without errors. In the mixed workload, 16 clients completed 4,096 transfers of 1 MiB each over SSH, while four clients completed 80 cached layer reads. P95 latency was 404 ms and 536 ms respectively. Peak process RSS reached 15.39 MiB. All four SSH connections closed after eight seconds of inactivity. The SSH-only control run delivered 207.6 MiB/s with a P95 of 96.6 ms. The [metadata tests](#memory-use-when-rewriting-metadata) measure memory use separately.

## Test environment

- Linux amd64, kernel 6.8.0-147-generic. Static release builds with musl and Rust 1.100.1.
- One process ran an HTTP CONNECT proxy, a mirror with authentication, an SSH client, and an SSH server. The container ran as UID 65532 with no external network interface. Docker limits were `--cpus=1 --memory=256m --memory-swap=256m --pids-limit=120`.
- The load generator and test data source ran over loopback in the same network namespace, outside the container’s CPU and memory quotas. The test excluded external network traffic, public DNS, and latency between VPS hosts.
- SSH pool settings were `minConnections: 0`, `maxConnections: 4`, `targetChannelsPerConnection: 4`, and `idleTimeout: 5s`. A 64 MiB cache held one preloaded OCI layer of 56,210,578 bytes. The generator verified the SHA-256 checksum of every layer response against the layer digest.
- The first series ran 0.1.1 followed by 0.1.2. The second reversed the order. Each run started in a fresh container. Given the small number of runs, the tables report them individually.

## Workload

1. The warm-up consisted of one layer read and one 1 MiB SSH transfer. Both were excluded from the results.
2. Sixteen clients opened fresh connections to the local mirror through HTTP CONNECT and SSH. Each connection carried one authenticated `GET /v2/` request. Each client sent 100 requests per round for 10 rounds. The generator verified HTTP status 200 and the response body for all 16,000 requests.
3. One client transferred 1 GiB through HTTP CONNECT and SSH.
4. During the mixed workload, 16 clients each downloaded 256 files of 1 MiB through HTTP CONNECT and SSH. At the same time, four other clients each read 20 copies of the OCI layer directly from the mirror. Each run totaled 4,096 transfers and 80 cache reads. Clients issued requests back to back. The generator verified the SHA-256 checksum of every transfer.
5. After eight seconds of idle time, the test measured open SSH connections, file descriptors, and memory use.

## Results

Mixed throughput equals the total number of bytes the clients received during the mixed workload divided by the duration of that phase. Peak resident set size (RSS) comes from `VmHWM` for the Retriever process. It excludes the generator’s memory and other host overhead and does not capture the full OS file cache.

| Series | Version | Short requests/s | 1 GiB over SSH (s) | Mixed throughput (MiB/s) | Peak RSS (MiB) | Idle RSS (MiB) |
|---|---|---:|---:|---:|---:|---:|
| 1 | 0.1.1 | 3513 | 7.10 | 257.9 | 14.48 | 9.28 |
| 1 | 0.1.2 | 3533 | 7.09 | 264.9 | 14.12 | 9.33 |
| 2 | 0.1.2 | 3559 | 7.14 | 269.3 | 14.14 | 9.31 |
| 2 | 0.1.1 | 3497 | 7.19 | 256.6 | 14.09 | 9.12 |

Latency includes connection setup, data transfer, and checksum verification on the client. P95 is the 95th percentile of individual transfer times within a run. Each run included only 80 observations for the OCI layer.

| Series | Version | 1 MiB SSH median (ms) | 1 MiB SSH P95 (ms) | 53.6 MiB cache read median (s) | 53.6 MiB cache read P95 (s) |
|---|---|---:|---:|---:|---:|
| 1 | 0.1.1 | 90.2 | 112.2 | 0.52 | 11.09 |
| 1 | 0.1.2 | 112.0 | 138.7 | 2.04 | 2.24 |
| 2 | 0.1.2 | 111.5 | 136.8 | 1.98 | 2.18 |
| 2 | 0.1.1 | 92.8 | 116.1 | 0.52 | 10.76 |

The SSH pool reached four connections in each series. After eight idle seconds, all SSH connections had closed and 14 file descriptors remained open. The cache directory occupied 56,210,816 bytes including metadata in every measurement. No container was killed for running out of memory.

## SSH-only control

Each version had one additional run with 16 clients and 4,096 transfers of 1 MiB each, without concurrent cache reads.

| Version | MiB/s | Median (ms) | P95 (ms) |
|---|---:|---:|---:|
| 0.1.1 | 194.1 | 81.6 | 103.7 |
| 0.1.2 | 199.5 | 79.6 | 99.9 |

SSH latency did not increase in the 0.1.2 control run. Peak RSS was 14.60 MiB. In the main runs, the process handled both types of traffic under a single CPU quota. Two series are insufficient to isolate the effect of each change.

## Eviction from a full cache

A separate test on the host used Cargo’s `test` profile to measure index performance. To run it, use the following command.

```sh
cargo test --locked --lib cache::tests::full_cache_eviction -- --ignored --nocapture
```

The directory contained 4,096 objects of 26 bytes each, including a metadata line. The cache size limit matched the combined size of those files. Each run wrote 256 new objects of the same size, one at a time, using distinct keys. Timing excluded creation of the initial files and opening the cache. The index held 4,096 entries at the end of each run.

| Version | Three runs (ms) | Median (ms) |
|---|---|---:|
| 0.1.1 | 724.5 / 670.8 / 666.9 | 670.8 |
| 0.1.2 | 46.5 / 36.1 / 38.5 | 38.5 |

Version 0.1.2 keeps entries ordered by last read time and, when TTL is enabled, by creation time. Evicting a file no longer requires sorting the entire index. This result applies to frequent eviction of small objects. It does not predict download speeds for large files from an external registry.

## Memory use when rewriting metadata

When processing the full TypeScript package metadata from npm, Retriever 0.1.3 reached **144.36 MiB of RSS for one request and 180.32 MiB for two**. Even the single request exceeded a 128 MiB memory budget. When sizing a VPS, test the largest indexes the mirror will serve, leave room for concurrent downloads, and budget separately for the operating system and other services.

The [metadata benchmark](../../tests/metadata.py) requires Linux with procfs, Python 3.9 or later, and internet access. Run this command from the repository root to test `target/release/retriever` and save the results as JSON.

```sh
python3 tests/metadata.py > metadata.json
```

Use `--binary` to select another executable. To test a single source, pass `--only helm`, `--only npm`, or `--only pypi`. Use `--count 1` or `--count 2` to test a single concurrency level. A full run sends **nine requests to public indexes**. It downloads no packages or chart archives.

Each row represents a fresh process on a Linux amd64 host with ten logical CPUs available. The Docker quotas from the SSH test did not apply. The mirror listened on `127.0.0.1` over HTTP with a randomly generated password for each process. It used direct HTTPS connections to the sources with the disk cache disabled. For paired requests, the clients opened separate TCP connections and requested the same index simultaneously.

All 18 responses across both versions returned HTTP 200. The benchmark checked the rewritten links. After replacing the random local port with a fixed value, all responses for each source had the same SHA-256 checksum. The sizes below refer to one response from the mirror.

- Argo Helm, `/helm/argo/index.yaml` — 1,913,080 bytes, 1,780 chart URLs, 981 versions of `argo-cd`.
- npm, `/npm/typescript` — 16,080,931 bytes, 3,918 versions in the full package metadata JSON.
- PyPI Simple, `/pypi/simple/numpy/` — 2,917,914 bytes, 4,438 files in the Simple API JSON response.

The table reports values from `/proc/<pid>/status` for Retriever alone. The benchmark reads `VmRSS` after the local `/v2/` readiness check and again 250 ms after receiving the responses. Peak RSS is `VmHWM` for the lifetime of the process up to the final reading.

| Source | Concurrent GETs | Version | RSS before (KiB) | Peak RSS (KiB) | RSS after (KiB) |
|---|---:|---|---:|---:|---:|
| Argo Helm | 1 | 0.1.2 | 8064 | 25664 | 10548 |
| Argo Helm | 1 | 0.1.3 | 8196 | 25864 | 10688 |
| Argo Helm | 2 | 0.1.2 | 8068 | 41320 | 10880 |
| Argo Helm | 2 | 0.1.3 | 8196 | 28104 | 10800 |
| npm TypeScript | 1 | 0.1.2 | 8068 | 147540 | 11992 |
| npm TypeScript | 1 | 0.1.3 | 8196 | 147820 | 12096 |
| npm TypeScript | 2 | 0.1.2 | 8064 | 180652 | 12160 |
| npm TypeScript | 2 | 0.1.3 | 8196 | 184652 | 12192 |
| PyPI NumPy | 1 | 0.1.2 | 8064 | 31288 | 10604 |
| PyPI NumPy | 1 | 0.1.3 | 8196 | 31444 | 10696 |
| PyPI NumPy | 2 | 0.1.2 | 8068 | 35436 | 10704 |
| PyPI NumPy | 2 | 0.1.3 | 8196 | 36172 | 10828 |

Each row is a single measurement. Paired requests started within 0.21 ms of each other, but network delays can limit how much the two parsing operations overlap. Differences in peaks cannot establish a memory saving between versions or an upper bound on memory use. The 64 MiB metadata limit applies separately to the input, decompressed content, and rewritten output. Parser data structures need additional memory.

## Limitations

Network latency, disk performance, CPU core count, and upstream registry limits all affect the results. These measurements cannot establish a minimum VPS size.
