# Prometheus 指标

[English](../en/metrics.md) · [Русский](../metrics.md) · [简体中文](metrics.md)

Retriever 默认不暴露指标。配置 `metrics` 后，Retriever 会单独监听一个 HTTP 端口，在 `/metrics` 路径上接受 GET 和 HEAD 请求。成功响应包含 `Cache-Control: private, no-store`。在 [YAML 示例](../../examples/configs/metrics.yaml)中，镜像服务和指标端点均只允许本机访问。也可使用[环境变量文件](../../examples/configs/metrics.env)配置。

启用 [Telegram 机器人](telegram.md) 后，即使没有 `metrics` 配置，Retriever 也会在内存中统计各项计数。机器人本身不会开启 Prometheus 端口。进程重启或通过机器人切换服务配置后，计数器归零。

```yaml
mirror:
  listen: 127.0.0.1:8080
  publicUrl: http://127.0.0.1:8080
  auth:
    password: ${MIRROR_PASSWORD}
metrics:
  listen: 127.0.0.1:9090
  auth:
    username: prometheus
    password: ${METRICS_PASSWORD}
upstreams:
  - type: direct
```

在环境中分别设置镜像服务的密码 `MIRROR_PASSWORD` 和 Prometheus 的密码 `METRICS_PASSWORD`。两者应使用不同的密码。然后在仓库根目录执行以下命令。

```sh
retriever check -c examples/configs/metrics.yaml
retriever run -c examples/configs/metrics.yaml
```

在另一个终端中使用 curl 检查指标端点。curl 会提示输入 `prometheus` 账号的密码。

```sh
curl -fu prometheus http://127.0.0.1:9090/metrics
```

监听地址由 IP 地址和端口组成。也可以通过 `RETR_METRICS__LISTEN=127.0.0.1:9090`、`--set metrics.listen=127.0.0.1:9090` 或 `--metrics-listen 127.0.0.1:9090` 设置该地址。IPv6 地址需用方括号括起，例如 `--metrics-listen '[::1]:9090'`。

