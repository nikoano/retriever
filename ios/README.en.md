# Retriever · iOS & iPadOS

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

The client supports iPhone and iPad on iOS or iPadOS 16 or later. SwiftUI provides the interface. A [Packet Tunnel](https://developer.apple.com/documentation/networkextension/nepackettunnelprovider) extension passes IP packets to the [shared Rust core](../docs/en/tun.md). Installation requires a signed build. GitHub Releases do not include an IPA.

**Updates** checks GitHub Releases manually or daily. When VPN and proxy are off, it uses the selected profile, or a direct connection if there is no profile. The app displays the new version. Installation requires a signed build through the existing distribution channel.

The meeting link and Hub token are visible when editing the profile.

## Connect

1. Show an upstream QR code in [Desktop](../desktop/README.en.md). Tap Add connection in the app. Use the camera on supported devices, an image with one QR code, a file up to 4 MiB or pasted text. Accepted inputs include `retriever://`, `vless://`, `socks5://` and YAML containing `upstreams`.
2. Review the addresses and choose one compatible upstream. Only its connection fields are imported. Listeners, rules and management settings stay on the original device. Both the import list and the saved library have a limit of 128 entries. SSH requires an unencrypted `privateKeyContent` and a verified `serverHostKey`. OpenSSH with TCP forwarding enabled is sufficient on the VPS.
3. Save the profile. Check upstream sends an HTTPS request to `https://registry-1.docker.io/v2/` through it. Approve the VPN configuration when first connecting. Status reflects the tunnel state. Counters track upstream traffic for the session.
4. Enable Connect on demand before connecting to start automatically. The system rule applies after connecting, even when the app is closed. Tap Disconnect in Retriever to disable it. Disconnect before switching or editing profiles.

## Traffic and data

- VPN sends IPv4 and IPv6 through one remote upstream. It enables `includeAllNetworks` and disables the local network exclusion. [iOS system exceptions](https://developer.apple.com/documentation/networkextension/nevpnprotocol/includeallnetworks) still apply. On-demand VPN does not guarantee traffic blocking while the VPN is down.
- The system tunnel DNS addresses use DoH through the upstream. Traffic to other resolvers follows the regular tunnel route. UDP, including QUIC, requires SOCKS5 with UDP ASSOCIATE and no [`httpsRelay`](../docs/en/configuration.md#httpsrelay). Disconnect and reconnect if the first server changes IP. Reconnect resets connection state while keeping the pinned IP.
- For [turnRelay](../docs/en/configuration.md#turnrelay), verify the platform or TURN address and the receiver. You can manually replace a meeting invitation. The new link determines the platform and cannot be empty. Meeting profiles can be saved but require an adapter that is not included in this build. Static TURN is available. Profiles with `caFile` cannot be imported. UDP through SOCKS5 requires `protocol: socks5` on the receiver.
- In local proxy mode, apps on the device can access SOCKS5 and HTTP CONNECT at `127.0.0.1:7890` without a password. The proxy stops when the app enters the background.
- [Hub](../docs/en/management.md) is off by default. Enter an HTTPS URL and a separate token manually. The Agent reports via the selected upstream with the `monitor` role. Clear both fields to disable it.
- Links and QR codes contain secrets. Profiles live in the app’s private Keychain group and are available while the device is unlocked. The shared group contains only the selected VPN connection, available after first unlock. Both items are device-bound. Only the profile UUID goes into `providerConfiguration`. Stopping leaves the option to reconnect manually in iOS settings. Editing or deleting a profile, changing selection or starting the local proxy removes Retriever’s VPN configuration and its shared copy.

## Build and sign

Use Xcode 26 or newer on a Mac with the Rust toolchain from [rust-toolchain.toml](../rust-toolchain.toml). Run the unsigned build from the repository root or dispatch `build.yml` manually from a branch with `build_ios` enabled. Selecting a release tag also starts the regular publication workflow.

```sh
rustup target add aarch64-apple-ios
cargo test --locked -p retriever-ios --lib
xcodebuild -project ios/Retriever.xcodeproj -scheme Retriever -configuration Release \
  -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO build
```

For the simulator add `rustup target add aarch64-apple-ios-sim x86_64-apple-ios`. The [Xcode script](build-rust.sh) builds the library for the selected architectures. Test VPN on a physical device.

1. Open [Retriever.xcodeproj](Retriever.xcodeproj). Set your `RETRIEVER_APP_ID` in [Retriever.xcconfig](Retriever.xcconfig). Select the same development team for Retriever and RetrieverTunnel. The extension adds `.tunnel`.
2. Both App IDs need Network Extensions with `packet-tunnel-provider` and the shared Keychain group `$(AppIdentifierPrefix)$(RETRIEVER_APP_ID).vpn`. Check the [entitlements](Shared/Retriever.entitlements) against both provisioning profiles. See [TN3120](https://developer.apple.com/documentation/technotes/tn3120-expected-use-cases-for-network-extension-packet-tunnel-providers) and [TN3134](https://developer.apple.com/documentation/technotes/tn3134-network-extension-provider-deployment).
3. Archive the Retriever scheme. Xcode and Python 3 are required to check the app and extension signatures, certificates, profiles and Keychain groups locally.

```sh
bash ios/verify-signing.sh /path/to/Retriever.xcarchive/Products/Applications/Retriever.app
```

The script does not check revocation, individual device eligibility or App Store approval. Before distribution, check permissions, QR import, wake, Wi-Fi and cellular changes, DNS, TCP, UDP, a server outage, shutdown and restart after reboot on iPhone and iPad.
