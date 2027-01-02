# Retriever Desktop

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

Retriever Desktop is a native Rust application built with GPUI Kit. One window manages local proxies, [DNS](../docs/en/smart-dns.md), a [package and image mirror](../docs/en/routing.md), TCP tunnels and an SSH server. It displays ports, upstreams, traffic and charts without opening a web dashboard.

<p align="center">
	<a href="../assets/screenshots/en/desktop-home.webp"><img src="../assets/screenshots/en/desktop-home.webp" width="720" alt="Desktop overview with SOCKS5, HTTP and mirror listeners and their upstream"></a>
</p>

<details>
<summary><strong>Desktop screenshots</strong></summary>

**Traffic and connections**

<p align="center">
	<a href="../assets/screenshots/en/desktop-stats.webp"><img src="../assets/screenshots/en/desktop-stats.webp" width="720" alt="Retriever Desktop on Linux showing traffic over the last minute and active connections by listener"></a>
</p>

**Profiles and setup wizard**

<p align="center">
	<a href="../assets/screenshots/en/desktop-profiles.webp"><img src="../assets/screenshots/en/desktop-profiles.webp" width="48%" alt="Saved Desktop profiles and connection import"></a>
	<a href="../assets/screenshots/en/desktop-wizard.webp"><img src="../assets/screenshots/en/desktop-wizard.webp" width="48%" alt="Desktop setup wizard with connection templates"></a>
</p>

</details>

## Installation

