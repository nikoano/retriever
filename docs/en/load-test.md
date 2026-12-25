# Load testing Retriever

[English](load-test.md) · [Русский](../load-test.md) · [简体中文](../zh-CN/load-test.md)

Versions 0.1.1 and 0.1.2 completed every transfer without errors. Under a one-core CPU limit, version 0.1.2 delivered 265–269 MiB/s in the mixed workload. Peak process RSS stayed at or below 14.14 MiB in both main runs of 0.1.2. Cache reads had lower P95 latency but higher median latency. SSH transfers took longer while the mirror was serving cached files. Account for both types of traffic when setting resource limits.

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
cargo test --locked --bin retriever cache::tests::full_cache_eviction -- --ignored --nocapture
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
