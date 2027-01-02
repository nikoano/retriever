# 在 Retriever 中使用 SSH

[English](../en/ssh.md) · [Русский](../ssh.md) · [简体中文](ssh.md)

客户端既可以连接标准的 OpenSSH 服务器，也可以连接 Retriever 内置的 SSH 服务器。在 `upstreams` 中只需配置一个条目，镜像服务、两种代理和本地 TCP 隧道即可共用一个 SSH 连接池。要使用远程端口转发，请在负责监听该端口的 SSH 上游中配置转发规则。

TUI 和桌面端向导默认使用用户名 `retr` 和端口 `2222`。服务器默认在所有 IPv4 接口上监听 `0.0.0.0:2222`。YAML 中的 SSH 出口省略 `port` 时使用 `2222`。如果 OpenSSH 监听端口 22，需明确设置 `port: 22`。

在自动模式下，创建配置时向导会连接服务器并在登录前获取公钥。如果 `~/.ssh/known_hosts` 已有对应主机和端口的记录，公钥必须匹配。否则向导信任第一次收到的公钥。**首次连接时攻击者可能冒充服务器。** 如需独立验证，请提供已核实的公钥或 `known_hosts`。向导将公钥写入草稿的 `serverHostKey`。保存后，如果公钥变更，连接将被拒绝，需手动核实并替换。运行 `check` 无需联网。

## 密钥

客户端可以使用本机 SSH Agent（`agent: true`）。如果不使用 Agent，请在 `privateKey` 中指定客户端私钥文件路径，或在 `privateKeyContent` 中直接提供私钥文本。Retriever 服务器的主机私钥（`hostKey` 或 `hostKeyContent`）和获准连接的客户端公钥列表（`authorizedKeys` 或 `authorizedKeysContent`）也支持这两种方式。

