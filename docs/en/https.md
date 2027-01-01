# A website and an HTTPS proxy on one port

[English](https.md) · [Русский](../https.md) · [简体中文](../zh-CN/https.md)

A browser opens the website at `https://proxy.example.org/`. Applications on the client machine connect to the local SOCKS5 listener at `127.0.0.1:1080`. For each TCP connection, the Retriever client establishes TLS with the same server, sends an authenticated HTTP CONNECT request and relays data over TLS. Only the client needs a SOCKS5 listener.

## Server

Serving a site requires TLS and `http.auth`, even on loopback. Set exactly one of `theme` or `directory` in `http.site`. On Windows, select a built-in theme with `http.site.theme`. Custom files via `http.site.directory` are supported on Linux and macOS. Omit this section to run the proxy without a site.

Both server examples use a domain in `PROXY_DOMAIN` and a password in `UPSTREAM_PASSWORD`. Automatic certificates require the domain to point to this server and TCP 443 to accept TLS-ALPN-01 challenges. For manual TLS, set `http.tls: {mode: manual, cert: /path/fullchain.pem, key: /path/key.pem}`.

On a [shared TLS port](configuration.md#shared-tls-port), `http.tls.domain` sets the proxy hostname, for example `proxy.example.org`. In `manual` mode, this field is required alongside `cert` and `key`. Clients connect using this name and include it in SNI.

### Built-in theme

The [proxy-theme.yaml](../../examples/configs/proxy-theme.yaml) and [proxy-theme.env](../../examples/configs/proxy-theme.env) examples select ceramics. Change the theme with `http.site.theme` or `RETR_HTTP__SITE__THEME`. Both the binary and the container image include the sites. No site directory mount is required.

```sh
retr check -c examples/configs/proxy-theme.yaml
retr run -c examples/configs/proxy-theme.yaml
```

| Theme | Site | Content | Calculator |
|---|---|---|---|
| `aggregates` | Grain Index | Sand, crushed stone and gravel | Layer volume |
| `timber` | Endgrain | Timber species and grain | Board volume |
| `ceramics` | Fallow Clay | Pottery and glazes | Wet diameter allowing for shrinkage |
| `native-plants` | Alder Fold | Perennials and border layouts | Plant count from spacing |
| `architectural-photo` | Oblique | Architectural photography | Print width |

The root `/` opens the English home page. English `/en/`, Russian `/ru/` and Simplified Chinese `/zh-CN/` are available. The language switcher preserves the current page. Each language has ten pages, including the home page, a catalogue at `/en/collection/` with four individual entries, a journal at `/en/journal/` with two articles and a calculator at `/en/tool/`. Only the language prefix changes between translations. Page paths end in `/` or `/index.html`.

All assets load from the same server. The five WebP cover images in the build total 463,302 bytes. The selected theme serves its image at `/cover.webp`, styles at `/site.css` and icon at `/favicon.svg`. Only the calculator uses JavaScript from `/tool.js`. Calculations run in the browser.

### Your own files

The [proxy-site.yaml](../../examples/configs/proxy-site.yaml) and [proxy-site.env](../../examples/configs/proxy-site.env) examples use `SITE_DIRECTORY` for the site path. From the repository root, `SITE_DIRECTORY=examples/site` serves the Retriever demo page.

```sh
retr check -c examples/configs/proxy-site.yaml
retr run -c examples/configs/proxy-site.yaml
```

Provide a dedicated directory with a readable [index.html](../../examples/site/index.html). Relative paths start at the process working directory. The working directory itself and its ancestors are forbidden. For containers, mount a separate read-only directory. Keep keys, ACME data and configuration outside the site. Retriever opens the directory at startup. Files inside it can be updated in place. Restart Retriever after replacing the directory itself.

A trailing `/` selects `index.html`. Supported assets include HTML, CSS, JS, MJS, TXT, JSON, webmanifest, SVG, PNG, ICO, JPEG, GIF, WebP, AVIF and WOFF/WOFF2 fonts. Hidden files, symbolic links and directory listings are unavailable.

### Access

Both kinds of site allow public `GET` and `HEAD` requests with paths such as `/assets/main.css`. HTTP CONNECT and forwarding absolute HTTP URLs require Basic authentication in `Proxy-Authorization` over TLS. For missing or incorrect credentials, a proxy serving a site returns `407 Proxy Authentication Required` with `Proxy-Authenticate: Basic realm="proxy"`. This response identifies the proxy. A website does not guarantee protection against detection by deep packet inspection (DPI).

A site configured as `REALITY_TARGET` has a separate [REALITY idle timeout](vless.md#reality). Retriever closes the relay after 60 seconds without traffic in either direction. This limit does not apply to ordinary HTTP CONNECT tunnels.

## Client

The [client configuration](../../examples/configs/proxy-via-https.yaml) uses `UPSTREAM_ADDRESS=proxy.example.org:443` and the same `UPSTREAM_PASSWORD`. The client and both server examples use the username `upstream`.

```sh
retr run -c examples/configs/proxy-via-https.yaml
```

For a private certificate authority, set `caFile` on the client to its PEM root certificate. This upstream trusts only the certificates in that file. The server certificate must cover the hostname or IP address in `address`.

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

To use HTTPS if [SSH](ssh.md) fails, list `https` after `ssh` in `upstreams`. Retriever chooses an upstream when establishing each connection. Long-lived streams stay on their selected upstream until closed. Applications must reconnect after a failure. TLS protects the connection between the two Retriever instances.
