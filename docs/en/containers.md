# Pulling container images through Retriever

[English](containers.md) · [Русский](../containers.md) · [简体中文](../zh-CN/containers.md)

Replace `mirror.example.com` with the domain name of a Retriever instance that has a trusted HTTPS certificate. The examples use the username `reader` and a password unique to the mirror. They cover public images from Docker Hub, Quay, GHCR, and registry.k8s.io.

## Choosing the upstream registry

- When containerd uses Retriever as a mirror, it adds the original registry address to each request in the `ns` query parameter. This lets you keep image names such as `quay.io/argoproj/argocd:v3.1.7` in your manifests.
- When you use Retriever as a registry directly, the first path segment after the hostname identifies the upstream registry. For example, `mirror.example.com/quay.io/argoproj/argocd:v3.1.7` points to Quay.
- If a request has neither `ns` nor a recognized prefix, Retriever uses Docker Hub. To avoid ambiguity, specify the registry explicitly, as in `mirror.example.com/docker.io/library/alpine:3.22`.

The client appends `/v2/` to the hostname automatically. Logging in verifies access to Retriever. Run a separate pull to test the download.

## Docker Engine

```sh
docker login mirror.example.com --username reader
docker pull mirror.example.com/docker.io/library/alpine:3.22
docker pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
docker pull mirror.example.com/ghcr.io/stakater/reloader:v1.4.25
docker pull mirror.example.com/registry.k8s.io/pause:3.10
```

