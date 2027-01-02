# Retriever Android

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

Android 10 or later, ARM64 and x86-64. The Kotlin app sends packets from Android VpnService to the [shared Rust core](../docs/en/tun.md).

<details>
<summary><strong>Android screenshots · Local proxy and VPN app selection</strong></summary>

<p align="center">
	<a href="../assets/screenshots/en/android-home.webp"><img src="../assets/screenshots/en/android-home.webp" width="240" alt="Android running a local proxy with traffic counters for the current session"></a>
	<a href="../assets/screenshots/en/android-apps.webp"><img src="../assets/screenshots/en/android-apps.webp" width="240" alt="Selecting Android apps for VPN routing"></a>
</p>

</details>

**Secrets are visible while editing.** This includes links, the Hub token and the update mirror password.

## Installation and updates

**Updates** checks GitHub Releases manually or daily while the app is open and disconnected. Daily checks can be disabled. Auto uses the selected profile or connects directly when no profile exists. Profile only prevents a direct fallback. A Retriever mirror uses its HTTPS root and optional credentials. Checks use saved settings.

After confirmation, the app downloads the APK for the selected release and checks SHA-256, package identity, version and signing certificate before opening the system installer. Android may request permission to install apps from Retriever. A signature mismatch leaves the installed app and its profiles untouched.

Starting with version 1.0.0, the **Assets** section of each [GitHub release](https://github.com/nikoano/retriever/releases) provides one `retriever-android.apk` for `arm64-v8a` and `x86_64`. For [Cosign verification](../SECURITY.en.md#verifying-a-release), the inputs are the selected release tag and `asset=retriever-android.apk`.

**When the release notes mention a temporary key, the next build requires a reinstall.** [Android compares signing certificates](https://developer.android.com/studio/publish/app-signing#considerations) during updates. Switching keys, including moving from a temporary to a persistent key, requires uninstalling the previous app. Uninstalling erases local profiles. The original connection links, settings and Hub token need a separate, secure backup before removal.

In [GitHub Actions](https://github.com/nikoano/retriever/actions/workflows/build.yml), the **Artifacts** section of a successful run contains the `retriever-android` archive. Branch and pull request builds use a new temporary key on every run, including manual runs on a branch.

## Connect

Disconnect VPN or stop the local proxy before editing profiles. Imported files are limited to 4 MiB and 128 supported upstreams.

1. Show an upstream QR code in [Desktop](../desktop/README.en.md). Tap Add connection on Android and scan it. You can also open an image, paste a link or open YAML. Supported links include `retriever://`, `socks5://` and `vless://`.
2. Verify the address before saving. Choose one supported entry from YAML `upstreams`. Listeners, management and other settings stay on the original device. SSH needs an embedded unencrypted key and `serverHostKey`. Standard OpenSSH with TCP forwarding is sufficient.
3. Test upstream makes a request through the server. Tap Connect and approve the Android prompt. VPN status describes the local interface. Upstream counters restart on network change.
4. Enable always-on VPN in Android settings for automatic startup. The service keeps TUN open and resolves the server again when networks change. Use the Android system option to block traffic if the service stops.

Android may leave the VPN disconnected after forced process termination. Check for an active connection in system settings. If it did not recover, toggle always-on VPN off and on. Enable Block connections without VPN to prevent direct traffic.

Turn VPN off in profile settings to run only SOCKS5 and HTTP CONNECT on `127.0.0.1:7890`. All apps on the phone can use this port without a password. Disable always-on VPN before selecting proxy mode.

## Routes and data

- By default all traffic except Retriever itself uses VPN. Include or exclude apps, domains with subdomains, IPs or CIDRs. Any match counts. Apps sharing a UID share the route. An unknown owner without an address match stays in the VPN.
- You will see a warning if a selected app was removed. If no selected apps remain available and no destinations are configured, this session uses a full tunnel. Saved rules stay intact.
- When app rules are active, requests to the system DNS addresses of the tunnel use VPN unless a domain rule selects another route. The app picker lists apps visible through the Android launcher.
- Port 53 DNS uses DoH. App-specific encrypted DNS can hide domains. SSH, HTTP(S) and VLESS do not carry ordinary UDP, including QUIC. SOCKS5 with [`httpsRelay`](../docs/en/configuration.md#httpsrelay) also supports TCP only. Check both server addresses on import.
- For [turnRelay](../docs/en/configuration.md#turnrelay), verify the platform or TURN address and the receiver. You can manually replace a meeting invitation. The new link determines the platform and cannot be empty. Meeting profiles can be saved but require an adapter that is not included in this build. Static TURN is available. Profiles with `caFile` cannot be imported. UDP through SOCKS5 requires `protocol: socks5` on the receiver.
- Links, files and QR codes contain secrets. Profiles are encrypted with an Android Keystore key. For [Hub](../docs/en/management.md), enter an HTTPS origin and token locally. Agent reports through the selected upstream with the `monitor` role only. Clear both fields to disable.

Profiles are stored in `noBackupFilesDir`. On Android 12 and later, [transfer rules](src/main/res/xml/data_extraction_rules.xml) explicitly exclude app data from cloud backup and device transfer. Before changing phones, keep the original links or QR codes in a safe place. Enter the Hub token separately.

## Build

The commands for [building an APK in Docker and creating a persistent key](../packaging/README.en.md#android) run from the repository root.

Local builds run from `android` with Rust from `rust-toolchain.toml`, JDK 21, Gradle 9.6.1, SDK 35, Build Tools 36.0.0 and NDK r28c. The `ANDROID_HOME` and `ANDROID_NDK_HOME` variables point to the SDK and NDK.

```sh
rustup target add aarch64-linux-android x86_64-linux-android
gradle --no-daemon assembleDebug
```

The `assembleDebug` task produces a debug-signed APK at `build/outputs/apk/debug/retriever-debug.apk`. The `-Pabis=arm64-v8a` option builds for one architecture. The app version comes from the root [Cargo.toml](../Cargo.toml).

With the [two signing files](../packaging/README.en.md#persistent-key) in `packaging/`, running `gradle --no-daemon assembleRelease` from `android` produces the signed `build/outputs/apk/release/retriever-release.apk`. An incomplete pair fails the build. When both files are absent or only the earlier Docker format of `android.env` is present, Gradle produces `build/outputs/apk/release/retriever-release-unsigned.apk`. Installation on a device requires a signature.

### Persistent key for GitHub Actions

For `vX.Y.Z` tags, the [workflow](../.github/workflows/build.yml) signs the APK with a persistent key when all four secrets are present. If all four are absent, it generates a one-time key. An incomplete set of secrets or a signing error blocks publication.

For in-place updates of local builds, GitHub Actions needs the same signing key. The following example runs from the repository root and saves a Base64 copy of `packaging/retriever.p12` in the home directory. An existing JKS keystore uses its own contents, alias and passwords.

```sh
umask 077
base64 < packaging/retriever.p12 | tr -d '\r\n' > "$HOME/retriever.p12.b64"
```

Each value has a separate secret under [Settings → Secrets and variables → Actions → New repository secret](https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/use-secrets#creating-secrets-for-a-repository) in the repository.

| Secret | Value |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | The contents of `$HOME/retriever.p12.b64` on one line |
| `ANDROID_KEYSTORE_PASSWORD` | Keystore password |
| `ANDROID_KEY_ALIAS` | Key alias, `retriever` for generated keys |
| `ANDROID_KEY_PASSWORD` | Private key password |

For a locally generated key, the last three values come from `packaging/android.env`. The Base64 file contains the private key and needs the same protection as the original keystore.
