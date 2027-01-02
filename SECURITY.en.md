# Retriever security

[English](SECURITY.en.md) · [Русский](SECURITY.md) · [简体中文](SECURITY.zh-CN.md)

## Reporting a vulnerability

Use the [GitHub Security Advisories form](https://github.com/nikoano/retriever/security/advisories/new) to report a vulnerability privately. The form becomes available when the repository owner enables [private vulnerability reporting](https://docs.github.com/en/code-security/how-tos/report-and-fix-vulnerabilities/configure-vulnerability-reporting/configure-for-a-repository). If the form is unavailable, open a public issue asking for a private contact channel. Keep the details of the vulnerability out of the issue.

In the private report, include the Retriever version, operating system, CPU architecture, installation method, affected mode, a minimal configuration, and the expected and actual behavior. Remove passwords, keys, tokens, authorization headers, and signed URLs from examples and logs.

## Verifying a release

Cosign verification applies to published files. The [Mac VPN build](desktop/README.en.md#building-with-vpn) needs a separate Developer ID signature. Keep the signing key private. [Android](android/README.en.md#installation-and-updates) checks the embedded APK signature for update compatibility. When the release notes mention a temporary key, the next build requires a reinstall. For [iOS and iPadOS](ios/README.en.md), check the app and extension signatures, profiles and shared Keychain group with [verify-signing.sh](ios/verify-signing.sh).

For `vX.Y.Z` tags, the [release workflow](.github/workflows/build.yml) uses [Cosign and GitHub OIDC](https://docs.sigstore.dev/quickstart/quickstart-ci/). GitHub Releases provides a separate `<filename>.sigstore.json` signature bundle for each of the following files.

- Linux CLI — `retriever-linux-amd64` and `retriever-linux-arm64`.
- Windows Desktop — `retriever-desktop-windows-amd64.msi` and `retriever-desktop-windows-amd64-portable.exe`.
- macOS Desktop, when enabled — `retriever-desktop-macos-{amd64,arm64}.dmg`.
- Linux Desktop — `retriever-desktop-linux-{amd64,arm64}.{deb,rpm,AppImage}`.
- Android for ARM64 and x86-64 — `retriever-android.apk` starting with version 1.0.0.
- The Linux CLI installer `install.sh` and the checksum manifest `SHA256SUMS`.

Starting with 1.3.1, each Linux CLI binary, Desktop package and APK is available under two names. For example, `retriever-android.apk` and `retriever-android-v1.3.1.apk` are identical. The installer and automatic updates use the unversioned names. Both names appear in `SHA256SUMS` and have matching copies of the same Cosign signature bundle.

Releases built without macOS omit the DMGs, their signature bundles and their entries in `SHA256SUMS`. `SHA256SUMS` also covers `LICENSE`, `THIRD_PARTY_NOTICES` and `image-size.json`. Those three files have no individual signature bundles. The GHCR image signature covers the digest of the combined amd64 and arm64 index.

Use [Cosign 3](https://docs.sigstore.dev/cosign/system_config/installation/) and run these commands in an empty directory with `sh`. Set `tag` to the exact published tag you expect and `asset` to a single filename. For Desktop, use a value such as `asset=retriever-desktop-windows-amd64.msi`. Use `asset=install.sh` or `asset=SHA256SUMS` to check the script or checksum manifest.

```sh
set -eu
tag=v0.15.1
asset=retriever-linux-amd64
url="https://github.com/nikoano/retriever/releases/download/$tag"
identity="https://github.com/nikoano/retriever/.github/workflows/build.yml@refs/tags/$tag"
issuer=https://token.actions.githubusercontent.com

curl -fSsL "$url/$asset" -o "$asset"
curl -fSsL "$url/$asset.sigstore.json" -o "$asset.sigstore.json"
cosign verify-blob --bundle "$asset.sigstore.json" \
  --certificate-identity "$identity" \
  --certificate-oidc-issuer "$issuer" "$asset"
```

Only use `chmod +x "$asset" && sudo "./$asset" install` for a verified Linux CLI binary. The script on a branch may differ from the one in a specific release.

For a verified [Desktop](desktop/README.en.md) package, follow the installation instructions for your OS. The built-in Desktop updater requires Cosign 3 on `PATH`. It verifies the signature of `SHA256SUMS` for the selected tag and checks the package SHA-256 against that signed manifest.

Verify the image in the same shell using the same `identity` and `issuer`.

```sh
image="ghcr.io/nikoano/retriever:${tag#v}"
cosign verify --certificate-identity "$identity" \
  --certificate-oidc-issuer "$issuer" "$image"
```

Pin the verified digest in the image reference for deployment. Stop the installation if the signature, workflow path, or tag differs from what you expect.

Since version 0.1.2, the [Linux CLI installer](docs/en/install.md) checks the SHA-256 checksum of the downloaded binary. When Cosign is on the system `PATH`, the installer also requires a valid signature for the exact tag and workflow. Without Cosign, it prints a warning and continues with only the checksum check. To verify the installer itself before running it, use the signature bundle from the release. The `retr update` command uses the installer embedded in the currently installed version. Installing a local binary and running Retriever require no access to Sigstore.

## Access controls

- Connection links and QR codes contain secrets. Verify the upstream address before importing. For SSH, use a separate device key and a verified `serverHostKey`. In local proxy mode on Android or iOS other apps on the phone can reach `127.0.0.1:7890` without a password.
- When using [`httpsRelay`](docs/en/configuration.md#httpsrelay), verify both servers and the pinned IP. Use separate credentials. The relay can see the destination and unencrypted inner traffic, including HTTP and SOCKS5 credentials. Use SSH or TLS with server verification to protect this segment.
- For [turnRelay](docs/en/configuration.md#turnrelay), verify both public keys over a trusted channel. TURN sees endpoint addresses and traffic volume. Profile exports expose the client private key, configured passwords and invitation. Keep them private. Profiles cannot specify an external destination for invitations.
- Use separate credentials for the mirror, general-purpose proxies, and SSH. Proxy users can reach destinations accessible from the exit host. The mirror only allows configured sources.
- Use `--no-auth` only for a mirror on an isolated network. Protect unencrypted SOCKS5 and HTTP connections with a secure network channel.
- The [SSH client](docs/en/ssh.md#verifying-the-host-key) checks the server key against `knownHosts`, `knownHostsContent`, or `serverHostKey`. If all three are absent, it uses the process account’s `~/.ssh/known_hosts` file. Retriever rejects `known_hosts` lists containing OpenSSH markers.
- The service account must have no write access to `authorizedKeys`, `knownHosts`, configuration files, or their parent directories. Keep private keys out of command-line arguments. A public reverse tunnel exposes the client’s service to everyone who can reach the forwarded port.
- Restrict access to private keys, the ACME directory, the cache, and configuration files containing passwords to the service account and administrators.

- [Prometheus metrics](docs/en/metrics.md) use a separate listener. Non-loopback addresses require separate credentials. Restrict access to the monitoring network and use TLS for remote scrapes.
- Enabling [UDP](docs/en/udp.md) gives clients access to UDP endpoints reachable from the selected upstream. Restrict this feature to trusted clients.

## Access to agents through a Hub

- Use a separate random token for each [agent](docs/en/management.md). Anyone with the token can submit reports, pick up jobs assigned to that agent and send results. If the token leaks, replace it in `management.hub.clients` and on that agent. Use a different password for dashboard access.
- Issue a dedicated token to each [catalog reader](docs/en/management.md#service-catalog-for-desktop). Keep `/v1/services` requests and responses out of logs and caches. Revoking a token leaves previously shared addresses on clients. Revoke service access separately.
- The Hub listener requires TLS outside loopback. Agents contact the Hub over HTTPS. If a reverse proxy terminates TLS, restrict access to the local HTTP port. Exclude the `Authorization` header and request and response bodies for `/v1/report` and `/v1/control` from logs.
- Reports reveal listener names and addresses, routes, software versions and counters. Keep secrets out of names. A non-loopback Hub dashboard requires `dashboard.auth.password`. For remote viewing, use HTTPS and restrict access to trusted networks.
- Set `management.agent.role` on each client to the minimum required role. The default is `monitor`. These permissions apply to administrators of the Hub Telegram bot. Check the client name and action before confirming. If a result times out, check the client state first.
- With `admin`, list only reviewed local profiles in `management.agent.profiles`. The Hub receives profile names and can select one for a trial. It cannot transfer Agent YAML or run arbitrary OS commands. The dashboard is read-only.
- Telegram administrators can export their own instance's local configuration, including secrets. On the Hub this includes Agent tokens. Restrict access to the chat and exported files.

## Dedicated sources

[Mirror sources](docs/en/sources.md) determine who can access an upstream repository. **In `passthrough` mode, Retriever skips the mirror password check**, even when `mirror.auth` is enabled. The upstream repository decides what the client can access. If the repository allows anonymous reads, clients can also read anonymously through that endpoint. Apply network access controls to every port. For subdomains on a shared port, a trusted front proxy can also enforce per-host access rules.

- With `service`, anyone with the mirror password can read data using the service account's permissions. Grant that account read-only access to the required repository. This mode is incompatible with `--no-auth`.
- With `anonymous`, Retriever contacts the source without credentials. Verify who can access the mirror itself.
- Publishing is off by default. Enable `push: true` only for selected `passthrough` sources. Write permissions may allow clients to replace tags or versions. Retriever rejects HTTP DELETE.
- Dedicated sources require HTTPS and TLS on Retriever itself. For `host`, use a `manual` certificate with the mirror and source hostnames in its SANs. Port-only configurations support both `auto` and `manual`. TLS terminates at Retriever, so its operator can see credentials. Use a trusted instance.
- Keep passwords and tokens out of URLs and plaintext YAML. Use environment variables, exclude secrets from logs and restrict access to configuration exports via Telegram. Check the recipients of credentials in `url`, the OCI `tokenUrl` and the PyPI `uploadUrl`.
- Without `allowedIps`, only public IPs are eligible. For an internal repository, allow the smallest possible set of networks for that source. Ensure all destination addresses fall within those ranges. The `ca` field lets you trust a private certificate authority.
- Dedicated sources bypass the Retriever disk cache. Disable shared caches on intermediary proxies as well to keep private responses isolated.
