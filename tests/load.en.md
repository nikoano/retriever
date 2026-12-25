# Local load tests for Retriever

[English](load.en.md) · [Русский](load.md) · [简体中文](load.zh-CN.md)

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

The script writes progress to stderr and JSON results to stdout. It checks the `/v2/` responses, the byte count and SHA-256 of every transfer, and whether all SSH connections have closed after eight idle seconds. An error causes the script to exit with a nonzero status.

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