对于通过配置提供的每个密钥或列表，必须且只能填写对应字段中的一个。值为空或同时设置文件路径和文本字段时，Retriever 会拒绝该配置。以下示例使用密钥文件。对于按照 [Linux 安装指南](install.md)安装的服务，请确保 `retriever` 用户有权读取这些文件。若要省去单独的密钥文件，请参阅[在 YAML 和环境变量中配置密钥](#在-yaml-和环境变量中配置密钥)。

```sh
sudo install -d -o retriever -g retriever -m 700 /var/lib/retriever/config/ssh
sudo -u retriever ssh-keygen -q -t ed25519 -N '' -f /var/lib/retriever/config/ssh/id_ed25519
```

客户端可通过 `privateKeyPassphrase` 使用带口令的私钥。例如，`privateKeyPassphrase: '${SSH_KEY_PASSPHRASE}'` 从环境变量读取口令。请勿将口令或私钥加入代码库或镜像。Retriever SSH 服务器的主机密钥仍需使用无口令密钥。

可设置 `agent: true` 使用本机 SSH Agent，此时应移除 `privateKey`、`privateKeyContent` 和 `privateKeyPassphrase`。Unix 下通过 `SSH_AUTH_SOCK` 连接，Windows 下使用本机 OpenSSH Agent。`check` 不会连接代理，请使用 `doctor` 或实际连接进行验证。仍需提供可信的服务器主机密钥。

## 使用现有的 OpenSSH 服务器

在客户端配置中填写现有 SSH 账户的用户名，并将公钥添加到服务器上该账户的 `authorized_keys` 中。`sshd_config` 和公钥上的选项都必须允许所需方向的 TCP 转发。代理和本地隧道需要本地转发，`reverse` 配置需要远程转发。`PermitOpen` 和 `PermitListen` 限制也会生效。详情请参阅 [sshd_config](https://man.openbsd.org/sshd_config)。

建议使用禁止交互式 shell 访问的专用转发账户。配置权限和网络限制时，请注意持有密钥的人可以通过 TCP 转发连接服务器能够访问的主机。

## 使用 Retriever 的 SSH 服务器

在服务器上创建与客户端目录权限相同的目录，并为主机单独生成一对密钥。

```sh
sudo install -d -o retriever -g retriever -m 700 /var/lib/retriever/config/ssh
sudo -u retriever ssh-keygen -q -t ed25519 -N '' -f /var/lib/retriever/config/ssh/host_ed25519
```

请按 OpenSSH 格式列出受信任的客户端公钥，每行一个。Retriever 不支持在公钥前添加选项。使用文件时，请将公钥列表保存到 `authorized_keys`。以下示例使用一个已验证的客户端公钥 `id_ed25519.pub` 配置新服务器。更新列表时，请保留所有仍需获准访问的公钥，因为 `install` 命令会替换整个文件。

```sh
sudo install -d -o root -g retriever -m 750 /etc/retriever/ssh
sudo install -o root -g retriever -m 640 id_ed25519.pub /etc/retriever/ssh/authorized_keys
```

```yaml
server:
  listen: "0.0.0.0:2222"
  username: relay
  hostKey: /var/lib/retriever/config/ssh/host_ed25519
  authorizedKeys: /etc/retriever/ssh/authorized_keys
  allowReverse: false
  gatewayPorts: false
```

用户名 `relay` 仅在 Retriever 内部使用，无需创建对应的 Linux 账户。服务器仅接受公钥认证，允许 TCP 转发，禁用 shell 访问、命令执行和 SFTP。更换密钥后请重启服务。

## 验证主机密钥

请事先通过可信渠道（如 VPS 控制台）获取服务器的主机公钥。使用 Retriever 时，请取上一节生成的 `host_ed25519.pub`。使用 OpenSSH 时，可在服务器上运行 `sshd -T` 查看配置的主机密钥路径，再获取对应的 `.pub` 文件。

每个 SSH 上游最多可指定以下一种方式来验证服务器身份。

- `knownHosts` 指定 `known_hosts` 文件的路径。
- `knownHostsContent` 直接接受相同格式的文本，每条记录开头都要包含主机地址。
- `serverHostKey` 为这个上游固定**一个**已验证的公钥，例如 `ssh-ed25519 AAAA... [comment]`。请填写 `.pub` 文件中的一行，不含主机名或端口。注释可省略。仅提供 `SHA256:…` 指纹无法完成验证。

如果三个字段都未设置，Retriever 会读取运行进程的账户下的 `~/.ssh/known_hosts`。通过安装程序安装的服务以 `retriever` 身份运行。如果文件不存在，或缺少与指定主机和端口匹配的记录，配置验证将失败。若服务器提供的密钥与受信任的密钥不符，客户端会拒绝连接。字段值为空会导致报错，且不会触发默认查找。直接从 YAML 启动不会将新密钥写入文件。

以下示例假定已验证的公钥保存在客户端的 `verified-host.pub` 中。这些命令为新安装的实例创建专用的 `known_hosts` 文件。与 Retriever 服务器上的 `authorized_keys` 一样，服务账户对该文件及其各级父目录都不得有写权限。如果目录可写，即便文件属于 `root`，服务也能将其替换。

```sh
printf '[ssh.example.org]:2222 ' > known_hosts
cat verified-host.pub >> known_hosts
sudo install -d -o root -g retriever -m 750 /etc/retriever/ssh
sudo install -o root -g retriever -m 640 known_hosts /etc/retriever/ssh/known_hosts
```

对于 22 端口，首个字段只需填写主机名或 IP 地址，例如 `ssh.example.org`，无需方括号和端口号。主机名或 IP 地址必须与 `host` 一致。每行填写一个公钥。

如果列表中任意记录带有 `@revoked` 或 `@cert-authority` 等 OpenSSH 标记，客户端会拒绝整个 `known_hosts` 列表，即使该记录属于其他主机。这条规则适用于 `knownHosts`、`knownHostsContent` 和默认文件。如果共享文件中有此类标记，请为 Retriever 单独准备一份已验证且仍有效的密钥列表。仅删除 `@revoked` 标记会导致客户端信任已吊销的密钥。

对于通过 `ssh-keyscan` 获取的密钥，请务必**先**使用 `ssh-keygen -lf` 逐一计算指纹，并与通过独立可信渠道获取的指纹进行比对，确认一致后再添加密钥。客户端会拒绝未知或已变更的主机密钥。目前不支持主机证书。

## 客户端配置

在以下示例中，两种代理都只允许本机访问。本地隧道将客户端的 15432 端口转发至 SSH 服务器自身的 5432 端口。可省略用不到的配置段。

```yaml
socks:
  listen: "127.0.0.1:1080"
http:
  listen: "127.0.0.1:3128"
tunnels:
  - listen: "127.0.0.1:15432"
    target: "127.0.0.1:5432"
upstreams:
  - type: ssh
    host: ssh.example.org
    port: 2222
    username: relay
    privateKey: /var/lib/retriever/config/ssh/id_ed25519
    knownHosts: /etc/retriever/ssh/known_hosts
```

以下命令验证配置并在前台运行客户端。如果客户端已作为服务运行，请先验证配置，再将 `run` 步骤替换为 `sudo retr restart`。

```sh
sudo -u retriever retriever check --config /etc/retriever/config.yaml
sudo -u retriever retriever run --config /etc/retriever/config.yaml
```

请在另一个终端运行以下命令测试两种代理。

```sh
curl -I --proxy socks5h://127.0.0.1:1080 https://example.org/
curl -I --proxy http://127.0.0.1:3128 https://example.org/
```

## 在 YAML 和环境变量中配置密钥

以 `Content` 结尾的字段接受保留原始换行符的文本，无需额外进行 Base64 编码。Retriever 在内存中解析文本，不会将密钥写入临时文件。在 YAML 中请使用字面量块（`|`）表示多行文本。利用 `${NAME}` 变量替换，可以避免将密钥本身写入 YAML 文件。

在客户端，`SSH_CLIENT_KEY` 存放客户端私钥，`SSH_SERVER_HOST_KEY` 存放取自 `.pub` 文件且已验证的服务器主机公钥。

```yaml
socks:
  listen: "127.0.0.1:1080"
upstreams:
  - type: ssh
    host: ssh.example.org
    port: 2222
    username: relay
    privateKeyContent: "${SSH_CLIENT_KEY}"
    knownHostsContent: |
      [ssh.example.org]:2222 ${SSH_SERVER_HOST_KEY}
```

在 Retriever 服务器上，`SSH_HOST_KEY_CONTENT` 存放主机私钥，`SSH_AUTHORIZED_KEYS_CONTENT` 存放客户端公钥，每行一个。

```yaml
server:
  listen: "0.0.0.0:2222"
  username: relay
  hostKeyContent: "${SSH_HOST_KEY_CONTENT}"
  authorizedKeysContent: |
    ${SSH_AUTHORIZED_KEYS_CONTENT}
```

以下命令无需 YAML 文件即可分别验证客户端和服务器配置。运行前，相应的 `SSH_*` 变量应已存在于进程环境中。客户端通过 `serverHostKey` 固定服务器的主机公钥。用单引号括起 `RETR_UPSTREAMS` 的值，可以防止 shell 展开 `${NAME}`。Retriever 会先解析数组，再将变量替换为密钥文本。

```sh
RETR_SOCKS__LISTEN=127.0.0.1:1080 RETR_UPSTREAMS='[{type: ssh, host: ssh.example.org, port: 2222, username: relay, privateKeyContent: "${SSH_CLIENT_KEY}", serverHostKey: "${SSH_SERVER_HOST_KEY}"}]' retriever check
```

在服务器端，双引号会保留环境变量值中的换行符。

```sh
RETR_SERVER__LISTEN=0.0.0.0:2222 RETR_SERVER__USERNAME=relay RETR_SERVER__HOST_KEY_CONTENT="$SSH_HOST_KEY_CONTENT" RETR_SERVER__AUTHORIZED_KEYS_CONTENT="$SSH_AUTHORIZED_KEYS_CONTENT" retriever check
```

在 Kubernetes 中，请使用 `env[].valueFrom.secretKeyRef` 为密钥变量赋值。请勿将私钥写入 ConfigMap、Git、容器镜像或命令行参数（包括 `--set`）。请限制对敏感信息和进程环境的访问。更换密钥后请重启进程或 Pod。

[配置示例](../../examples/configs/README.zh-CN.md)为三种场景提供了配套的 YAML 和 `.env` 文件，分别是固定主机公钥的客户端（`ssh-server-host-key`）、使用已知主机列表的客户端（`ssh-known-hosts-content`）以及内嵌密钥的服务器（`server-content`）。

## 远程端口转发

在 SSH 上游配置中，将 `reverse` 与 `knownHosts` 放在同一层级。

```yaml
reverse:
  - listen: "127.0.0.1:18080"
    target: "127.0.0.1:8080"
```

发往 SSH 服务器 18080 端口的连接会转发至客户端的 8080 端口。`listen` 必须包含 IP 地址和端口号。同一上游的各个 `listen` 端口号必须非零且互不重复。`target` 应填写主机名或 IP 地址以及 1 到 65535 之间的端口号，例如 `local.example:80` 或 `[::1]:8080`。`check` 会拒绝包含协议前缀或凭据的地址。

在 Retriever 服务器上，远程端口转发需要设置 `allowReverse: true`，默认仅允许监听回环地址。若要在外部网络接口上开放端口，还需设置 `gatewayPorts: true`，并在 `listen` 中填写接口的 IP 地址或 `0.0.0.0`。这样，所有能连接该端口的人都可以访问转发的服务。OpenSSH 遵循自身的 `GatewayPorts` 规则。

启用 `reverse` 后，即使设置了 `minConnections: 0`，Retriever 也会与这台服务器保持至少一个连接。远程端口属于指定的 SSH 服务器，发生故障时无法切换到其他上游。连接断开后，Retriever 会重新连接并再次注册远程端口。已中断的数据流需要客户端重新建立。

即使没有本地监听端口，也能使用 [`retriever health`](configuration.md#命令) 检查状态。该命令会确认每台配置了 `reverse` 的 SSH 服务器都已接受全部端口转发请求，且对应的 SSH 会话仍处于连接状态。客户端检测到断线后，检查会一直失败，直到远程端口重新注册成功。混合模式下还会检查本地监听端口。

运行检查时，请使用与 `retriever run` 相同的配置、Linux 用户和网络命名空间。客户端通过抽象 Unix 套接字报告状态，无需在磁盘上创建文件。检查不会建立新的 SSH 连接，也不会向 `target` 发送流量。请单独检查目标服务是否可用。

## 连接池

要调整连接池参数，可在与 `knownHosts` 相同的层级添加可选的 `pool` 配置段。以下是默认值。

```yaml
pool:
  minConnections: 0
  maxConnections: 16
  targetChannelsPerConnection: 8
  maxChannelsPerConnection: 128
  maxConcurrentHandshakes: 2
  maxQueue: 256
  idleTimeout: 5m
  timeout: 15s
```

- 每条 TCP 数据流占用一个通道。同一个 SSH 连接可以同时承载多个通道。
- 随着负载增长，连接池按每 `targetChannelsPerConnection` 个通道分配一个连接的比例计算目标连接数。按默认设置，100 个通道的目标连接数为 13，包含正在建立的连接。
- 连接池优先选择负载最低的连接。`maxConnections` 限制连接总数，`maxChannelsPerConnection` 限制每个连接的通道数。同时进行身份验证的连接数最多为 `maxConcurrentHandshakes`。
- `maxQueue` 限制等待分配通道的请求数。队列满后，该上游会立即对新请求返回错误。`timeout` 限制等待和打开通道的总时长。建立 SSH 连接的时长也受此值限制。
- 当连接数超过 `minConnections` 时，连接池会关闭连续空闲时间达到 `idleTimeout` 的多余连接。只要 TCP 数据流仍然打开，即使没有数据传输，通道也保持活跃。如果最小连接数为零且没有远程转发规则，连接池清空后的首个请求就需要等待建立新连接并完成认证。
- SSH 每隔 30 秒发送一次保活消息，以检测空闲连接是否断开。连接失败后，重试间隔为 1 到 32 秒。只有仍有连接需求或需要维持最小连接数时，连接池才会继续重试。

### 根据负载选择连接

当多个连接的通道数相同时，连接池优先选择延迟较低的连接。每个连接的延迟取成功打开通道的耗时和到 SSH 服务器的往返时间（RTT）中的较大值，单位为毫秒。若延迟相同，则依次优先选择上一个采样周期内吞吐量较低、本周期内累计传输字节数较少的连接。统计涵盖两个方向的流量和远程转发流量，分别在加密前和解密后计算字节数。

- RTT 根据 SSH 保活消息及其应答测得。额外探测仅针对存在已打开通道且最近一个采样周期内有流量的连接，最多每 15 秒探测一次。探测不会新建连接。通道打开耗时和 RTT 分别进行平滑处理，新测量值的权重为 25%。首次测量前，两个指标均为零。
- 如果繁忙连接的平滑 RTT 比该连接历史最低 RTT 的两倍还高出 5 毫秒以上，排队中的请求可以触发额外建立一个连接，连接总数仍受 `maxConnections` 限制。现有数据流继续使用原来的连接。
- 当现有连接已达到目标负载，且另一个会话正在认证时，请求可以等待最多两倍于实测延迟的时间，其中包括已经排队的时间。该等待阈值先限定在 25 至 100 毫秒之间，再以 `timeout` 的四分之一为上限。超过阈值后，请求可以使用超出目标通道数的空闲通道，但仍受 `maxChannelsPerConnection` 限制。
- 首次意外断开后可以立即恢复。若一分钟内再次断开，则暂停一秒后重试。后续每次断开都会使等待时间翻倍，最长为 32 秒。同一调度周期内断开的多个连接视为一次事件。由 `idleTimeout` 触发的正常关闭不计入。

### 测试连接池参数

[连接池测试](../../tests/ssh_pool.py)与负载生成器的[网络隔离要求](../../tests/load.zh-CN.md#网络隔离)相同。测试在同一个进程中运行 SSH 客户端、SSH 服务器、HTTP 代理和镜像服务。首先由一个客户端打开首个通道，随后 32 个客户端分别建立 HTTP CONNECT 隧道，并保持连接直到最后一条隧道建立。每次传输都会检查本地镜像服务对 `GET /v2/` 的响应。暂停一段时间后，再次发起同样一批并发请求。

```sh
cargo build --release --locked
for target in 4 8 16; do
  python3 tests/ssh_pool.py --target "$target"
done
python3 tests/ssh_pool.py --pause 60
python3 tests/ssh_pool.py --idle 2
```

下表列出在 Linux amd64 上通过回环接口运行三次测试的中位数，两批请求之间暂停一秒。每批请求的耗时以收到最后一条 CONNECT 确认为准。峰值 RSS 涵盖整个进程。对比的两个版本分别为 0.1.4 和采用自适应连接选择策略的本地构建版本。

| 版本 | 每个连接的目标通道数 | 第二批请求的会话数 | 首个通道，毫秒 | 32 个通道，毫秒 | 第二批请求，毫秒 | 峰值 RSS，MiB |
|---|---:|---:|---:|---:|---:|---:|
| 0.1.4 | 4 | 8 | 1.59 | 20.40 | 5.82 | 11.53 |
| 0.1.4 | 8 | 4 | 1.48 | 19.07 | 5.84 | 11.15 |
| 0.1.4 | 16 | 2 | 1.59 | 16.06 | 5.66 | 10.92 |
| 自适应 | 4 | 8 | 1.64 | 20.11 | 5.81 | 11.84 |
| 自适应 | 8 | 4 | 1.53 | 20.25 | 5.99 | 11.41 |
| 自适应 | 16 | 2 | 1.83 | 19.49 | 5.56 | 11.00 |

在另一次采用默认设置的测试中，暂停 60 秒后，四个会话全部可用。设置 `idleTimeout: 2s` 后，这些会话在一秒后又处理了一批请求，随后在空闲四秒内全部关闭。默认设置保持不变，最小连接数为零，空闲超时为五分钟，每个连接的目标通道数为八。采用这些设置时，间隔较短的多批请求可以复用连接，32 个通道分布在四个会话上。本次测试中，将目标设为 16 可缩短等待时间，但此时仅有两个会话，任一会话断开都会中断更多数据流。短时间的本地回环测试无法衡量自适应策略在拥塞的远程网络中的效果。

在针对 0.3.0 发布版单独进行的测试中，按默认设置打开首个通道耗时 1.55 毫秒。32 个并发通道全部打开耗时 15.67 毫秒。60 秒后，四个会话仍然可用，下一批请求耗时 7.99 毫秒。使用 `--idle 2` 时，连续四秒没有请求后，连接池中的连接数降至零。

### SSH 库版本

在 `russh` 0.67.1 中，本地关闭通道后，该通道的状态仍会留在内存中，直到 SSH 连接结束。为了复用连接，库必须正确处理对端的 `CHANNEL_CLOSE` 应答。因此，Cargo 将依赖固定在 [PR 887](https://github.com/Eugeny/russh/pull/887) 中的提交 `f176bac20df1784bd44affed9a9d2d268a4dea88`。首次构建时，Cargo 会从 GitHub 下载此依赖。二进制文件在运行时无需访问 GitHub。

切换到该库的正式发布版本时，请运行 `locally_closed_channels_finish_on_one_connection`，并使用长时间保持的 SSH 连接重新进行负载测试。
