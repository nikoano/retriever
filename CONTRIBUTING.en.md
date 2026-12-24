# Contributing to Retriever

[English](CONTRIBUTING.en.md) · [Русский](CONTRIBUTING.md) · [简体中文](CONTRIBUTING.zh-CN.md)

## Prerequisites

Building on Linux requires Rust, a C compiler, and CMake. The repository pins Rust 1.100.1, including `rustfmt` and `clippy`, in [rust-toolchain.toml](rust-toolchain.toml). The standard tests require `ssh-keygen` and `openssl`. On Unix, the [SSH test](tests/ssh_config.rs) starts its own `ssh-agent` and loads a temporary key with `ssh-add`. On the first build, Cargo downloads dependencies from crates.io and a [pinned revision of russh](docs/en/ssh.md#ssh-library-version) from GitHub.

Run all commands from the repository root.

## Where to make changes
The workspace root contains the `retriever_core` library (`src/lib.rs`) and Linux CLI (`src/main.rs`). The `src/engine.rs` module manages listeners, upstreams, statistics and temporary configurations with or without Telegram. Cargo builds the server package by default. Build the [native desktop app](desktop/README.en.md) separately. See the [workflow](.github/workflows/build.yml) for platform dependencies and packaging commands. The Rust coverage job measures the server and shared library. Desktop runs separate tests and a GUI smoke test under Xvfb on Linux amd64.

On [Android](android/README.en.md#build) the Kotlin service calls Rust through JNI in `android/native`. The [Mac VPN](desktop/README.en.md#building-with-vpn) system extension and its activation code live in `desktop/apple`. The `build_macos` option checks the extension separately. Without provisioning profiles the DMG omits it.

The [iOS and iPadOS](ios/README.en.md) SwiftUI app and VPN extension call `ios/native` through its [C interface](ios/native/Retriever.h). The [packet adapter](desktop/apple/src/device.rs) is shared by macOS and iOS. The mobile profile parser for iOS and Android lives in [src/profile.rs](src/profile.rs).

```sh
cargo build --locked -p retriever-desktop
cargo test --locked -p retriever-desktop
cargo clippy --locked --workspace --all-targets -- -D warnings
```


- `src/main.rs` handles CLI commands and starts services. `src/config.rs` merges and validates settings from YAML, environment variables, and CLI options.
- `src/proxy.rs` handles incoming connections and TLS. `src/net.rs` selects the outbound connection. The SSH client, server, and connection pool live in `src/ssh/`.
- `src/mirror.rs` handles requests to the shared mirror. `src/oci.rs` and `src/packages/` select public sources. `src/cache.rs` manages the disk cache. Dedicated source settings, credential forwarding and publishing live in `src/mirror/`.
- `install.sh` installs Retriever and manages services. The build embeds the script in the binary through `src/service.rs`, so rebuild the binary before testing script changes through the CLI.

For a bug fix, add a test that reproduces the problem before the fix. Unit tests live alongside the code. Integration tests for the proxy and mirror are in `tests/proxy.rs` and `tests/gateway.rs`.

When changing a setting, update the [configuration guide](docs/en/configuration.md), the [combined example](examples/values.yaml) and both the YAML and `.env` versions of each affected [scenario](examples/configs/README.en.md). Use environment variable placeholders for secrets. Record changes in behavior in all three versions of the [changelog](CHANGELOG.en.md). GitHub Actions uses the Russian `CHANGELOG.md` for release notes.

## GitHub Actions

The [build workflow](.github/workflows/build.yml) checks formatting, runs ShellCheck, and tests the installer and release scripts. The amd64 and arm64 runners each run Clippy, the Cargo tests and the local ACME test with Pebble, then build a binary with musl. On both architectures, CI builds the image and [runs it](tests/deploy.py) with eight configurations from the Compose and Kubernetes examples. It checks `/v2/` with and without a password for the mirror, then tests DoT, DoH and writable storage for SmartDNS. These checks use temporary certificates and require no cluster access. The amd64 runner also compares the YAML and ENV pairs in `examples/configs`. See [Building the image](docs/en/deploy.md#building-the-image) to reproduce the build on Linux.

Branch pushes and pull requests skip macOS builds. To test both Mac architectures without publishing, run [build.yml](https://github.com/nikoano/retriever/actions/workflows/build.yml) manually on a branch with `build_macos` enabled. The independent `build_ios` flag runs bridge tests, Clippy and an unsigned ARM64 app and extension build without publishing.

The [coverage check](tests/coverage.py) counts Rust lines in `src`, including code run by CLI subprocesses. It excludes test modules, dependencies and tests marked `#[ignore]`. Linux amd64 CI requires 85% line coverage. The job summary shows the result and the `rust-coverage` artifact contains `lcov.info`.

```sh
rustup component add llvm-tools-preview
python3 -B tests/coverage.py --minimum 85
```

On amd64 the [browser test](tests/browser.cjs) exercises the dashboard and five calculators in Chromium in all three languages. It requires Node.js 18+, OpenSSL and an isolated network namespace with only a loopback interface. The example assumes permission to create user namespaces.

```sh
cargo build --locked
tools=$(mktemp -d)
npm install --prefix "$tools" --no-save --ignore-scripts playwright-core@1.66.0
node "$tools/node_modules/playwright-core/cli.js" install chromium --only-shell
NODE_PATH="$tools/node_modules" unshare --net --map-root-user sh -ec '
    ip link set lo up
    node tests/browser.cjs target/debug/retriever
'
```

CI checks `Cargo.lock` against the RustSec database with `cargo audit` and checks dependency licenses with `cargo deny --locked --workspace check licenses` using [deny.toml](deny.toml). Both checks also run weekly. Known vulnerabilities block releases. Warnings about unmaintained dependencies appear in the logs. Dependabot checks for Cargo and GitHub Actions updates weekly.

For Linux GPUI and AccessKit, the [local zbus fork](vendor/zbus) backports the [RUSTSEC-2026-0724 fix](https://github.com/z-galaxy/zbus/pull/2251) to 5.19.0. It ignores unknown D-Bus fields and flag bits while rejecting field code 0. `cargo audit` does not scan path dependencies as registry packages. See the [header tests](desktop/tests/dbus.rs).

## Local checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 -B tests/docs.py
```

Core tests run TURN on loopback with temporary keys. The independent [coturn test](tests/turn.py) requires Linux network namespaces, OpenSSL and the coturn `turnserver` executable. It checks UDP, TCP and TLS, rejection of incorrect keys and recovery after a TURN restart.

```sh
cargo build --locked
python3 -B tests/turn.py --binary target/debug/retriever
```

An application embedding `retriever_core` can register its trusted `meeting::Client` once per platform using `meeting::Provider::install`. It receives an invitation for that platform and the receiver address. Return a temporary `meeting::Session` for the authorized destination or a `meeting::Error`. Keep external responses and invitations out of logs. Cancelling the supplied `ended` signal terminates the meeting. Session endpoints and temporary credentials are never saved in profiles. YAML cannot load code or specify an issuer URL.

The [embedding test](tests/meeting.rs) covers TCP and UDP forwarding, expiration and meeting termination. It uses test implementations for both invitation types and a TURN server on loopback. These implementations are absent from regular builds.

```sh
cargo test --locked --test meeting
```

The [documentation check](tests/docs.py) requires Python 3.11 or later and `markdown-it-py`. It checks local links and their target languages, anchors, translations, language switchers and code examples. It also checks the current version, release order, item counts and the set of linked guides in each changelog section. Markdown-only changes run a [separate CI check](.github/workflows/docs.yml). Release builds run the same check before publishing.

With [cargo-audit](https://github.com/rustsec/rustsec/tree/main/cargo-audit) and [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) installed, run the dependency checks locally.

```sh
cargo audit
cargo deny --locked --workspace check licenses
```

In your change description, explain what changed, how to reproduce it, and which checks passed. Mention any checks you skipped and why.

### Configuration examples

The [example checker](tests/config_examples.py) requires Python 3 with PyYAML and a version of `jsonschema` supporting Draft 2020-12, `ssh-keygen`, `openssl`, `sh`, `bash`, and `docker compose`. It generates temporary keys and a certificate, runs `retriever check`, and compares each YAML file with its `.env` counterpart as read by both shells and Compose. It does not start services or containers. Only run this check with trusted examples, since both shells execute the contents of the `.env` files.

CI uses the system Python with `python3-yaml` and `python3-jsonschema`. The script validates YAML against the [schema](docs/en/configuration.md#json-schema) printed by `retriever generate-schema`. It checks the [combined example](examples/values.yaml) twice, as shipped and with optional blocks enabled. Start optional settings with a `#` and a space, and explanatory comments with `##`. Keep mutually exclusive alternatives in nested comments.

```sh
cargo build --release --locked
python3 tests/config_examples.py --binary target/release/retriever
```

### Dedicated sources

After building the CLI on Linux, run the OCI, npm and other repository checks. These require Python 3.11 or later, OpenSSL, npm, `unshare`, `ip` and permission to create user and network namespaces. The tests use temporary HTTPS servers on loopback. They need no live repository credentials or public uploads.

```sh
unshare --net --map-root-user sh -ec '
    ip link set lo up
    python3 -B tests/registry.py --binary target/release/retriever
    python3 -B tests/npm_registry.py --binary target/release/retriever
    python3 -B tests/repositories.py --binary target/release/retriever
'
```

### Building Windows and Android packages with Docker

The [packaging guide](packaging/README.en.md) covers Android key generation and APK, portable EXE and MSI export.

### Release checks

```sh
python3 tests/release.py
```

[The release test](tests/release.py) checks tag creation, dispatch, release notes, assets, signatures, version selection for `latest` and recovery from interrupted releases with local stand-ins for Git, GitHub CLI, Docker and Cosign.

### Publishing a release

Before tagging the selected branch, set the same version `X.Y.Z` in `Cargo.toml` and `desktop/Cargo.toml`. Update `Cargo.lock` and all three changelogs. Include exactly one nonempty `## X.Y.Z` section in `CHANGELOG.md`. A manual workflow run checks the two versions and the section before creating the tag. The workflow creates the GitHub Release automatically.

By default GitHub Releases uses the Russian changelog. To include all three languages, enable `multilingual_notes` when dispatching Release. Before creating the tag, the script requires exactly one non-empty section for that version in each changelog. Documentation links point to files at that tag. Published descriptions remain unchanged.

1. Open [Actions → Release](https://github.com/nikoano/retriever/actions/workflows/release.yml), click **Run workflow** and select a branch. To include both DMGs, check **Собирать macOS (Intel и Apple Silicon)** (`build_macos`, off by default). Confirm the run.
2. The job creates `vX.Y.Z` at the commit selected when the run started. Follow the link in **Summary** to the separate tag run for test, signing and publication results.
3. On failure, retry on the same commit. If a draft exists, keep the same `build_macos` setting. A tag pointing to a different commit stops the job. The workflow never overwrites published files. To change the platform list after publication, release a new version.

Releases also include `retriever-android.apk` for ARM64 and x86-64. The app version comes from the root `Cargo.toml`. In-place updates require a [persistent Android key](android/README.en.md#persistent-key-for-github-actions). With no signing secrets, the build uses a temporary key and adds a warning to the release notes. An incomplete set of secrets or a signing error blocks publication.

By default, a release includes 8 Desktop packages for Linux and Windows. Enabling macOS brings the total to 10. A failure on either Mac architecture blocks publication.

Pushing an existing local tag with `git push origin vX.Y.Z` publishes a release without macOS. Both paths use the [same tag workflow](.github/workflows/build.yml) and [signature verification](SECURITY.en.md#verifying-a-release).

### Installer

Run ShellCheck on the following scripts.

```sh
shellcheck install.sh tests/install.sh .github/release.sh desktop/packaging/*.sh
```

The [installer test](tests/install.sh) runs separately from Cargo. It requires root privileges, `chroot`, and a statically linked BusyBox (`busybox-static`). It exits with code 77 when run without root privileges. Use a disposable virtual machine for the privileged test.

```sh
sudo sh tests/install.sh
```

The test covers installation, upgrades, rollback, and removal in a temporary `chroot`. It simulates downloads, user management, and systemd and OpenRC commands. Test real service behavior separately. Pass a static Linux Retriever binary as the first argument to also test CLI instance management, local updates, updates from a simulated mirror and removal with `--purge`.

### ACME

The default `cargo test` run skips the [certificate issuance and renewal test](docs/en/configuration.md#testing-acme-locally). It requires `pebble`, `openssl`, and `curl` on `PATH`. It uses a local certificate authority and runs without a public domain or root privileges.

```sh
cargo test --locked --lib proxy::acme_test::issue_restart_renew -- --ignored --nocapture
```

### Load tests

See [Local load tests](tests/load.en.md) for a quick check and a full run with HTTP CONNECT, SSH, and a preloaded OCI layer. [Metadata memory measurements](docs/en/load-test.md#memory-use-when-rewriting-metadata) contact public repositories separately.
