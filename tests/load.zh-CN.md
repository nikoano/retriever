# Retriever 本地负载测试

[English](load.en.md) · [Русский](load.md) · [简体中文](load.zh-CN.md)

## HTTP CONNECT、SSH 和 OCI 缓存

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

脚本将进度写入标准错误流（stderr），将 JSON 结果写入标准输出流（stdout）。它会检查 `/v2/` 的响应、每次传输的字节数和 SHA-256 校验值，以及空闲 8 秒后所有 SSH 连接是否都已关闭。遇到错误时，脚本会以非零状态码退出。即使 Linux 在读取 `/proc/net/tcp` 时重复返回某行，客户端地址、端口和 inode 相同的已建立连接也只统计一次。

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

## SmartDNS

在 Linux 上从仓库根目录运行 [dns_load.py](dns_load.py)，需要挂载 `/proc` 并安装 Python 3.9 或更高版本。脚本与 SSH 测试使用相同的[网络隔离](#网络隔离)方式，使用 `openssl` 生成临时证书。通过 `cargo build --release --locked` 构建后，运行以下命令。

```sh
python3 tests/dns_load.py --clients 16 --per-client 1000 > dns-result.json
```

在默认的 `domains` 模式下，16 个客户端分别为每种协议发送 1,000 次 A 查询。各阶段依次测试 UDP、TCP、DoT 和 DoH（HTTP/1.1 POST）。客户端复用连接，并在计时前各发送一次预热查询。脚本使用 10,000 条本地域名规则校验应答。可用 `--binary` 指定其他可执行文件。

Retriever 绑定到一个逻辑 CPU。JSON 按协议记录查询次数、耗时、每秒查询数（QPS）、P50 和 P95 延迟（毫秒），并记录整个测试期间进程的 RSS 峰值（KiB）。[结果](../docs/zh-CN/load-test.md)反映回环接口上 [SmartDNS](../docs/zh-CN/smart-dns.md) 对本地域名规则的处理能力。测试范围不包括外部网络、TLS 握手、上游 DNS 查询、GeoIP 查询或 SNI 代理转发流量。

### GeoIP 和本地 DNS 服务器

`geoip` 模式还会测量[按国家和子网选择路由](../docs/zh-CN/routing.md#geoip)及与本地 DNS 服务器通信的耗时。脚本需要 `unshare`、`ip`、`mount` 和创建用户、网络及挂载命名空间的权限。只有在隔离的子进程环境中，脚本才会用绑定挂载将临时文件映射到 `/etc/resolv.conf`，宿主机设置保持不变。

```sh
python3 tests/dns_load.py --profile geoip --clients 16 --per-client 1000 > dns-geoip.json
```

默认情况下，脚本生成一个包含 700,000 条地址范围的临时 CSV 数据库，IPv4 和 IPv6 各占一半。可以通过 `--geo-file /path/to/country.csv.gz` 指定本地 DB-IP 格式的 CSV 或 CSV.gz 文件。`DE` 和 `US` 各自至少需要两段 IPv4 地址和两段 IPv6 地址。JSON 中的 `geo_source` 和 `geo_rows` 分别表示数据来源和行数。数据准备和 Retriever 启动过程不计入测量时间。

客户端在四种协议上分别交替发送 A 和 AAAA 查询。Retriever 使用 `dns.mode: system`，对每次查询都向回环接口上的测试 UDP 服务器请求两种记录。脚本验证 `direct`、`proxy`、两种 IPv4/IPv6 混合组合以及 CIDR 规则优先于 GeoIP 的情况。混合组合采用 `proxy`。`upstream_with_warmup` 包含预热查询，因此每种协议下的每个地址族都应收到 `clients × (per_client + 1)` 次查询。

本地 DNS 服务器运行在负载生成器进程中，吞吐量受两个进程的性能影响。测量不包括外部网络、TLS 握手和 SNI 代理转发流量。

## 内置网站、HTTPS 和 VLESS

运行 [tests/transport.py](transport.py) 需要 Linux、已挂载的 `/proc`、Python 3.11 或更高版本、支持 TLS 1.3 和 X25519 的 OpenSSL、`unshare`、`ip`，以及创建用户和网络命名空间的权限。如果存在 `lo` 以外的网络接口，脚本会在隔离的网络命名空间中重新启动。包括 REALITY 目标和测试 HTTPS 服务在内，所有连接都使用回环接口。脚本在系统临时目录下创建私有子目录，保存临时密钥、证书和配置文件，并在正常退出时删除它们。

```sh
cargo build --locked --release
python3 tests/transport.py
python3 tests/transport.py --mode sites --mode https --profile full --json sites.json
python3 tests/transport.py --mode vision --mode reality --mode reality-vision --xray ./xray --sing-box ./sing-box
python3 tests/transport.py --binary ./retriever-linux-amd64 --profile full --json transport.json
```

默认使用 `target/release/retriever` 测试所有模式。可重复指定 `--mode` 选择部分模式。

- `sites` 遍历五个主题的三种语言页面上的链接，比较各个页面和资源（包括照片）的 GET 和 HEAD 响应，然后在同一端口验证需要认证的 CONNECT 请求。计时阶段轮换请求各个页面和资源，每次 GET 的响应内容必须与首次遍历时一致。
- `https` 测试 SOCKS5 → HTTPS CONNECT。其余模式通过本地 SOCKS5 测试 VLESS。`vless` 使用 TLS，`vision` 使用 TLS 加 Vision，`reality` 使用 REALITY，`reality-vision` 使用 REALITY 加 Vision。

每次传输都会新建连接、验证最终 HTTPS 服务的证书，并通过 POST 发送 256 KiB 数据。服务端校验收到的数据，客户端校验返回的 256 KiB。每组 Retriever 客户端与服务端之间的首次传输及网站遍历都在计时前完成。默认的 `smoke` 模式使用两个客户端，每个客户端发送两次请求。`full` 模式为每个主题和每种传输模式运行 16 个客户端，每个客户端发送 32 次请求。每个 Retriever 进程使用两个 Tokio 工作线程。

可通过 `--xray` 和 `--sing-box` 指定本地可执行文件路径。对于每个指定的程序和每种选定的 VLESS 模式，脚本还会分别以 Retriever 作为客户端和服务端各进行一次传输。建议使用 Xray-core 26.12.22 和 sing-box 1.14.11，方便比较结果。

[GitHub Actions](../.github/workflows/build.yml) 在打包前会分别在 Linux amd64 和 arm64 上运行 `smoke` 测试。构建过程下载 [Xray-core 26.12.22](https://github.com/XTLS/Xray-core/releases/tag/v26.12.22) 和 [sing-box 1.14.11](https://github.com/SagerNet/sing-box/releases/tag/v1.14.11) 的官方压缩包，解压前根据工作流中固定的 SHA-256 校验值核对文件。随后在仅含 `lo` 接口的隔离网络命名空间中额外执行 16 项互操作检查，覆盖四种 VLESS 组合、两个程序和两个通信方向。任何一项失败都会中止构建。Retriever 的镜像和发布包不包含 Xray-core 和 sing-box 的二进制文件。

JSON 报告包含各程序的版本、运行模式、请求数、传输字节数和各进程的 RSS 峰值（KiB）。计时结果还包含耗时、每秒请求数、每秒 MiB 数、延迟中位数和 P95（毫秒）。字节数包含双向传输的请求体和响应体。报告输出到标准输出或 `--json` 指定的文件。负载生成器和本地 HTTPS 服务都会影响吞吐量。[测试方法与结果](../docs/zh-CN/load-test.md)仅适用于回环接口。

测试 REALITY 时，脚本还会通过 Retriever 服务端向本地目标网站发送一个带有允许的 SNI 的 HTTPS 请求。客户端使用临时 CA 验证证书。使用其他 SNI 时，测试要求连接失败，并检查目标网站是否确实没有收到 TLS 握手请求。

## Telegram WEB

[本地测试](telegram_web_load.cjs)需要 Linux、Node.js 18+、OpenSSL、`ssh-keygen`、`ip` 和 `unshare`。脚本生成临时密钥，在仅启用回环接口的独立网络命名空间中运行 Retriever 和模拟数据中心，不会向 Telegram 网络发送流量。

```sh
cargo build --release --locked
node --test tests/telegram_web.cjs
node tests/telegram_web_load.cjs target/release/retriever
```

测试通过 HTTPS 加载桥接页面并模拟 WebView 接口。会话轮流使用同一入口的十个不同密钥。在 `https-lanes` 模式下，16 个会话各通过 SSH 同时打开 32 个流。接收端暂停读取 24 MiB 文件时，相邻流上的 1 KiB 消息应在 900 毫秒内收到回显。恢复后检查全部数据和通道关闭情况。`https` 模式下连续创建并删除 160 个会话。报告中的延迟仅适用于本地环境。
