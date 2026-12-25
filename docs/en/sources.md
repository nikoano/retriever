# Mirroring packages and files

[English](sources.md) · [Русский](../sources.md) · [简体中文](../zh-CN/sources.md)

Replace `mirror.example.com` with the mirror’s domain name in each client configuration. In this example, a separate reverse proxy on the same host handles HTTPS. It must forward the `Authorization` header and preserve the original path, including any escaped characters. Retriever builds archive links using the external address in `publicUrl`. Set this address without a path or trailing slash.

```yaml
mirror:
  listen: 127.0.0.1:8081
  publicUrl: https://mirror.example.com
  auth:
    password: ${MIRROR_PASSWORD}
  sources:
    helm:
      argo: https://argoproj.github.io/argo-helm/
    fixed:
      node: https://nodejs.org/dist/
upstreams:
  - type: direct
```

Retriever can select a source in three ways.

- **Explicit path.** Use the shared username `reader` with a path such as `/maven/org/…`.
- **Source-specific username.** A client using the username `maven` can request `/org/…` directly from the root of the mirror. All usernames share one password. Retriever rejects requests when the username and explicit path point to different sources.
- **Automatic detection.** Retriever recognizes GitHub release assets, some Maven artifacts, Go modules, and NuGet requests. If only one Helm repository is configured, its index is available at `/index.yaml`. Explicit paths work best for clients that request multiple file types or store only one set of credentials per domain.

On a private network, you can set `mirror.auth.enabled: false`. In this mode, npm and PyPI require explicit path prefixes. When using HTTPS with authentication, store the password in the client’s credential store or a file readable only by its owner. Keep passwords out of source code and URLs.

## Endpoints

| Path from the root | Source-specific username | Content |
|---|---|---|
| `/maven/` | `maven` | Maven Central |
| `/gradle/` | `gradle` | Gradle Plugin Portal in Maven format |
| `/gradle-distributions/` | `gradle-distributions` | Gradle Wrapper distribution archives and checksums |
| `/npm/` | `npm` | Public npm metadata and tarballs |
| `/pypi/simple/` | `pypi` | PyPI Simple API in HTML and JSON, files from files.pythonhosted.org |
| `/helm/argo/` | `helm-argo` | HTTP Helm repository from the example |
| `/cargo/` | `cargo` | crates.io sparse index and archives |
| `/go/` | `go` | proxy.golang.org |
| `/nuget/v3/index.json` | `nuget` | NuGet v3 index, metadata, and nupkg files |
| `/gems/` | `gems` | RubyGems |
| `/composer/` | `composer` | Composer 2 metadata from Packagist and GitHub zipballs |
| `/debian/`, `/debian-security/` | `debian`, `debian-security` | Debian and security updates |
| `/ubuntu/`, `/ubuntu-security/`, `/ubuntu-ports/` | `ubuntu`, `ubuntu-security`, `ubuntu-ports` | Ubuntu, security updates, and ports |
| `/alpine/` | `alpine` | Alpine APK |
| `/rpm/` | `rpm` | Fedora under `/pub/fedora/linux/` |
| `/github/` | `github` | GitHub release assets |
| `/fixed/node/` | `fixed-node` | Node.js files from the example |

### GitHub Releases and fixed sources

For GitHub release assets, replace just the GitHub hostname. In these examples, `curl` prompts for a password.

```sh
curl -fu reader -O https://mirror.example.com/argoproj/argo-helm/releases/download/argo-cd-8.5.7/argo-cd-8.5.7.tgz
curl -fu reader -O https://mirror.example.com/fixed/node/v22.0.0/SHASUMS256.txt
```

Retriever supports `/<owner>/<repo>/releases/download/<tag>/<file>` and `/<owner>/<repo>/releases/latest/download/<file>`. Links must point to an individual release asset. Links to branches or files in the Git tree are unsupported.

For other static file hosts, set `mirror.sources.fixed.<name>` to an HTTPS directory URL. Retriever appends the remaining request path to this URL. Clients cannot change the destination, supply a query string, or follow redirects outside the directory. Retriever passes files through unchanged. All mirror users can access this directory, so keep private data out of it.

## Multiple usernames on one host

For a single mirror host, use `reader`, the shared password and explicit paths such as `/npm/`, `/pypi/simple/`, `/maven/` and `/gradle/`. A source-specific username is useful when a client only accepts a root URL and uses it for one source.

The Basic username helps select a source. It does not restrict access to a particular repository. The `reader` and `admin` accounts have the same permissions. Bearer and Cargo tokens carry only the password, so the path determines the source. Use a shared username for OCI. If a source-specific username conflicts with an explicit path, Retriever returns HTTP 400. A source-specific username on `/v2/` results in 403. A wrong password or unknown username results in 401.

