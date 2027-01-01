# 在同一端口提供网站和 HTTPS 代理

[English](../en/https.md) · [Русский](../https.md) · [简体中文](https.md)

浏览器可以直接访问 `https://proxy.example.org/`。客户端上的应用连接本机的 SOCKS5 端口 `127.0.0.1:1080`。对于每个 TCP 连接，Retriever 客户端都会与同一台服务器建立 TLS 连接，发送带身份验证的 HTTP CONNECT 请求，并在 TLS 中转发数据。服务器无需开放 SOCKS5 端口。

## 服务器

启用网站时，即使只监听回环地址，也需要配置 TLS 和 `http.auth`。`http.site` 中必须且只能设置 `theme` 和 `directory` 其中之一。Windows 仅支持通过 `http.site.theme` 选择内置主题。Linux 和 macOS 还支持通过 `http.site.directory` 指定自定义网站目录。仅运行代理时可以省略整个网站配置节。

两个服务器示例都使用 `PROXY_DOMAIN` 指定域名，并通过 `UPSTREAM_PASSWORD` 设置密码。自动签发证书要求域名指向此服务器，并允许通过 TCP 443 完成 TLS-ALPN-01 验证。手动配置证书时可设置 `http.tls: {mode: manual, cert: /path/fullchain.pem, key: /path/key.pem}`。

[共用 TLS 端口](configuration.md#共用-tls-端口)时，`http.tls.domain` 指定代理域名，例如 `proxy.example.org`。在 `manual` 模式下，除 `cert` 和 `key` 外还需要此字段。客户端使用该域名连接并在 SNI 中发送它。

### 内置主题

[proxy-theme.yaml](../../examples/configs/proxy-theme.yaml) 和 [proxy-theme.env](../../examples/configs/proxy-theme.env) 示例默认选用陶艺主题。通过 `http.site.theme` 或 `RETR_HTTP__SITE__THEME` 可以切换主题。二进制文件和容器镜像均包含网站资源，无需挂载网站目录。

```sh
retr check -c examples/configs/proxy-theme.yaml
retr run -c examples/configs/proxy-theme.yaml
```

| 主题 | 网站 | 内容 | 计算器 |
|---|---|---|---|
| `aggregates` | Grain Index | 砂、碎石与砾石 | 铺层体积 |
| `timber` | Endgrain | 木材种类与纹理 | 木板体积 |
| `ceramics` | Fallow Clay | 陶器与釉色 | 考虑收缩率的湿坯直径 |
| `native-plants` | Alder Fold | 多年生植物与花境布局 | 根据株距估算株数 |
| `architectural-photo` | Oblique | 建筑摄影 | 印刷宽度 |

访问根路径 `/` 会打开英文首页。网站提供英语 `/en/`、俄语 `/ru/` 和简体中文 `/zh-CN/` 版本。切换语言时保留当前页面。每种语言有十个页面，包括首页、目录 `/zh-CN/collection/` 和四个独立条目、文章区 `/zh-CN/journal/` 和两篇文章，以及计算器 `/zh-CN/tool/`。不同语言的路径只有语言前缀不同。页面路径以 `/` 或 `/index.html` 结尾。

所有资源均从同一服务器加载。构建中五张 WebP 封面图共占 463,302 字节。所选主题通过 `/cover.webp` 提供封面图，样式表位于 `/site.css`，图标位于 `/favicon.svg`。只有计算器使用 `/tool.js` 中的 JavaScript，计算在浏览器中完成。

### 自定义文件

[proxy-site.yaml](../../examples/configs/proxy-site.yaml) 和 [proxy-site.env](../../examples/configs/proxy-site.env) 示例通过 `SITE_DIRECTORY` 指定网站目录。在仓库根目录运行时，设置 `SITE_DIRECTORY=examples/site` 即可展示 Retriever 演示页面。

```sh
retr check -c examples/configs/proxy-site.yaml
retr run -c examples/configs/proxy-site.yaml
```

请使用单独的目录，并确保 [index.html](../../examples/site/index.html) 可读。相对路径从进程的工作目录开始解析。工作目录及其上级目录均不可作为网站目录。容器应单独以只读方式挂载网站目录。密钥、ACME 数据和配置文件应保存在网站目录之外。Retriever 在启动时打开目录。目录内的文件可以直接更新。替换整个目录后需要重启 Retriever。

以 `/` 结尾的路径会返回对应目录下的 `index.html`。支持 HTML、CSS、JS、MJS、TXT、JSON、webmanifest、SVG、PNG、ICO、JPEG、GIF、WebP、AVIF 及 WOFF/WOFF2 字体。隐藏文件、符号链接和目录列表均不可访问。

### 访问权限

两种网站均只允许匿名访问路径形如 `/assets/main.css` 的 `GET` 和 `HEAD` 请求。HTTP CONNECT 和绝对 HTTP URL 的转发需要在 TLS 连接中通过 `Proxy-Authorization` 发送 Basic 认证信息。缺少凭据或凭据错误时，启用网站的代理会返回 `407 Proxy Authentication Required` 和响应头 `Proxy-Authenticate: Basic realm="proxy"`。这一响应会表明服务器具有代理功能。启用网站无法保证避开深度包检测（DPI）。

`REALITY_TARGET` 指定的网站采用独立的 [REALITY 空闲超时](vless.md#reality)。双向均无数据传输达到 60 秒后，Retriever 会关闭转发连接。此限制不适用于普通 HTTP CONNECT 隧道。

## 客户端

[客户端配置](../../examples/configs/proxy-via-https.yaml) 使用 `UPSTREAM_ADDRESS=proxy.example.org:443` 以及与服务器相同的 `UPSTREAM_PASSWORD`。客户端与两个服务器示例的用户名均为 `upstream`。

```sh
retr run -c examples/configs/proxy-via-https.yaml
```

如果服务器证书由私有 CA 签发，请在客户端通过 `caFile` 指定该 CA 的 PEM 根证书。此上游只信任该文件中的证书。服务器证书必须包含 `address` 中的主机名或 IP 地址。

```yaml
socks:
  listen: 127.0.0.1:1080
upstreams:
  - type: https
    address: proxy.example.org:443
    caFile: /etc/retriever/ca.pem
    auth:
      username: upstream
      password: ${UPSTREAM_PASSWORD}
```

如需在 [SSH](ssh.md) 连接失败时改用 HTTPS，可在 `upstreams` 中将 `https` 排在 `ssh` 之后。Retriever 在建立每个连接时选择上游。长连接会一直使用原上游直至关闭，连接中断后应用需要重新连接。TLS 保护两个 Retriever 实例之间的连接。
