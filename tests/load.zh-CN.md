# Retriever 本地负载测试

[English](load.en.md) · [Русский](load.md) · [简体中文](load.zh-CN.md)

测试环境需要 Linux、已挂载的 `/proc`、Python 3.9 或更高版本、`ssh-keygen`，以及临时目录中约 60 MiB 的可用空间。脚本只使用 Python 标准库。请在仓库根目录执行以下命令。

```sh
cargo build --release --locked
python3 tests/load.py
python3 tests/load.py --profile full > result.json
```

默认使用 `target/release/retriever`。例如，要测试其他版本的可执行文件，可运行 `python3 tests/load.py --binary ./retriever-linux-amd64 --profile ssh-only`。

- `smoke` 为默认模式。它向 `/v2/` 发送 20 个请求，通过一条 SSH 连接传输 8 MiB 数据，然后并发执行 16 次各 1 MiB 的 SSH 传输，同时读取两次已缓存的 OCI 层。
- `full` 按[文档中的负载规模](../docs/zh-CN/load-test.md)依次测试短请求、单次大文件传输和混合流量，然后启动新的 Retriever 进程执行 `ssh-only` 对照测试。
- `ssh-only` 通过 HTTP CONNECT 和 SSH 传输 4,096 个大小为 1 MiB 的文件，期间不读取缓存。

脚本将进度写入标准错误流（stderr），将 JSON 结果写入标准输出流（stdout）。它会检查 `/v2/` 的响应、每次传输的字节数和 SHA-256 校验值，以及空闲 8 秒后所有 SSH 连接是否都已关闭。遇到错误时，脚本会以非零状态码退出。

延迟以毫秒为单位。样本数至少为 20 时，脚本会报告第 95 百分位数（P95）。常驻内存峰值（RSS）取自 Retriever 进程的 `VmHWM`。脚本每半秒统计一次 SSH 连接数，并在负载结束时再次统计。

## 网络隔离

数据源、客户端和 Retriever 仅通过回环接口通信。脚本使用 `unshare`（util-linux）自动创建网络命名空间，并启用其中的回环接口 `lo`。启用接口时使用的是 `ip`（iproute2）。这需要创建用户命名空间的权限。如果环境中只有一个网络接口，且该接口是已启用的回环接口 `lo`，脚本无需这两种工具即可运行。

如果系统限制普通用户使用 `unshare`，管理员可以单独创建隔离网络。在下面的示例中，Python 和 Retriever 均以调用 `sudo` 的用户身份运行。

```sh
sudo unshare --net sh -ec '
  ip link set lo up
  exec runuser -u "$SUDO_USER" -- python3 tests/load.py --profile full
' > result.json
```

每次运行都会生成临时 Ed25519 密钥、镜像服务密码，并在缓存中预置一个大小为 56,210,578 字节的模拟 OCI 层。缓存键中包含仓库名。脚本在本地生成该层的内容，运行结束后会删除临时目录。

脚本将 Retriever 绑定到一个可用的逻辑 CPU。负载生成器可以使用分配给它的全部 CPU。脚本不限制内存或进程数。由于这些条件与 Docker 配额不同，比较各次运行的结果时应保持测试条件一致。