The following observations apply to the client versions and credential stores tested against one host and port.

| Client | Observation | Recommendation |
|---|---|---|
| curl 8.5.0 and pip 25.1 | With two `machine` entries for the same host in a shared `.netrc`, curl chose the first and pip chose the last. Reversing the entries changed the username for both clients. | Keep one `machine` entry for `reader`. Specify the source in the URL. |
| npm 11.19.1 | In `.npmrc`, Basic credentials for `/npm/` took precedence over the root credentials. The last duplicate `_auth` setting won. With `_authToken`, npm sent Bearer. | Scope the token to `//mirror.example.com/npm/`. |
| Maven 3.8.7 | Changing the repository ID between runs changed the username from `settings.xml` for the same parent POM at the same URL. | Use distinct `server` IDs. For a mirror, match its mirror ID. |
| Gradle 9.7.1 | Two repositories with the same URL used different usernames for HEAD in one build, but one username was used for both GET requests. With distinct path prefixes, each request used the expected username. | Use separate URLs with `/maven/` and `/gradle/` for dependencies and plugins. |
| Helm 3.19.0 | Two HTTP repository names for the same URL retained separate logins. During `helm repo update`, both usernames appeared on the same `/index.yaml` path. | Assign each repository its own name. OCI uses registry settings instead. |
| Docker CLI 29.10.0 | In a fresh profile without a credential helper, logging in as `admin` replaced the `reader` entry in `auths` for the same address. | Use one `docker login` with a shared username. Select the registry [in the image name](containers.md). |