Docker Engine’s built-in [`registry-mirrors` setting](https://docs.docker.com/docker-hub/image-library/mirror/) applies only to Docker Hub. When the image name includes the Retriever hostname, the client selects the credentials for Retriever. Running `docker login mirror.example.com` does not guarantee that the client will send those credentials when Docker transparently redirects requests for `docker.io`.

## Kubernetes with explicit image names

When the image name starts with the Retriever hostname, a standard [imagePullSecret](https://kubernetes.io/docs/concepts/containers/images/#specifying-imagepullsecrets-on-a-pod) in the application namespace is enough. It must contain an entry for `mirror.example.com`. This PodSpec fragment uses a Secret named `retriever-login` of type `kubernetes.io/dockerconfigjson`.

```yaml
imagePullSecrets:
  - name: retriever-login
containers:
  - name: app
    image: mirror.example.com/docker.io/library/alpine:3.22
```

Explicit image names require no mirror configuration on the nodes. To keep the original names, configure the container runtime on every node that can run pods, including server nodes.

## k3s

Merge the mirror settings into the existing `/etc/rancher/k3s/registries.yaml`. Replace `REPLACE_ME` with the password on the node itself. Set the file permissions to `0600` and keep the file out of Git.

```yaml
mirrors:
  docker.io:
    endpoint: ["https://mirror.example.com"]
  quay.io:
    endpoint: ["https://mirror.example.com"]
  ghcr.io:
    endpoint: ["https://mirror.example.com"]
  registry.k8s.io:
    endpoint: ["https://mirror.example.com"]
configs:
  "mirror.example.com":
    auth:
      username: reader
      password: "REPLACE_ME"
```

The changes take effect at the next scheduled restart of `k3s` or `k3s-agent`. See the [k3s documentation](https://docs.k3s.io/installation/private-registry) for version-specific behavior. By default, k3s may fall back to the original registry if the mirror fails. On supported versions, `--disable-default-registry-endpoint` disables this fallback for explicitly configured registries.

To test a pull on the node, run the following command.

```sh
sudo k3s crictl pull quay.io/argoproj/argocd:v3.1.7
```

## Kubernetes with containerd

The active CRI plugin’s `config_path` setting specifies the registry configuration directory. If it is unset, add it to `/etc/containerd/config.toml` using the example for your version. If the TOML section already exists, add the setting to that section and keep the other options intact.

For containerd 2.x with configuration version 3, use the following section.

```toml
[plugins."io.containerd.cri.v1.images".registry]
  config_path = "/etc/containerd/certs.d"
```

For containerd 1.x with configuration version 2, use this section instead.

```toml
[plugins."io.containerd.grpc.v1.cri".registry]
  config_path = "/etc/containerd/certs.d"
```

Restart containerd after changing its main configuration file. Changes to `hosts.toml` take effect without a restart. See the [containerd registry configuration guide](https://github.com/containerd/containerd/blob/main/docs/hosts.md) for details.

## k0s with embedded containerd

On k0s 1.36 or later with the default managed configuration, set the registry directory in `/etc/k0s/containerd.d/cri-registry.toml`.

```toml
version = 3

[plugins."io.containerd.cri.v1.images".registry]
  config_path = "/etc/k0s/containerd.d/certs.d"
```

If a registry directory is already configured, use it. For earlier versions, check the configuration format in the [k0s documentation](https://docs.k0sproject.io/stable/runtime/#configuring-oci-registry-mirrors). For an external CRI runtime, follow its own configuration instructions.

## hosts.toml for containerd and k0s

Each upstream registry needs its own file under `config_path`, such as `quay.io/hosts.toml`. For Docker Hub, name the directory `docker.io` and set `server` to `https://registry-1.docker.io`. The Quay example below allows fallback to the original registry if the mirror fails.

```toml
server = "https://quay.io"

[host."https://mirror.example.com"]
  capabilities = ["pull", "resolve"]

  [host."https://mirror.example.com".header]
    Authorization = "Basic REPLACE_WITH_BASE64"
```

Replace `REPLACE_WITH_BASE64` with the Base64 encoding of `reader:password`. The input must have no trailing newline. Set the header only in the Retriever host section. Base64 is easy to decode, so set the file permissions to `0600`. If authentication is explicitly disabled on the mirror, remove the entire nested `header` section.

The `resolve` capability lets the mirror decide which digest a tag refers to. Pin images by digest for predictable deployments. If direct access to the original registry is prohibited, putting the mirror first still allows fallback. For each registry, set Retriever as the only `server` and place its settings at the top level as described in the containerd documentation. Alternatively, specify the Retriever hostname explicitly in the PodSpec.

## Podman and CRI-O

Podman accepts an explicit mirror address in the image name.

```sh
podman login --username reader mirror.example.com
podman pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
```

For transparent mirroring, [containers/image](https://github.com/containers/image/blob/main/docs/containers-registries.conf.5.md) reads `registries.conf`. Add the registries to the existing configuration or create `/etc/containers/registries.conf.d/50-retriever.conf` if no other files define the same prefixes. Include the original registry address in the path on the mirror.

```toml
[[registry]]
location = "quay.io"

[[registry.mirror]]
location = "mirror.example.com/quay.io"

[[registry]]
location = "docker.io"

[[registry.mirror]]
location = "mirror.example.com/docker.io"
```

Follow the same pattern for `ghcr.io` and `registry.k8s.io`. The original registry remains available as a fallback. To prevent direct access, replace the mirror configuration with a direct mapping.

```toml
[[registry]]
prefix = "quay.io"
location = "mirror.example.com/quay.io"
```

[Podman](https://docs.podman.io/en/latest/markdown/podman-login.1.html) uses the credentials of the user running the pull. For persistent credentials, specify `--authfile` for both login and pull. CRI-O runs separately. For transparent authentication on the node, add an entry for `mirror.example.com` to the file specified by [`global_auth_file`](https://github.com/cri-o/cri-o/blob/main/docs/crio.conf.5.md) in `[crio.image]`. If credentials are not yet configured, create a dedicated file on a machine with Podman.

```sh
sudo podman login --authfile /etc/crio/retriever-auth.json --username reader mirror.example.com
sudo chmod 600 /etc/crio/retriever-auth.json
```

```toml
[crio.image]
global_auth_file = "/etc/crio/retriever-auth.json"
```

## Verifying the route

On a Kubernetes node with CRI configured, test the pull with `crictl pull`. For `ctr`, pass `--hosts-dir` explicitly. When fallback is enabled, a successful pull alone cannot confirm that the request went through the mirror. To verify the route, match requests to Retriever against the container runtime logs.
