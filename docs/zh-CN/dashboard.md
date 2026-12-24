# 统计面板

[English](../en/dashboard.md) · [Русский](../dashboard.md) · [简体中文](dashboard.md)

统计面板默认关闭。添加 `dashboard` 配置段会打开独立的只读端口。一个页面展示进程中的所有入站、路由和出口。页面不依赖外部资源，支持简体中文、英语和俄语，可切换浅色和深色主题。[Prometheus](metrics.md) 端口单独配置。

[Retriever Desktop](../../desktop/README.zh-CN.md) 可在原生窗口中显示内置实例的统计信息，无需开放 Web 端口。`history` 不影响桌面版的历史记录。

## 启用

在 YAML 顶层添加以下配置，然后在浏览器中打开 `http://127.0.0.1:9091/stats`。

```yaml
dashboard:
  listen: 127.0.0.1:9091
  refreshInterval: 5s
  history: 24h
```

环境变量文件中的等效配置如下。

```sh
RETR_DASHBOARD__LISTEN=127.0.0.1:9091
RETR_DASHBOARD__REFRESH_INTERVAL=5s
RETR_DASHBOARD__HISTORY=24h
```

四台 SSH 服务器的完整示例见 [YAML](../../examples/configs/multi-ssh.yaml) 和 [ENV](../../examples/configs/multi-ssh.env)。同时使用 SOCKS5、HTTP、HTTPS、TCP 隧道和监控的示例见 [YAML](../../examples/configs/multi-mixed.yaml) 和 [ENV](../../examples/configs/multi-mixed.env)。

## 访问控制

`127.0.0.1` 将访问限制在本机网络命名空间内。通过容器网络接口或 Kubernetes Service 访问时可指定 `0.0.0.0:9091`。如果省略 `auth`，所有能连接该端口的人都能查看统计数据。启用 [Hub](management.md) 后，如果面板监听非回环地址，则必须设置 `dashboard.auth.password`，仅设置用户名不够。能够访问面板的人可查看所有已连接代理端的统计数据。Hub 使用独立端口和代理端令牌接收报告。请限制网络访问。面板展示路由名称、监听地址、连接状态和流量，请勿在名称中使用敏感信息。面板不提供认证凭据、远程服务器地址或完整配置。

| `dashboard.auth` 设置 | HTTP Basic |
|---|---|
| 省略或 `{}` | 无需认证 |
| 仅 `password` | 必须提供密码，用户名任意，也可以为空 |
| 仅 `username` | 必须提供指定的用户名和空密码。此模式无法保护机密数据 |
| 同时指定 `username` 和 `password` | 两项都必须匹配 |

显式设置的空值无效。环境变量为 `RETR_DASHBOARD__AUTH__USERNAME` 和 `RETR_DASHBOARD__AUTH__PASSWORD`。HTTP Basic 本身不加密数据。以下 HTTPS 示例使用已有证书，密码来自环境变量。

```yaml
dashboard:
  listen: 0.0.0.0:9091
  auth:
    username: monitor
    password: ${DASHBOARD_PASSWORD}
  tls:
    mode: manual
    cert: /certs/fullchain.pem
    key: /certs/key.pem
```

## 页面和 JSON

仅支持 `GET` 和 `HEAD`。`/` 重定向至 `/stats`，`/stats.json` 返回当前计数和所选时段的历史记录。三个端点采用相同的访问规则。可以通过 [Telegram](telegram.md) 管理本地服务。使用临时配置时，页面会显示提示，JSON 中会出现 `temporary: true`。

```sh
curl -fsS 'http://127.0.0.1:9091/stats.json?range=1h'
```

- `refreshInterval` 指定浏览器轮询间隔，允许范围为 `1s` 到 `24h`，默认为 `5s`。`history` 限制历史记录保留时间，范围为 `1s` 到 `24h`，默认为 `24h`。设为 `0s` 则只保留当前指标。
- `range` 可选择 `1m`、`5m`（默认）、`1h` 或 `24h`。前两种每秒聚合一次，小时图每 15 秒聚合一次，全天图每 5 分钟聚合一次。范围受 `history` 设置和已采集数据的限制。
- 收发速度以字节每秒为单位。CPU 100% 表示占用一个逻辑核心。RSS 表示进程的常驻内存。本地数据每秒更新一次，历史记录保存在有容量上限的内存环形缓冲区中，进程重启后清空。
- `idle` 表示尚无数据或 [SSH 连接池](ssh.md) 空闲且没有会话。`ok` 表示存在打开的 SSH 会话或上一次连接成功。`error` 表示连接失败，`backoff` 表示连接失败后正在等待重试。每个 SSH 连接池都显示各个会话、通道、延迟和流量。
- 入站和出口统计同一传输的不同方向，请勿重复相加。面板还显示 DNS、UDP 和镜像缓存统计。每分钟从磁盘读取一次证书到期日期。

## 在 Hub 上选择实例

在同一进程中启用 `dashboard` 和 `management.hub`。代理端只需配置 `management.agent`，无需开放自己的面板。在 `/stats` 页面展开**实例**，选择**本地 Hub** 或代理端名称。列表显示状态、操作系统、版本和距上次报告的时间。面板展示所选实例的指标。代理端停止上报后，页面仍会显示上次报告并提示数据可能已过时。

省略 `instance` 时，接口返回本地数据及包含代理端摘要的 `instances` 数组。选择代理端时，使用 `management.hub.clients` 中区分大小写的名称。以下示例选择 `home-pc`。

```sh
curl -fsS 'http://127.0.0.1:9091/stats.json?instance=home-pc&range=1h'
```

| 代理端状态 | 含义 |
|---|---|
| `never` | 尚未收到报告。JSON 中 `current` 为 `null`，不含计数器 |
| `online` | 代理端报告有活动 |
| `idle` | 代理端报告处于空闲状态 |
| `stale` | 连续两个报告周期未收到新报告 |
| `offline` | 代理端报告已停止或连续三个周期未上报。禁用 SSH 连接池唤醒时，长时间未上报仍显示 `stale` |

如果代理端达到详细数据上限，面板会提示报告不完整。此类报告的 JSON 中包含 `partial: true`。例如，列出的 SSH 会话数量可能少于实际打开的会话总数。

`lastSeenSecs` 表示距 Hub 上次收到报告的秒数。刷新页面不会触发新报告。图表保留每个周期的最后一次采样，采样间隔过长时会留出空白。代理端重启时历史记录会重置。设置 `dashboard.history: 0s` 后，即使 Hub 保留采样，面板和 JSON 接口也不会显示历史数据。未知名称返回 HTTP 404，重复的 `instance` 或 `range` 参数返回 HTTP 400。切换入口时保留 Agent 的运行时间和历史记录。更改 Hub 地址、令牌或角色后开始新的报告序列。
