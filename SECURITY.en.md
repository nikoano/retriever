# Retriever security

[English](SECURITY.en.md) · [Русский](SECURITY.md) · [简体中文](SECURITY.zh-CN.md)

## Reporting a vulnerability

Use the [GitHub Security Advisories form](https://github.com/nikoano/retriever/security/advisories/new) to report a vulnerability privately. The form becomes available when the repository owner enables [private vulnerability reporting](https://docs.github.com/en/code-security/how-tos/report-and-fix-vulnerabilities/configure-vulnerability-reporting/configure-for-a-repository). If the form is unavailable, open a public issue asking for a private contact channel. Keep the details of the vulnerability out of the issue.

In the private report, include the Retriever version, operating system, CPU architecture, installation method, affected mode, a minimal configuration, and the expected and actual behavior. Remove passwords, keys, tokens, authorization headers, and signed URLs from examples and logs.

## Verifying a release

For tags matching `vX.Y.Z`, the [release workflow](.github/workflows/build.yml) signs both binaries, `install.sh`, and `SHA256SUMS` using [Cosign and GitHub OIDC](https://docs.sigstore.dev/quickstart/quickstart-ci/). GitHub Releases includes a separate `.sigstore.json` bundle for each signed file. For the image on GHCR, the workflow signs the digest of the image index covering amd64 and arm64.

The following example requires [Cosign 3](https://docs.sigstore.dev/cosign/system_config/installation/) and applies to Linux amd64 once version 0.8.0 is published. Set `tag` to the exact release you expect. For arm64, use `asset=retriever-linux-arm64`. Run the commands in an empty directory.

```sh
set -eu
tag=v0.8.0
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

After successful verification, install the local binary with `chmod +x "$asset" && sudo "./$asset" install`. To verify the installer or the checksum file, repeat the verification with `asset=install.sh` or `asset=SHA256SUMS`. The script on a branch may differ from the one in a specific release.

Verify the image in the same shell using the same `identity` and `issuer`.

```sh
image="ghcr.io/nikoano/retriever:${tag#v}"
cosign verify --certificate-identity "$identity" \
  --certificate-oidc-issuer "$issuer" "$image"
```

Pin the verified digest in the image reference for deployment. Stop the installation if the signature, workflow path, or tag differs from what you expect.

Since version 0.1.2, the [installer](docs/en/install.md) checks the SHA-256 checksum of the downloaded binary. When Cosign is on the system `PATH`, the installer also requires a valid signature for the exact tag and workflow. Without Cosign, it prints a warning and continues with only the checksum check. To verify the installer itself before running it, use the signature bundle from the release. The `retr update` command uses the installer embedded in the currently installed version. Installing a local binary and running Retriever require no access to Sigstore.

## Access controls

- Use separate credentials for the mirror, general-purpose proxies, and SSH. Proxy users can reach destinations accessible from the exit host. The mirror only allows configured sources.
- Use `--no-auth` only for a mirror on an isolated network. Protect unencrypted SOCKS5 and HTTP connections with a secure network channel.
- The [SSH client](docs/en/ssh.md#verifying-the-host-key) checks the server key against `knownHosts`, `knownHostsContent`, or `serverHostKey`. If all three are absent, it uses the process account’s `~/.ssh/known_hosts` file. Retriever rejects `known_hosts` lists containing OpenSSH markers.
- The service account must have no write access to `authorizedKeys`, `knownHosts`, configuration files, or their parent directories. Keep private keys out of command-line arguments. A public reverse tunnel exposes the client’s service to everyone who can reach the forwarded port.
- Restrict access to private keys, the ACME directory, the cache, and configuration files containing passwords to the service account and administrators.

- [Prometheus metrics](docs/en/metrics.md) use a separate listener. Non-loopback addresses require separate credentials. Restrict access to the monitoring network and use TLS for remote scrapes.
- Enabling [UDP](docs/en/udp.md) gives clients access to UDP endpoints reachable from the selected upstream. Restrict this feature to trusted clients.