The [local test](../../tests/logins.py) requires Linux, Python 3 and an isolated network. It uses `unshare` and `ip` if needed, following the [same isolation rules](../../tests/load.en.md#isolation) as the load test. Run these commands from the repository root.

```sh
cargo build --release --locked
python3 tests/logins.py --binary target/release/retriever
```

By default the test runs the clients it finds in `PATH`. Select clients explicitly with `--clients curl pip npm helm mvn gradle docker`. Docker CLI requires `openssl`. Maven and Gradle require a JDK. The test uses temporary profiles and a random password. Retriever serves two preloaded objects at the same path based on the username, checks rejection cases and accepts Docker logins over HTTPS. The other clients contact a local mock repository that checks the `Authorization` header and reports only the method, path and test username or Bearer scheme. For duplicate entries the test reports the actual choice, which may change between versions.

## Client configuration

### Maven and Gradle

Add entries to the existing `mirrors` and `servers` sections in `~/.m2/settings.xml`. The mirror and server IDs must match.

```xml
<settings>
  <mirrors>
    <mirror>
      <id>retriever</id>
      <mirrorOf>central</mirrorOf>
      <url>https://mirror.example.com/maven/</url>
    </mirror>
  </mirrors>
  <servers>
    <server>
      <id>retriever</id>
      <username>reader</username>
      <password>${env.MIRROR_PASSWORD}</password>
    </server>
  </servers>
</settings>
```

In Gradle, configure the plugin and dependency repositories in `settings.gradle.kts`.

```kotlin
pluginManagement {
    repositories {
        maven("https://mirror.example.com/gradle/") {
            credentials {
                username = "reader"
                password = System.getenv("MIRROR_PASSWORD")
            }
        }
    }
}
dependencyResolutionManagement {
    repositories {
        maven("https://mirror.example.com/maven/") {
            credentials {
                username = "reader"
                password = System.getenv("MIRROR_PASSWORD")
            }
        }
    }
}
```

When changing the Gradle Wrapper URL in `gradle-wrapper.properties`, keep the archive name for the version in use and its verified `distributionSha256Sum`. An example URL is `distributionUrl=https\://mirror.example.com/gradle-distributions/gradle-8.14.2-bin.zip`. Configure [Wrapper authentication separately](https://docs.gradle.org/current/userguide/gradle_wrapper.html#sec:authenticated_download).

### npm and pip

Scope the token to the registry path in your user-level `.npmrc`.

```ini
registry=https://mirror.example.com/npm/
//mirror.example.com/npm/:_authToken=${MIRROR_PASSWORD}
```

The mirror accepts read requests. It does not support publishing, `npm login`, or submitting `npm audit` reports. If a lockfile contains URLs on other hosts, the client may download dependencies directly.

For pip, store credentials in `~/.netrc` with permissions `0600`. An example entry is `machine mirror.example.com login reader password <password>`. On Windows, the file is named `_netrc`. The following command downloads a package without its dependencies.

```sh
python3 -m pip download --index-url https://mirror.example.com/pypi/simple/ --no-deps pip
```

### Helm

```sh
printf '%s' "$MIRROR_PASSWORD" | helm repo add retriever-argo https://mirror.example.com/helm/argo/ --username reader --password-stdin
helm pull retriever-argo/argo-cd --version 8.5.7
```

Each source has its own index. Retriever rewrites links to archives under the configured directory and to GitHub release assets. It filters out versions that have no matching links. Rewriting the index invalidates the signature of `index.yaml`. Retriever serves the archives unchanged.

### Argo CD

For the HTTP chart example, add `podinfo: https://stefanprodan.github.io/podinfo/` under `mirror.sources.helm`. Create a repository Secret and an Application in Argo CD. Supply the password through your project’s secret management system. If an internal certificate authority issued the mirror’s certificate, add its trusted CA certificate to [argocd-tls-certs-cm](https://argo-cd.readthedocs.io/en/stable/operator-manual/declarative-setup/#repositories-using-self-signed-tls-certificates-or-are-signed-by-custom-ca) under the mirror hostname.

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: retriever-podinfo
  namespace: argocd
  labels:
    argocd.argoproj.io/secret-type: repository
type: Opaque
stringData:
  type: helm
  name: retriever-podinfo
  url: https://mirror.example.com/helm/podinfo/
  username: reader
  password: REPLACE_ME
---
apiVersion: argoproj.io/v1alpha1
kind: Application
metadata:
  name: podinfo
  namespace: argocd
spec:
  project: default
  source:
    repoURL: https://mirror.example.com/helm/podinfo/
    chart: podinfo
    targetRevision: 6.7.1
    helm:
      values: |
        replicaCount: 1
  destination:
    server: https://kubernetes.default.svc
    namespace: app
  syncPolicy:
    automated: {}
```

This example assumes an existing `app` namespace and an Argo CD project that allows the specified source and destination. For a different cluster, set `destination.server` to its registered address.

To use the same chart over **OCI**, set both `stringData.url` and `spec.source.repoURL` to `mirror.example.com/ghcr.io/stefanprodan/charts` without a URL scheme. Add `enableOCI: "true"` to `stringData` and keep `type: helm`. OCI does not require the `mirror.sources.helm` section.

Argo CD downloads the chart through the mirror. The container runtime on each node pulls the images referenced in the rendered manifests. [Configure mirroring for the runtime separately](containers.md).

### Cargo and Go

Add the following sections to `~/.cargo/config.toml` for Cargo.

```toml
[source.crates-io]
replace-with = "retriever"

[source.retriever]
registry = "sparse+https://mirror.example.com/cargo/"

[registries.retriever]
index = "sparse+https://mirror.example.com/cargo/"
credential-provider = "cargo:token"
```

Set `CARGO_REGISTRIES_RETRIEVER_TOKEN` to the Cargo registry token. For Go, use `.netrc` and `GOPROXY=https://mirror.example.com/go/`. With the default `GOSUMDB` setting, Retriever forwards checksum requests to `sum.golang.org` over the same upstream. The Go client verifies the responses itself.

### NuGet, RubyGems, and Composer

Add `https://mirror.example.com/nuget/v3/index.json` to the list of NuGet sources and configure a username and password for this source. Use HTTPS even when authentication is disabled because NuGet may reject HTTP when fetching signature verification metadata.

For RubyGems, use `https://mirror.example.com/gems/` as the package source. For Composer 2, configure a repository of type `composer` with the URL `https://mirror.example.com/composer/` and HTTP Basic credentials for the mirror domain. Composer needs the PHP ZIP extension or the unzip utility to download archives through the mirror. Otherwise, it may fall back to cloning from Git.

### System packages

Change only the base URL in the client configuration. Keep the existing distribution name, architecture, components, and signature verification settings.

- **APT on Debian** uses `https://mirror.example.com/debian/` and `https://mirror.example.com/debian-security/`. For authentication, store the mirror domain’s credentials in a file under `/etc/apt/auth.conf.d/` with permissions `0600`.
- **APK** uses `https://mirror.example.com/alpine/v3.24/main`. For a client that lacks authentication support, use a dedicated mirror on a private network.
- **DNF on Fedora** uses `baseurl=https://mirror.example.com/rpm/releases/$releasever/Everything/$basearch/os/`. Replace `metalink` in the relevant repository configuration with this `baseurl`.

## Limitations

- Retriever processes metadata that needs rewriting in memory. Each such document is limited to 64 MiB, including after gzip decompression. Packages and archives stream through the mirror.
- Configuring the mirror leaves Git dependency URLs, downloads from install scripts, and arbitrary URLs in lockfiles unchanged.
- Composer support covers GitHub zipball links. Other archive hosts, audit services, and Git clones may require direct access.
- The outbound transport’s permissions, mirror client credentials, and access to the source are checked independently. The built-in sources are intended for public packages.
