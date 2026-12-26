# Contributing to Retriever

[English](CONTRIBUTING.en.md) · [Русский](CONTRIBUTING.md) · [简体中文](CONTRIBUTING.zh-CN.md)

## Prerequisites

Building on Linux requires Rust, a C compiler, and CMake. The repository pins Rust 1.100.1, including `rustfmt` and `clippy`, in [rust-toolchain.toml](rust-toolchain.toml). The standard tests use `ssh-keygen` to generate SSH keys and `openssl` to test TLS key loading. On the first build, Cargo downloads dependencies from crates.io and a [pinned revision of russh](docs/en/ssh.md#ssh-library-version) from GitHub.

Run all commands from the repository root.

## Where to make changes

- `src/main.rs` handles CLI commands and starts services. `src/config.rs` merges and validates settings from YAML, environment variables, and CLI options.
- `src/proxy.rs` handles incoming connections and TLS. `src/net.rs` selects the outbound connection. The SSH client, server, and connection pool live in `src/ssh/`.
- `src/mirror.rs` handles authentication and downloads through the mirror. OCI routes are in `src/oci.rs`. Other sources and metadata processing are in `src/packages/`. The disk cache is in `src/cache.rs`.
- `install.sh` installs Retriever and manages services. The build embeds the script in the binary through `src/service.rs`, so rebuild the binary before testing script changes through the CLI.

For a bug fix, add a test that reproduces the problem before the fix. Unit tests live alongside the code. Integration tests for the proxy and mirror are in `tests/proxy.rs` and `tests/gateway.rs`.

When changing a setting, check the [configuration guide](docs/en/configuration.md) and both the YAML and `.env` versions of each affected [example](examples/configs/README.en.md). Use environment variable placeholders for secrets. Record changes in behavior in all three versions of the [changelog](CHANGELOG.en.md). GitHub Actions uses the Russian `CHANGELOG.md` for release notes.

## GitHub Actions

The [build workflow](.github/workflows/build.yml) checks formatting, runs ShellCheck, and tests the installer and release scripts. The amd64 and arm64 runners each run Clippy, the Cargo tests and the local ACME test with Pebble, then build a binary with musl. On both architectures, CI builds the image and [runs it](tests/deploy.py) with eight configurations from the Compose and Kubernetes examples. It checks `/v2/` with and without a password for the mirror, then tests DoT, DoH and writable storage for SmartDNS. These checks use temporary certificates and require no cluster access. The amd64 runner also compares the YAML and ENV pairs in `examples/configs`. See [Building the image](docs/en/deploy.md#building-the-image) to reproduce the build on Linux.

CI checks `Cargo.lock` against the RustSec database with `cargo audit` and checks dependency licenses with `cargo deny --locked check licenses` using [deny.toml](deny.toml). Both checks also run weekly. Known vulnerabilities block releases. Warnings about unmaintained dependencies appear in the logs. Dependabot checks for Cargo and GitHub Actions updates weekly.

## Local checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

With [cargo-audit](https://github.com/rustsec/rustsec/tree/main/cargo-audit) and [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) installed, run the dependency checks locally.

```sh
cargo audit
cargo deny --locked check licenses
```

In your change description, explain what changed, how to reproduce it, and which checks passed. Mention any checks you skipped and why.

### Configuration examples

The [example checker](tests/config_examples.py) requires Python 3 with PyYAML, `ssh-keygen`, `openssl`, `sh`, `bash`, and `docker compose`. It generates temporary keys and a certificate, runs `retriever check`, and compares each YAML file with its `.env` counterpart as read by both shells and Compose. It does not start services or containers. Only run this check with trusted examples, since both shells execute the contents of the `.env` files.

```sh
cargo build --release --locked
python3 tests/config_examples.py --binary target/release/retriever
```

### Release checks

```sh
python3 tests/release.py
```

[The release test](tests/release.py) checks tag creation, dispatch, release notes, assets, signatures, version selection for `latest` and recovery from interrupted releases with local stand-ins for Git, GitHub CLI, Docker and Cosign.

### Publishing a release

The selected branch must contain version `X.Y.Z` in `Cargo.toml` and one nonempty `## X.Y.Z` section in `CHANGELOG.md`. Leave GitHub Release creation to the workflow.

1. Open [Actions → Release](https://github.com/nikoano/retriever/actions/workflows/release.yml), click **Run workflow**, choose the branch and confirm. The button appears once the workflow is on the default branch.
2. The job creates `vX.Y.Z` at the commit selected when the run started. Follow the link in **Summary** to the separate tag run for test, signing and publication results.
3. If a run fails, retry it on the same commit. A tag pointing to a different commit stops the job. The workflow never moves tags. For the next release, update the version and changelog.

Pushing an existing local tag with `git push origin vX.Y.Z` also triggers publication. Both paths use the [same tag workflow](.github/workflows/build.yml) and [signature verification](SECURITY.en.md#verifying-a-release).

### Installer

Run ShellCheck on the following scripts.

```sh
shellcheck install.sh tests/install.sh .github/release.sh
```

The [installer test](tests/install.sh) runs separately from Cargo. It requires root privileges, `chroot`, and a statically linked BusyBox (`busybox-static`). It exits with code 77 when run without root privileges. Use a disposable virtual machine for the privileged test.

```sh
sudo sh tests/install.sh
```

The test covers installation, upgrades, rollback, and removal in a temporary `chroot`. It simulates downloads, user management, and systemd and OpenRC commands. Test real service behavior separately.

### ACME

The default `cargo test` run skips the [certificate issuance and renewal test](docs/en/configuration.md#testing-acme-locally). It requires `pebble`, `openssl`, and `curl` on `PATH`. It uses a local certificate authority and runs without a public domain or root privileges.

```sh
cargo test --locked --bin retriever proxy::acme_test::issue_restart_renew -- --ignored --nocapture
```

### Load tests

See [Local load tests](tests/load.en.md) for a quick check and a full run with HTTP CONNECT, SSH, and a preloaded OCI layer. [Metadata memory measurements](docs/en/load-test.md#memory-use-when-rewriting-metadata) contact public repositories separately.