监听回环地址时，HTTP Basic 认证可选。监听其他地址时，必须通过 `metrics.auth.username` 和 `metrics.auth.password` 设置用户名和密码。`--no-auth` 只对镜像服务生效。远程采集时，请将访问范围限定在监控网络内，并在 `metrics.tls` 中按 HTTP 代理的方式[配置 TLS](configuration.md#镜像服务与-tls)。HTTP Basic 本身不会加密密码。

## 采集配置

以下 [Prometheus 配置](https://prometheus.io/docs/prometheus/latest/configuration/configuration/)适用于两个进程在同一主机、同一网络命名空间内运行的场景。文件 `/etc/prometheus/retriever.password` 应保存 `METRICS_PASSWORD` 的值，并允许 Prometheus 服务读取。

```yaml
scrape_configs:
  - job_name: retriever
    scrape_interval: 15s
    metrics_path: /metrics
    basic_auth:
      username: prometheus
      password_file: /etc/prometheus/retriever.password
    static_configs:
      - targets: ["127.0.0.1:9090"]
```

如果 Prometheus 已占用 9090 端口，可用 `--metrics-listen 127.0.0.1:9091` 启动 Retriever，并同步修改 `targets` 和 curl 命令中的端口。

## 指标说明

以 `_total` 结尾的计数器从服务启动时开始累加。其他指标反映当前状态。`service` 标签的取值包括 `socks`、`http`、`mirror`、`tunnel`、`ssh`、`sni` 和 `vless`。采集指标的请求不计入客户端连接数。只有启用磁盘缓存后才会提供 `cache_*` 指标。

从 0.8.0 起，[VLESS 出口指标](vless.md)中原先的 `transport="vless"` 由 `vless-tls`、`vless-tls-vision`、`vless-reality` 或 `vless-reality-vision` 取代。Telegram 也会显示相同的名称。可用 `transport=~"vless-.*"` 匹配全部四种模式。入站连接仍使用 `service="vless"`。

[SmartDNS](smart-dns.md) 的 DNS 计数器汇总 UDP、TCP、DoT 和 DoH 查询。Retriever 与目标网站建立连接后才会将其计入 `service="sni"`。一次 DNS 应答可能对应多个连接，也可能没有后续连接。

| 名称 | 含义 |
|---|---|
| `retriever_connections_total` | 客户端累计连接数。 |
| `retriever_connections_active` | 当前打开的客户端连接数。 |
| `retriever_connection_errors_total` | 处理连接时发生的错误次数。HTTP 响应状态码单独统计。 |
| `retriever_received_bytes_total` | 从客户端读取的字节数。 |
| `retriever_sent_bytes_total` | 发送给客户端的字节数。 |
| `retriever_http_responses_total` | HTTP 代理和镜像服务的响应数，按状态码类别统计。`code` 的取值从 `1xx` 到 `5xx`。 |
| `retriever_dns_queries_total` | 已处理的 SmartDNS 查询数。 |
| `retriever_dns_proxied_total` | 根据代理规则在本地生成的 DNS 应答数，包括未配置对应地址族时的空应答以及 HTTPS/SVCB 查询的空应答。 |
| `retriever_dns_failures_total` | 返回 `SERVFAIL` 的 SmartDNS 应答数。 |
| `retriever_udp_associations` | 当前已建立的 SOCKS5 UDP 关联数。 |
| `retriever_upstream_udp_associations_total` | 通过 `direct` 或 `socks5` 出口尝试建立 UDP 关联的次数。`result` 的取值为 `success` 或 `error`。 |
| `retriever_udp_datagrams_total` | 按方向统计的 UDP 转发数据报数量。`direction` 的取值为 `to_target` 或 `to_client`。 |
| `retriever_udp_bytes_total` | 按相同方向统计的 UDP 有效载荷字节数，不含 SOCKS5 报头。 |
| `retriever_upstream_dials_total` | 按出口和传输方式统计的目标连接尝试次数。`result` 的取值为 `success` 或 `error`。 |
| `retriever_upstream_last_dial_success` | 通过该出口连接目标的最近一次结果。成功为 1，失败为 0，首次尝试前为 `NaN`。不含 Telegram 请求、列表刷新及 GeoIP 下载。 |
| `retriever_upstream_backoff` | 与代理本身（SOCKS5、HTTP、HTTPS 或 VLESS）建立 TCP 连接失败后，Retriever 会跳过该出口 5 秒，此期间为 1，其余时间为 0。最后一个出口始终不会被跳过。 |
| `retriever_ssh_connections` | SSH 连接池中已建立的连接数。 |
| `retriever_ssh_handshakes` | 正在建立的 SSH 连接数。 |
| `retriever_ssh_channels` | 活动的 SSH 通道数。 |
| `retriever_ssh_queued` | SSH 连接池中排队等待的请求数。 |
| `retriever_ssh_disconnects_total` | SSH 连接意外中断的次数。 |
| `retriever_ssh_failures_total` | SSH 握手失败的次数。 |
| `retriever_ssh_rtt_seconds` | 平滑后的往返时延，单位为秒。无样本时为 0。 |
| `retriever_ssh_channel_open_seconds` | 平滑后的通道打开耗时，单位为秒。无样本时为 0。 |
| `retriever_cache_lookups_total` | 并发下载协调完成后统计的缓存查询次数。`result` 的取值为 `hit` 或 `miss`。 |
| `retriever_cache_files` | 已完整写入缓存的对象数。 |
| `retriever_cache_bytes` | 缓存占用的字节数，包括为写入预留的空间。 |
| `retriever_cache_pending` | 正在写入的缓存条目数。 |

`upstream` 标签表示出口在 `upstreams` 列表中的序号，从 1 开始。调整列表顺序后，同一个序号可能指向不同的出口。采集指标不会发起探测连接，也不会阻止空闲 SSH 会话关闭。即使出口本身工作正常，某个目标不可达也可能使 `retriever_upstream_last_dial_success` 的值变成 0。