Choose a `retriever-desktop-` file for your platform in [GitHub Releases](https://github.com/nikoano/retriever/releases). Some releases omit macOS packages. On a Mac, choose the latest stable release with a `.dmg` for your processor (`amd64` for Intel, `arm64` for Apple Silicon). Before starting it, [verify its signature](../SECURITY.en.md) with the selected release tag and the exact file name as `asset`.

| Platform | Getting started |
|---|---|
| Windows x64 | Install `retriever-desktop-windows-amd64.msi` for the current user in `%LOCALAPPDATA%\Programs\Retriever` or run `retriever-desktop-windows-amd64-portable.exe` without installation. |
| Linux amd64 and arm64 | Install the `.deb` or `.rpm` with the system package manager. Give the AppImage execute permission, e.g. `chmod +x retriever-desktop-linux-amd64.AppImage`. If FUSE is unavailable, run the file with `--appimage-extract-and-run`. |
| macOS Intel and Apple Silicon | Open the `.dmg`, drag `Retriever.app` to Applications and start it there. Builds use ad hoc signing without Apple Developer ID or notarization. Gatekeeper may block the launch. |

**Switching from EXE to MSI.** Updaters before 0.16.1 look for the old EXE. Turn off launch at login, quit from the tray, uninstall the old Retriever Desktop through Windows Installed apps and **choose No to keep your data**. Install the verified MSI and re-enable launch at login if needed. Portable users can skip the uninstall step.

The MSI shows the version and folder before installation and both versions before an upgrade. Run the same package again to repair or uninstall. The last step offers to launch the app.

Linux requires X11 or XWayland, a Vulkan driver, a compatible glibc and an unlocked Secret Service keyring in the user session to save profiles. The tray icon needs a StatusNotifierItem host.

Use `--version` or `-V` to print the Desktop version. Unknown, incomplete or conflicting arguments now produce an error before the main window opens.

## Your first SSH proxy

1. Choose **Setup → Proxy over SSH**. An [existing OpenSSH server](../docs/en/ssh.md) works if your account permits key authentication and TCP forwarding to the required destinations.
2. Enter the host, port and username. **Import host** reads `HostName`, `Port`, `User` and `IdentityFile` for an exact alias in `~/.ssh/config`. It skips `Include`, `Match` and external commands. Defaults are `retr` and `2222`.
3. Select a private key file, paste its text or use SSH Agent. Automatic mode retrieves and pins the first server key in the draft. The first connection may be intercepted. For independent verification, supply a trusted public key or provide `known_hosts` as a file or text.
4. Keep the ports you need. The defaults are SOCKS5 at `127.0.0.1:1080` and HTTP at `127.0.0.1:3128`. Clear a field to omit that port.
5. Choose **Review YAML**, **Validate** and **Save**. Start the profile and set the local proxy address in your client. YAML validation alone cannot confirm connectivity. Network diagnostic results appear in the activity log.

Use **Extend draft** to add another route. Several local ports can share an SSH upstream while another uses an external SOCKS5 proxy. Set the mirror URL in each package client. Each process supports one mirror and one SmartDNS service. See the [YAML reference](../docs/en/configuration.md) and [examples](../examples/configs/README.en.md).

To allow other devices to connect, bind to a network interface. Review authentication, TLS, allowed networks and firewall rules first. Windows requires a specific address for plain DNS and supports built-in HTTP site themes. A reverse tunnel opens a port on the remote SSH server subject to its forwarding policy.

For the first connection, enter the host and port, leave the host key fields blank and click **Verify fingerprint**. Compare SHA-256 with the fingerprint supplied by the administrator through a separate channel. Confirm to pin the public key in `serverHostKey`. This step sends no login credentials.

## Statistics

Open **Statistics** with a running profile. The cards show current transfer rates, active connections and errors. Traffic, connections, CPU and RSS charts cover 1 minute, 5 minutes, 1 hour or 24 hours. Samples are grouped into 1-second buckets for both minute ranges, 15-second buckets for an hour and 5-minute buckets for a day. A line appears after two points. 100% CPU represents one logical core.

Scroll down for listeners, upstreams, SSH queues, channel opening times and individual sessions with their age, RTT and traffic. TLS certificate expiry is read from disk once a minute. SmartDNS, UDP and mirror cache counters follow. Listener and upstream traffic measure opposite sides of the same transfer. Adding them would count traffic twice.

History stays in memory until the embedded instance stops. The [web dashboard](../docs/en/dashboard.md) is optional. Its `dashboard.history` setting applies only to the web dashboard.

## Tools

- Click an upstream name under **External IP**. Retriever sends a request to `https://api64.ipify.org/` through the selected upstream on demand. It shows the address seen by that service and the response time.
- Copy examples for sh, PowerShell, Git, curl, Docker, npm, pip, Gradle and Maven without passwords. **Launch application** sets `ALL_PROXY` for SOCKS5 or `HTTP_PROXY` and `HTTPS_PROXY` for HTTP(S) in the selected process. The application must support these variables. Supply credentials in the application if required.
- Save the Wi-Fi SSID to associate a profile with a network. When associations exist, Retriever asks the OS for the current network name every 20 seconds. Joining a known network selects its profile and preserves the running or stopped state. Automatic selection pauses during a temporary session. Different networks can use the same SSID, so a name alone cannot establish trust.

On Windows, Retriever reads the current network name using the Native Wi-Fi API. Windows may request [location access](https://learn.microsoft.com/en-us/windows/win32/nativewifi/wi-fi-access-location-changes). If access is denied or the SSID cannot be read as UTF-8 text, automatic switching is unavailable. You can still select a profile manually.

## Dev tools

Open **Dev tools** and choose a tool. External URLs work without Hub, Agent or a running profile. Buttons for the current profile copy listener addresses. Keep the corresponding service running if a client uses a local port.

1. Choose **Detect** to check `PATH` and configuration locations. Override the executable and the directory or file independently. **Save paths** stores these in Desktop. If the client supports a path override, run the suggested PowerShell or sh command in the desired session or configure the same path in your client. Desktop leaves environment variables and projects untouched.
2. Enter the mirror origin, proxy URL or both. Use separate fields for credentials and separate exceptions with commas. A blank URL skips that setting. The shared mirror uses the `reader` login.
3. **Test addresses** reads the start of a sample mirror response and separately checks Maven Central through the proxy from the Desktop computer. **Run --version** starts the selected executable. You can preview and apply settings before installing the tool.
4. Choose **Review changes** and verify paths and values. Opt into each replacement. Select related Java proxy fields and Maven entries together. After confirmation Desktop checks for intervening edits and replaces each file atomically. Client files may store passwords in plain text. Restrict file access.
5. **Undo** previews the reverse changes. Encrypted Desktop settings hold form values and one latest backup per tool. Later edits are preserved and manually changed fields are skipped. Resetting Desktop deletes backups and leaves tool files in place.

**Current settings** shows file paths, current connection settings and proposed values. Desktop reads the files again when the client, path or Docker daemon changes. Passwords and tokens are visible in fields and previews. Replacements still require selection in **Review changes**.

The Docker CLI **Bypass** field accepts lists such as `localhost,127.0.0.1,192.168.0.0/16,cr.yandex,*.cr.yandex`. Support for CIDR and wildcards in `NO_PROXY` depends on the program inside the container. A blank field preserves the existing `noProxy`.

For a `mixed` listener, **HTTP and SOCKS5 on one port (mixed)** proposes `http://proxy.example.org:7890` for both `httpProxy` and `httpsProxy` and `socks5h://proxy.example.org:7890` for `allProxy` when the HTTP URL is entered. The address test checks both protocols. The switch is off by default. In that case an HTTP URL only changes `httpProxy` and `httpsProxy`, and a SOCKS5 URL only changes `allProxy`.

| Tool | Scope |
|---|---|
| Docker CLI | `DOCKER_CONFIG/config.json`, normally `~/.docker/config.json`. Proxy for `RUN` steps and containers, for all daemons or one endpoint. Remote builds need an address reachable from the container. Configure mirrors for pulls and `FROM` on the [builder side](../docs/en/containers.md). |
| Gradle | `GRADLE_USER_HOME`, normally `~/.gradle`. Proxy in `gradle.properties`, Maven Central and Plugin Portal in `init.d/retriever.init.gradle` for Gradle 7+. Wrapper builds use the same directory. The distribution downloads before the init script runs. |
| Maven | `~/.m2/settings.xml` or `mvn -s`. Mirror for `central` and HTTP proxy. Check corporate `mirrorOf` rules before switching. |
| pip | `PIP_CONFIG_FILE` or user `pip.ini` / `pip.conf`. PyPI index, proxy and a host entry in `netrc`. Use `NO_PROXY` for exclusions. |
| npm | `NPM_CONFIG_USERCONFIG` or `~/.npmrc`. Registry, path-scoped mirror token and proxy. Organization settings stay in place. |
| Git | `GIT_CONFIG_GLOBAL` or global Git configuration. HTTP(S) transport and host exceptions. SSH is unaffected. |
| pnpm | Shares `~/.npmrc` with npm. Registry, token and proxy edits can affect both clients. |
| Yarn 2+ | `~/.yarnrc.yml`. npm registry, a token scoped to the mirror and proxy settings. Yarn Classic uses a different format. |
| Bun | User `.bunfig.toml`, setting `install.registry`. |
| uv | `UV_CONFIG_FILE` or user `uv.toml`. PyPI index and a host entry in `netrc`. An existing default `[[index]]` is reported as a conflict and left untouched. |
| Cargo | `config.toml` and `credentials.toml` in `CARGO_HOME` or `~/.cargo`. Existing extensionless files take precedence. Select the sparse index address and token together. |
| Go | `GOENV` or the user Go file. Only `GOPROXY` changes there. Authentication uses `netrc`. Review private module settings first. |
| NuGet | User `NuGet.Config`. Adds a separate HTTPS source and disables the default nuget.org source. Supports an HTTP proxy. |
| Composer | Packagist in `config.json` and HTTP Basic in `auth.json` under `COMPOSER_HOME`. |
| RubyGems and Bundler | RubyGems reads `~/.gemrc`, Bundler uses `BUNDLE_USER_CONFIG` or `~/.bundle/config`. Configure each mirror separately. |

Command line, environment and project overrides can affect the result. See [mirror limitations](../docs/en/sources.md) for external URLs in lockfiles and script downloads.

### Hub catalog

Under **Dev tools → Hub** enter an HTTPS origin and a [reader token](../docs/en/management.md#service-catalog-for-desktop). Optionally select a private CA file in PEM format. Click **Refresh list**. Desktop contacts the Hub directly on demand. **Save Hub** stores the connection and a comparison snapshot in encrypted settings after confirmation. Refresh again after restart.

In **Clients** or **Templates** select a compatible service. Enter the service credentials, review changes and confirm the write. Refresh shows new, changed and removed addresses. Select a changed address again to use it. A failed refresh hides catalog buttons. **Forget Hub** removes the saved connection and list while leaving tool settings in place.

### Templates

Open **Dev tools → Templates**, select a target and click **Generate**. Desktop generates files locally without connecting to a cluster, applying configuration or running commands. Copy each fragment or save it to a new file. Merge it with the current configuration. Previews include credentials. Exporting the full text with credentials requires confirmation. Restrict file access to the owner and keep these files out of Git.

- For remote Docker, set build proxies in **Clients → Docker CLI**. Generate the Ubuntu daemon configuration separately in **Templates → Docker Engine**. Transparent Docker Hub mirrors may require separate authentication. BuildKit has its own template.
- k3s uses `registries.yaml`. For containerd 2.x and k0s, use the `config_path` fragment and four separate `hosts.toml` files, one per registry. Templates also cover Podman, CRI-O, a Kubernetes Secret and a PodSpec fragment. Check [registry fallback behavior](../docs/en/containers.md) and the namespace of the Secret.
- For Helm and Argo CD enter the source name from `mirror.sources.helm`. Merge Debian and Ubuntu APT, APK and DNF fragments with existing repositories. Retain signature verification.
- Poetry sources are per project. The first command changes `pyproject.toml` when run. **HTTP_PROXY** provides session-only PowerShell and sh commands for clients that support proxy variables.

## Telegram WEB

**Setup → Telegram WEB** configures the domain, listen address, TLS, site, transport and limits. The route can be direct, a new SSH connection or an existing upstream. When extending a profile with several upstreams, enter their names in order, separated by commas. Leaving the secret blank generates a new `dd` secret when the wizard creates the YAML. The editor and YAML exports show this secret.

Under **Profiles → Telegram WEB access**, select a saved profile’s listener. The first key defaults to `main`. Additional keys go in the YAML `keys` list. After confirmation, **Link and QR** offers to copy the `tg://webproxy` link or save a PNG. The link opens in Telegram and grants proxy access. Keys from environment variables still support listing, statistics and access controls. Sharing requires literal YAML values for the domain and the selected secret. Variables elsewhere do not affect sharing. Revocation hides the open QR code. Desktop checks access again before copying or saving a PNG.

Saving a profile or starting services checks address and name conflicts among enabled listeners only. Enabling a listener triggers another check. Each address appears once in the exposure warning. Client settings for a named HTTPS proxy use `tls.domain` and the listener port. A trial run checks the entire draft.

For a running local profile, each key shows sessions, unique IP count, traffic and last use. Disabling a key closes its connections until it is re-enabled or Retriever restarts. Permanent revocation requires removing the entry from YAML. [Key format and listener requirements](../docs/en/configuration.md#telegram-web).

## Transfer connections

1. In **Profiles**, select a saved profile and click **Share**. Choose an upstream, verify its address and confirm that you want to show the QR code. Save the PNG or copy the link. Long keys may only fit in a link. In the [Telegram bot](../docs/en/telegram.md), tap **QR-код** (QR code) to share an upstream from your draft.
2. In Desktop on another computer, open **Profiles → Transfer connections**. Paste a link and click **Preview** or select **Open QR from PNG**. Use a static PNG with one code, up to 2048 × 2048 pixels and 8 MiB.
3. Check the protocol and server address, optionally enter a name and click **Add**. The new profile stays inactive. Import validates the configuration without connecting to the upstream. Select the profile and use **Tools** to test connectivity.

**The link and QR code contain plaintext credentials.** Use a secure channel and clear your clipboard history afterwards. Use separate keys for different devices where possible. Copies of the same key grant identical access.

A `retriever://v1/` link contains the JSON for one upstream in unpadded Base64URL. Supported protocols are SOCKS5, HTTP(S), VLESS and SSH. SSH requires an unencrypted `privateKeyContent` and an explicit `serverHostKey`. Upstreams that reference local files or environment variables, use an SSH agent or include reverse forwards cannot be shared. The client creates a local `mixed` listener on `127.0.0.1:7890` without UDP or a password. Other local users can access it. Agent permissions, Hub tokens and service settings stay on the original device.

With [`httpsRelay`](../docs/en/configuration.md#httpsrelay), check the destination, the relay name and its IP if set. Changing any of these in a subscription requires a new import. For SSH via a relay use an existing profile with a verified host key. The SSH wizard’s initial host key lookup connects directly.

For [turnRelay](../docs/en/configuration.md#turnrelay), verify the TURN address or meeting platform, receiver address and key fingerprint. Edit `turnRelay.meetingLink` and `provider` in YAML to replace an invitation. Connection links and QR codes include the invitation and client private key. Blocks using `caFile` cannot be transferred. Bundled builds support static TURN and local validation of VK and Telemost invitations. Connecting to a meeting requires an authorized adapter in the application.

Meeting invitations are not refreshed from subscriptions. Selecting one saves a standalone profile. Import again or edit YAML to change meetings. Paste the invitation into `turnRelay.meetingLink`. The subscription field rejects it before download.

You can also paste `socks5://user:password@proxy.example.org:1080` (percent-encode special characters) or a `vless://` TCP link with TLS or REALITY, including Vision. REALITY requires `sni`, `pbk` and `sid`. The `fp` parameter does not change Retriever's ClientHello. WebSocket, gRPC and disabling TLS verification are unsupported.

### Subscriptions

Paste a trusted HTTPS subscription URL into the same field. After confirmation Desktop fetches it directly. Supply one link per line in plain text or encode the list in Base64. Limits are 512 KiB, 128 entries and 16 KiB per link. Redirects and nested subscriptions are rejected. Select one connection. Desktop stores the subscription URL in encrypted settings with the profile.

Desktop refreshes the subscription when you select the profile, on startup with that profile selected and every 6 hours while selected. Manual refresh is also available. The provider can change credentials for the selected protocol and address. Before applying changes, Desktop checks the new connection with `HEAD https://registry-1.docker.io/v2/`. Active connections may close. The previous configuration stays in place if the probe fails, the response is invalid, or the selected upstream has no unique match. Import again to change the upstream address.

**Unsubscribe** keeps the current configuration. Saving YAML manually cancels the subscription. Duplicating the profile leaves the subscription on the original only.

## Profiles and shutdown

- **Profiles** lets you create, duplicate, select and delete profiles. One profile is active at a time. Listener switches are saved separately from YAML. Review all ports and file paths when importing on another machine.
- **Try in memory** starts a temporary configuration. Save it as a new profile or restore the previous one. This also applies to temporary configurations from [Telegram](../docs/en/telegram.md). The bot is optional. Only instances polling Telegram themselves need separate bot tokens. For [monitoring through a Hub](../docs/en/management.md), configure only the Agent on Desktop.
- **Export profile** writes the saved YAML in plaintext. It may include passwords, tokens and inline keys. External key files remain references. Relative paths resolve from the application data directory.
- Closing the window hides it in the tray by default if the tray is available. Use **Quit** to stop the application. Login startup, starting minimized and reconnecting the last profile are independent options. On Windows, minimizing keeps the window on the taskbar. Restoring from the tray preserves its maximized state.

`settings.json` contains encrypted settings and profiles. Windows uses DPAPI for the current user. macOS and Linux keep the encryption key in Keychain and Secret Service respectively. Portable mode uses the same data directory. New Linux stores created since 0.20.1 use v2. Their key is tied to the canonical settings directory. Export profiles before moving to another directory. Copying `settings.json` alone is insufficient. Earlier Desktop versions cannot read v2. Existing v1 stores keep their format and shared per-user key. Resetting one leaves that key in Secret Service.

Desktop reads version 1 of `settings.json` without conversion. It reports an unknown version and leaves the file untouched.

| Platform | Data directory |
|---|---|
| Windows | `%APPDATA%\Retriever` |
| Linux | `$XDG_CONFIG_HOME/retriever-desktop` or `~/.config/retriever-desktop` |
| macOS | `~/Library/Application Support/Retriever` |

**Reset settings** removes profiles and application settings. **Clear cache** removes completed mirror cache entries separately. Before uninstalling the MSI, disable launch at login and quit from the tray. Windows Installer keeps profiles and settings. External files and the Windows service are managed separately.

Each profile has its own in-memory YAML draft. Switching profiles, including Wi-Fi changes, preserves unsaved text until you return to that profile. Deleting a profile, resetting the application or quitting clears the corresponding drafts. If a trial fails to save, resolve the error and try saving again. Desktop rejects stale actions if the profile changed during editing. Check the profile name before saving or deleting again.

## VPN on Linux and Windows

1. Choose a profile and stop the local Desktop services. Open **Settings → System network** and enable **VPN mode**.
2. Select [which traffic to route through the VPN](#split-tunneling). By default, all application traffic uses the VPN.
3. Under **VPN routes**, choose an enabled SOCKS5, HTTP(S) or `mixed` listener as the **Default VPN listener**. Leave the field blank if only one qualifies. Choose `socks` for the [OpenSSH profile](../examples/configs/ssh-openssh.yaml). Desktop uses that listener’s `via` chain. DNS mode must be `auto` or `doh`.
4. Optionally enter one rule per line in **Additional VPN listeners**. For example, `example.org=relay` sends the domain and its subdomains through listener `relay`. The rule `192.0.2.0/24=backup` selects listener `backup` for that subnet. Both must exist in the profile. These rules select listeners for VPN traffic only. They never grant direct access. VPN chains cannot include `direct`, even as a fallback.
5. Click **Save settings** or **Save** in the top bar. Both buttons save all settings. Review which traffic can use a direct connection and confirm. Click **Start VPN**. The **VPN enabled** status means the tunnel is running. Connectivity still depends on the server. Click **Disconnect VPN** to stop. To run regular services again, turn off VPN mode in Settings.

VPN affects the entire machine. Make sure you can still access it if traffic gets blocked. Before enabling protection, Desktop resolves the servers using the current DNS settings. Each upstream keeps its selected IP until you disconnect. Reconnect if the server changes its IP. SSH and TLS verification use the original names.

The [TUN core](../docs/en/tun.md) handles IPv4 and IPv6. VPN mode does not start local ports, Telegram, Hub or Agent from the profile. Updates, subscription refreshes and Wi-Fi profile switching pause while connected. The standalone Windows service does not manage this VPN.

### Split tunneling

Under **Traffic to route through the VPN**, a match on **either the app or the destination** is enough. For example, listing your browser and `example.org` covers all connections from that browser plus connections from other apps to `example.org` or its subdomains.

| Mode | Match | No match |
|---|---|---|
| Everything through VPN | VPN | VPN |
| Only selected traffic through VPN | VPN | Direct |
| Everything except selected traffic through VPN | Direct | VPN |

For the last two modes, enter at least one item in either list. Use one entry per line. **Everything through VPN** preserves both lists and ignores them when choosing a route. All profiles share the mode, lists and listener settings. Desktop asks for confirmation when you change the mode or edit the active lists. Save or cancel pending VPN changes before starting from the window or tray.

- **Applications.** Click **Choose file** or enter the absolute path of an executable without quotes or arguments. Windows requires a local EXE file. Examples include `/usr/bin/firefox` on Linux and `C:\Program Files\Example\app.exe` on Windows. The rule matches the process that owns the network socket. This may be a browser helper, a service or a script interpreter. Retriever uses `/proc` on Linux and the TCP and UDP tables and EXE path on Windows. If the rule needs the owner’s identity but it is unavailable, the connection uses the VPN. A matching destination is sufficient even if the owner is unknown.
- **Domains and subnets.** Enter a domain without a scheme, path or port, an IP address or a CIDR network, such as `example.org`, `192.0.2.5` or `2001:db8::/32`. Domains include their subdomains. If different domains on one IP require conflicting routes, new connections are blocked until the conflict expires. Existing TCP connections keep their original route.
- **DNS.** Queries on port 53 use DoH. The route to the resolver depends on the queried name and available process information. Retriever cannot match a subnet against the answer until it receives the IP. With a system resolver, Retriever may see the resolver’s process instead of the original application. An app’s own encrypted DNS or a stale cache can prevent domain matching. In **Only selected traffic through VPN** mode, the connection then goes directly unless another rule matches. Choose **Everything through VPN** if direct access is unacceptable. With an app list, queries to the tunnel’s system DNS addresses use the VPN by default. A domain rule can override this. When the VPN server is down, even an excluded app may need a domain exception to resolve a name.
- **UDP.** To carry ordinary UDP and QUIC over a VPN route, the first upstream must be a SOCKS5 server supporting UDP ASSOCIATE without `httpsRelay`. SSH, HTTP(S) and VLESS cannot carry these datagrams. For direct UDP, Retriever checks the route on both send and receive because a different process can reuse a local port. Forwarding stops if direct access is no longer allowed. The app may need to open a new connection.

**Direct connections expose your regular IP address to the destination.** Packets still enter the local TUN device. Retriever then opens the direct connection over the regular network. If the VPN server becomes unreachable, permitted direct connections can still work while the local TUN device is up. Losing the device or a Desktop crash interrupts this path too. Check the kill switch status when restoring connectivity.

### Requirements and recovery

- **Linux** requires `/dev/net/tun`, IPv6, iproute2 with JSON, nftables with table comments and `CAP_NET_ADMIN` for Desktop and its `ip` and `nft` children. Giving the capability only to the Desktop executable may leave children without it. Other programs launched by the app can inherit ambient capabilities too. When systemd-resolved is active, Desktop needs `resolvectl` and permission to set per-link DNS. It creates a separate routing table and the `inet retriever_desktop_vpn` nftables table. It leaves `/etc/resolv.conf` unchanged.
- On Linux, full tunneling needs priority 1 free in `ip rule`. Split tunneling needs both priorities 1 and 2 free, kernel support for `nft_socket` and permission to set `SO_MARK` using `CAP_NET_ADMIN`. Application rules require access to `/proc/<pid>/fd` and `/proc/<pid>/exe` for the relevant processes.
- **Windows x64** requires administrator rights and the official signed AMD64 [Wintun library](https://www.wintun.net/) in `%SystemRoot%\System32\wintun.dll`. The MSI and portable EXE do not bundle the DLL. Desktop creates a temporary Wintun adapter, sets DNS on that adapter and routes servers through the original interfaces. More specific routes on other adapters can cause some destinations to be blocked. When creating tunnel routes and upstream exceptions, Retriever explicitly disables route publication and address autoconfiguration.
- The **kill switch** is mandatory. It blocks traffic outside the tunnel except for permitted direct connections from Retriever and service exceptions for loopback, DHCP, IPv6 ND and upstream endpoints. SOCKS5 allows dynamic UDP ports on the server IP except port 53. Linux limits upstream exceptions by UID. Windows checks the application when opening a connection.
- After sleep or a detected IP change Desktop recreates the adapter with the kill switch in place. If recovery fails, traffic may remain blocked. Disconnecting or quitting normally removes the rules. After a crash the block can remain until recovery. Protection does not cover OS restarts or filter resets. On Windows, [static WFP filters](https://learn.microsoft.com/en-us/windows/win32/fwp/object-management#object-lifetimes) also disappear if the Base Filtering Engine stops.
- After a crash start Desktop as the same user with the required privileges and click **Restore network**. If the UI is unavailable, close Desktop and run `retriever-desktop --restore-vpn` on Linux or `retriever.exe --restore-vpn` from the installation directory on Windows. Use the actual filename for the portable EXE. Keep `vpn-restore.json` in the data directory until recovery completes. It records the session ID and upstream addresses without passwords or keys.

## VPN on macOS

VPN requires macOS 12 or later and a build with a signed system extension. The standard ad hoc DMG supports local proxies and DNS. Distribution outside the App Store uses a bundled Network Extension ([TN3134](https://developer.apple.com/documentation/technotes/tn3134-network-extension-provider-deployment)).

1. Install the signed app in `/Applications`. Enable VPN mode in Settings. If several listeners are enabled, select one SOCKS5, HTTP(S) or mixed listener. Saving VPN mode turns off the Desktop system proxy and DNS options.
2. Use a listener with one remote upstream suitable for link export. Supported upstreams include SOCKS5, HTTP(S), SSH with an unencrypted inline `privateKeyContent` and `serverHostKey`, and VLESS with TLS or REALITY. File-based keys, SSH agents, upstream chains and `direct` are unavailable.
3. Click Start VPN. Approve the system extension in macOS Settings, retry if prompted and allow the VPN configuration. Start connections from Retriever. The saved macOS configuration contains no keys or passwords. Desktop passes the selected upstream and DNS settings at startup. Other upstreams and management settings stay in Desktop.
4. Click Disconnect VPN or quit through the app menu. If Desktop crashes, check VPN in macOS Settings. Desktop checks its connection status when it starts again.

The full IPv4 and IPv6 tunnel respects macOS system exceptions. There is no split tunneling or separate kill switch. Traffic may go directly after disconnection. Only queries addressed to the tunnel DNS servers use the DoH handler. Packets to other resolvers follow ordinary traffic rules ([TN3120](https://developer.apple.com/documentation/technotes/tn3120-expected-use-cases-for-network-extension-packet-tunnel-providers)). Ordinary UDP requires SOCKS5 with UDP ASSOCIATE without `httpsRelay`. No local services or Telegram run inside the extension.

### Building with VPN

Use two [Developer ID](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.networking.networkextension) profiles from the same team for `io.github.nikoano.retriever` and `io.github.nikoano.retriever.tunnel`, both with `packet-tunnel-provider-systemextension`. The app also needs `com.apple.developer.system-extension.install`. The shared group is `TEAMID.io.github.nikoano.retriever`. Keep keys and profiles outside the repository.

Building requires Apple developer tools and Python 3.11 or later. Run from the repository root on Apple Silicon. Substitute `amd64` for `arm64` on Intel. Supply your own identity and profile paths.

```sh
export MACOSX_DEPLOYMENT_TARGET=12.0
export RETRIEVER_MAC_IDENTITY='Developer ID Application: Example (TEAMID1234)'
export RETRIEVER_MAC_PROFILE="$HOME/signing/Retriever.provisionprofile"
export RETRIEVER_TUNNEL_PROFILE="$HOME/signing/Tunnel.provisionprofile"
export RETRIEVER_TUNNEL_BINARY=target/release/retriever-packet-tunnel
cargo build --locked --release -p retriever-desktop
cargo build --locked --release -p retriever-apple --features provider --bin retriever-packet-tunnel
bash desktop/packaging/macos.sh target/release/retriever-desktop arm64 dist
```

Before distribution, submit the DMG for Apple notarization and attach the ticket using `stapler`. Update this build manually using a signed DMG. Without the illustrated `RETRIEVER_*` variables, the script builds the standard DMG. With `build_macos`, GitHub Actions also compiles the extension without the owner’s keys. The standard DMG omits it.

## System proxy and DNS

Both options start disabled on a fresh install. They apply while a profile is running and affect applications that use system network settings. Network changes may require additional permissions.

- The system proxy uses the first loopback HTTP or `mixed` listener without TLS or authentication, such as `127.0.0.1:3128`.
- System DNS requires `smartDns.plain` listening on loopback TCP and UDP port 53. Select `auto` or `doh` for outgoing DoH. Specify all SSH and proxy upstreams by IP address to avoid DNS loops.
- For DNS on Windows, enter an adapter name such as `Wi-Fi`. Linux uses GNOME `gsettings` for proxy settings and NetworkManager `nmcli` with an active device name such as `wlan0` for DNS. On macOS, both options use a network service name such as `Wi-Fi`.

On stop, Retriever restores the previous settings and preserves subsequent manual changes. Recovery after a crash runs at the next launch. Keep `system-restore.json` in the data directory until recovery completes.

If the OS rejects a network setting, Desktop attempts to restore the working configuration. Ports still close if restoring network settings fails. Resolve the cause and choose **Restore network** or reopen the application. Permanent route changes also update Telegram. During a trial the bot keeps the original route. A trial bot with different access settings cannot read the original profile.

## After sleep or a network change

While services are running, Desktop checks local IP addresses about every 5 seconds. If the set changes or at least 15 seconds pass between checks, it waits for the network to settle. If there are no addresses, it waits for one to appear. A route change with the same IP and no detectable pause can go unnoticed.

Desktop clears DNS caches and upstream retry delays. It probes existing SSH sessions in parallel, allowing up to 3 seconds for a response. Healthy sessions stay open. The pool replaces lost sessions as needed. Clients may need to retry interrupted transfers. Telegram resumes polling with the current conversation and temporary configuration intact. The standalone Windows service runs the same checks.

Reconnecting does not overwrite operating system settings. Normal profile selection rules apply when a different profile is bound to the Wi-Fi network.

## Updates

With startup checks enabled, Desktop checks again once a day. The `updates` section in the selected [profile](../docs/en/configuration.md) can route downloads through its upstreams before listeners start. With `updates.enabled: false`, checks are manual. Settings can select a direct connection. An explicit update proxy takes priority.

For a Retriever GitHub Releases mirror, enable the corresponding switch and enter its HTTPS root, such as `https://mirror.example.org`. Leave the address blank to use `updates.mirror` and `updates.auth` from YAML. The profile credentials never follow a different address.

**Settings** can check for GitHub releases on demand or at startup. Installation requires confirmation. Built-in updates require Cosign 3 in `PATH` to verify the signed `SHA256SUMS`. Both signature and checksum must pass.

On macOS, the app looks for the newest stable GitHub release with a DMG for your architecture. For an HTTPS mirror it checks only the version in the URL or `latest.txt`. It offers that version if it is newer than the installed one and `SHA256SUMS` lists the matching DMG.

For an HTTPS mirror, specify a version directory like `https://mirror.example.org/v0.15.1` or a root containing `latest.txt` with the release tag `v0.15.1`. Each version directory must contain the original package name, `SHA256SUMS` and `SHA256SUMS.sigstore.json`. To download through a running listener, set an update proxy such as `socks5h://127.0.0.1:1080`. Save the settings before checking.

On Windows, the installed client stops connections, restores network settings and passes the verified MSI to Windows Installer. The package stays in `%LOCALAPPDATA%\Retriever\Updates`. Open the app from its shortcut after installation. To update manually, quit from the tray and run the new MSI. Portable updates require a writable application directory. A helper replaces the EXE after exit and attempts to restore the previous file if startup fails. The Windows service is updated separately.

AppImage and `Retriever.app` updates need write access to the application directory. The updater attempts to restore the previous version if startup fails, including failure to start the selected profile when auto-connect is enabled. For DEB and RPM, the verified package is passed to the system handler via `xdg-open` and retained under `updates` in the data directory.

Version checks and downloads run in the background. Stopping services or quitting cancels a download before handoff to the installer. The initial Cosign check needs access to Sigstore trust infrastructure. The offline recheck uses the verified root from a separate local cache.

## Standalone Windows service

The optional `Retriever` service runs before user login. Install it separately using a trusted EXE in an elevated PowerShell session. Choose a [configuration file](../docs/en/configuration.md) with ports that are free and distinct from those used by the GUI.

```powershell
$exe = ".\retriever-desktop-windows-amd64-portable.exe"
Start-Process $exe -Wait -ArgumentList '--install-service "C:\Retriever\server.yaml"'
Get-Service -Name Retriever
```

Installation expands environment variables in the installer process and writes a snapshot to `%ProgramFiles%\Retriever Service\private\config.yaml`. This file may contain secrets. Windows ACLs restrict access. The service starts automatically as `LocalService` with `%ProgramFiles%\Retriever Service\data` as its working directory. Make external keys and certificates readable by the service and prefer absolute paths.

- Set `$exe` to a newer trusted executable outside the service directory. Run `Start-Process $exe -Wait -ArgumentList '--update-service'` to update the service while retaining the snapshot.
- To remove the service, run `Start-Process $exe -Wait -ArgumentList '--remove-service'`. A nonempty `data` directory is retained.
- Changes to the GUI profile or source YAML do not change the service. Manual edits to the snapshot block updates and removal. Reinstall the service to change its configuration. If `%ProgramFiles%\Retriever Service` remains after removal, move the entire directory including `data` to a safe location before reinstalling. The installer creates the parent directory again.

## Checks and builds

Run these commands from the repository root.

```sh
cargo test --locked -p retriever-desktop
cargo clippy --locked -p retriever-desktop --all-targets -- -D warnings
cargo build --locked --release -p retriever-desktop
```

[GitHub Actions](../.github/workflows/build.yml) uses separate hosted runners. For macOS, enable `build_macos` in a [manual run](../CONTRIBUTING.en.md#github-actions). Local packaging scripts are [linux.sh](packaging/linux.sh) and [macos.sh](packaging/macos.sh). Linux tests and cross-compilation do not confirm tray, installation or network settings behavior on Windows or macOS. The Windows build uses [the MSI definition](packaging/windows.wxs) and WiX Toolset 3.
