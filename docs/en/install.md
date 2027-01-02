# Installing Retriever on Linux

[English](install.md) · [Русский](../install.md) · [简体中文](../zh-CN/install.md)

The service runs on Linux amd64 and arm64 with systemd or OpenRC. Installation requires root privileges. Downloading a release requires `curl`, a set of trusted CA certificates, and `sha256sum`. The installer uses `runuser` or `su` (including BusyBox `su`) to validate the configuration. It runs under POSIX sh, including BusyBox ash. On Alpine, run the commands as root and omit `sudo`.

Installation and service management have been tested in isolated amd64 virtual machines running Ubuntu 22.04, Debian 12, Rocky Linux 9, and Alpine 3.22 and 3.24. Each test used the distribution’s own systemd or OpenRC, two Retriever instances, and a local HTTPS server hosting the release files. The tests required no access to GitHub.

## First installation

Once a release is available on GitHub, this command downloads `install.sh` from the latest release and runs it as root.

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install
```

To review the script first, download `install.sh` separately, inspect it, and run `sudo sh install.sh install`.

To install a specific version, download `retriever-linux-amd64` or `retriever-linux-arm64` and `SHA256SUMS` from the same release. The following example checks the amd64 binary in the download directory.

```sh
grep '  retriever-linux-amd64$' SHA256SUMS | sha256sum -c -
```

Once the checksum matches, make the binary executable and install the service.

```sh
chmod +x retriever-linux-amd64
sudo ./retriever-linux-amd64 install
```

The installer checks SHA-256 whenever it downloads a binary for installation or an update. If `cosign` is on the installer’s system `PATH` (for example, at `/usr/local/bin/cosign`), the installer takes the `vX.Y.Z` tag from the mirror URL or resolves the latest GitHub release to an exact tag, downloads the files for that tag, and verifies the binary’s signature with Cosign 3. Verification checks the Retriever release workflow, the tag, and the GitHub OIDC issuer. If the installer cannot resolve the tag, download the signature, or verify it, it stops before running the new binary.

Without `cosign`, installation and updates proceed with a warning. In this case the installer checks only the SHA-256 checksum from the same release. This detects file corruption but cannot establish the publisher’s identity.

Automatic signature verification covers only the downloaded binary. To [verify the installer itself with Cosign](../../SECURITY.en.md#verifying-a-release) before running it, download the script and signature from a specific release. The script on a branch may differ from the signed `install.sh`. Running `install` from a local binary requires no network access.

The installer creates the `retriever` system user and group, then validates the configuration as that user. If validation fails, the installer stops before installing the binary or registering the instance. It preserves any configuration prepared in advance.

After validation, the installer places the binary at `/usr/local/bin/retriever`, enables the service at boot, and starts it. It creates the `/usr/local/bin/retr` symlink only if the name is available. If the name is taken, use `/usr/local/bin/retriever` in place of `retr` throughout this guide.

Running `install` again keeps the existing binary and YAML file, rewrites the service definition, and restarts the service. If another program has replaced the installed binary at the same path, the installer stops. Check which program owns the file before resolving the conflict.

If `/etc/retriever/config.yaml` is missing, the installer starts a SOCKS5 proxy on `127.0.0.1:1080` with direct internet access. Any local user can connect. An existing YAML file or the `install -i` wizard selects a different initial configuration.

Run install, update, and uninstall operations one at a time.

## Terminal interface

Interactive installation requires a terminal. In an SSH session with a TTY, the installer reads input from `/dev/tty` even when the script is piped to the shell.

The installer checks terminal access before downloading Retriever. If the wizard cannot take control of the terminal, installation stops before any system changes. In a root shell, the command also works without `sudo`.

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- install -i
```

Installation stays noninteractive without `-i`. With `-i`, the wizard prepares YAML before the service starts. Cancellation stops installation. If validation as the service user fails, the installer restores the previous YAML. The command for a named instance is `sudo retr install -i --instance office`. Each instance needs its own ports.

Each section also has a direct command after installation.

```sh
retr tui
retr setup -c ./config.yaml
retr env
```

CLI help, checks and terminal menus use the first nonempty value of `LC_ALL`, `LC_MESSAGES` and `LANG`. For example, `LC_ALL=zh_CN.UTF-8 retr tui` selects Simplified Chinese. English, Russian and Chinese locales are supported. With an unrecognized or unset locale, help and checks use English, while the terminal menus, installer and update messages use Russian. Remote agent responses and third-party diagnostics retain their original language.

- `retr tui` opens the menu. Arrow keys move the cursor, Space toggles a selection, Enter opens an item and Esc goes back. Y or Д confirms a write. Exiting the TUI leaves running services alone.
- `retr setup` creates or edits YAML. An explicit `-c` or `--instance` takes precedence over `RETR_CONFIG`, then the installed `/etc/retriever/config.yaml`. With no override or installed configuration the wizard uses `config.yaml` in the current directory. Adding sections regenerates YAML without comments. For precise changes, `$EDITOR` (a program name without arguments, default `vi`) opens the draft including secrets. The wizard keeps one backup at `<path>.retr.bak` with mode `0600`. Undo is available in the wizard until the file changes again. Restarting a registered service requires separate confirmation.
- Choose `127.0.0.1`, `0.0.0.0` or **Manual input** for a custom IPv4 or IPv6 address. Set the port separately. Enter a path or browse files on the machine running the TUI. Enter opens a directory or selects a file, Backspace goes up, and `/` searches by name. SSH fields in Text mode accept multiline pastes. Ctrl+N adds a line.
- **Secrets are visible in inputs and previews.** Inline keys are saved in plain YAML. [Automatic SSH verification](ssh.md) requires a reachable server when creating the profile.
- `retr env` runs as the current user without a running service, Agent or Hub. Tab switches columns and Space selects a mirror or proxy for each client. Addresses come from manual input, local YAML listeners or the [Hub catalog](management.md#service-catalog-for-desktop). Shared and per-client settings, checks and a choice of replacements are available before writing. [Templates](../../desktop/README.en.md#templates) are saved to new files without running commands.
- Forms and the last backup for each tool are stored **unencrypted** in `$XDG_CONFIG_HOME/retriever/environment.json` (default `~/.config/retriever/environment.json`, mode `0600`). They may include passwords. Saving a Hub token requires separate confirmation. Undo skips fields edited manually since the last write. Different edits to a shared file require separate operations.

Personal tools use the regular account. The overview and Hub report screens read the HTTP(S) `dashboard`. An HTTP 401 response prompts for credentials. Refresh runs while the screen is open.

### Local process and Agent control

On Linux, `retr tui -c ./config.yaml` in an SSH session with a TTY controls the process started with `retr run -c ./config.yaml`. Installed services use `sudo retr tui` or `sudo retr tui --instance office`. An environment-only launch uses the path `config.yaml` in the process working directory as its identifier. Each instance needs a separate path. After a binary upgrade the new local channel starts with the next process launch.

**Process and agent management** works without Telegram or a dashboard. The abstract Unix socket is restricted to the process owner and root in the same network namespace. Access includes reading secrets and switching services. Separate system accounts isolate different owners. The web dashboard stays read-only.

- Live statistics cover listeners, upstreams, SSH sessions, certificates and cache. DNS resolvers, SmartDNS sources and GeoIP are also available. Actions include domain checks, refreshing sources, clearing the DNS and mirror caches and reconnecting SSH. Reconnection may interrupt transfers.
- **Hub · manage agents** shows permissions and the latest result. The Agent sets its own [role](management.md). Confirmation queues a job. Refresh shows the result after the Agent polls the Hub.
- **Retriever configuration** opens the file draft. It supports templates, nested field editing, adding and changing bot settings and QR export of one compatible upstream. The main menu generates UUIDs and REALITY keys. Copies of startup or temporary settings include secrets and expanded environment values.
- **Apply temporarily · Doctor and rollback** checks the draft in the running process environment and working directory. Bot settings and routing stay unchanged. Successful checks allow 90 seconds to confirm. Timed trials revert to the previous working configuration after `telegram.rollbackTimeout` (default 5 minutes), even after an SSH disconnect. Local controls can cancel the timer, roll back immediately or restore startup settings. Untimed changes last until restart or replacement. Saving YAML to disk is a separate action.

If a TUI trial cannot roll back, for example because a port is busy, Retriever closes the unconfirmed listeners and retries every 5 seconds. If the previous configuration was temporary, Retriever also tries the startup configuration when the previous one fails.

## Managing the service

```sh
sudo retr status
sudo retr logs
sudo retr stop
sudo retr start
sudo retr restart
sudo retr disable
sudo retr enable
```

`enable` and `disable` control whether the service starts at boot. `logs` shows the last 100 lines from journald or, on OpenRC, from `/var/log/retriever.log`. The standard `systemctl` and `rc-service` commands also work.

If the service fails to start, check `sudo retr logs`. For example, a port conflict may cause OpenRC to restart the child process repeatedly. Between attempts, `retr status` reports that Retriever has exited. Both commands accept `--instance office` for a named instance.

When stopping or restarting the service, allow time for [active transfers to finish](configuration.md#graceful-shutdown). The service manager’s stop timeout must exceed Retriever’s `shutdownTimeout`, which defaults to `30s`.

The configuration file belongs to `root:retriever` and has mode `0640`. The service account needs read access to keys and certificates. After editing the YAML file, validate the configuration and restart the service.

```sh
sudo -u retriever sh -c 'cd /var/lib/retriever/config && retriever check --config /etc/retriever/config.yaml'
sudo retr restart
```

The service resolves relative paths from its working directory, `/var/lib/retriever/config/`. Absolute paths to keys and certificates let the configuration check use the same files from any working directory. The service does not inherit environment variables from the terminal. It receives `CAP_NET_BIND_SERVICE` so it can bind to ports below 1024.

During a typical installation or update, the installer validates each configuration from the instance’s working directory with a clean environment. If it detects custom systemd environment settings, a service drop-in directory, or an OpenRC configuration file in `/etc/conf.d/`, it warns and uses the caller’s environment for validation. It does not load the service’s environment files automatically.

If the YAML file contains `${NAME}` substitutions, pass the same values to the installer that the service will use. Keep in mind that `sudo` may filter them out. If several instances need different values for the same variable, use separate access-controlled configuration files without substitutions.

## Multiple instances

Each additional instance needs a separate configuration file, such as `/etc/retriever/office.yaml`, and a different port. Instance names must start with an ASCII letter or digit. The remaining characters may also include `-` and `_`. The name `config` is reserved.

```sh
sudo retr install --instance office
sudo retr status --instance office
sudo retr logs --instance office
sudo retr restart --instance office
```

The service name is `retriever@office.service` on systemd and `retriever.office` on OpenRC. The working directory is `/var/lib/retriever/office/`. All instances run under the same user account. To keep their secrets separate, isolate the instances, for example in separate containers.

## Updates and removal

```sh
retr update --check
sudo retr update
```

The `update` command replaces the binary shared by all instances. Uninstalling also affects all instances. To refresh a service definition, run `install` again for that instance.

During an update, the installer uses the new binary to validate the configurations of running services, then atomically replaces the old binary and restarts only the active services. If a service is down immediately after the restart, the installer restores the previous binary and tries to restart the services with it.

### Check the stable release

`retr update --check` reports availability without downloading a package, replacing files or restarting services. In `retr tui` the update action asks for confirmation covering all instances. Running `sudo retr update` is explicit confirmation. Normal updates skip equal or older versions and reject a release change after TUI confirmation. A timed trial reported by a reachable local instance blocks installation.

The default update path needs GitHub or a mirror. Installation requires Cosign 3 in `PATH` and access to Sigstore. Retriever verifies SHA-256, the binary signature and release tag, then rechecks the installed version under a lock. Downloads finish before services stop. The route configuration comes from `-c`, `RETR_CONFIG` or the installed `/etc/retriever/config.yaml`. For example, `sudo retr update --check -c /etc/retriever/office.yaml` selects the office route. The binary remains shared. Relative key paths use the command’s working directory.

`retr run` checks one minute after startup and daily thereafter using the startup settings. A new release appears in the log (including container logs), the main Telegram menu and the local web dashboard. Telegram and Hub do not install updates. Docker and Kubernetes replace containers using the existing volumes. A release notification does not confirm that the image tag `latest` has moved.

### Choosing an update source

The `update` command requires `flock` from util-linux or BusyBox. A second update fails while another update or rollback is in progress. The lock is released automatically when the installer exits.

Without `updates.mirror` the default source is the latest stable GitHub release. Starting with 0.8.0, you can choose one of two other sources. To upgrade an older installation, download and verify `install.sh` from 0.8.0 or later, then pass the same options to `sudo sh install.sh update`.

For an offline update, use a trusted local binary for your architecture. The amd64 example assumes you have already verified the file’s authenticity. With `--from`, the installer skips checksum and signature downloads. It copies a regular file, rejects symlinks and runs the version check as the service user even if all instances are stopped.

Check the version you select with `--from` or `--mirror`. The Linux CLI installer does not compare it with the installed version, so it can also install an older release.

```sh
sudo retr update --from ./retriever-linux-amd64
```

For `--mirror`, use an HTTPS release directory URL ending in `vX.Y.Z`. Both a static server and a [GitHub Releases mirror](sources.md) can serve this path. The directory must contain `SHA256SUMS`, the binary for the selected architecture and, when Cosign is installed, `<binary name>.sigstore.json`. The installer checks that the binary version matches the directory tag. Signature verification still uses the Retriever release workflow on GitHub. The installer skips the GitHub lookup for the latest release.

```sh
sudo retr update --mirror https://mirror.example.org/nikoano/retriever/releases/download/v0.15.1
```

If the mirror requires authentication, append `--netrc-file /root/retriever.netrc`. Use a dedicated file with mode `0600` containing the line `machine mirror.example.org login reader password REPLACE_WITH_PASSWORD`. Replace the hostname and password with your own. With this option the mirror must serve files without redirects.

You can also update with the script from the latest release.

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- update
```

### Removal

```sh
sudo retr uninstall
```

Uninstalling requires no network access. The `uninstall` command removes the services, the binary, and its short symlink. It keeps the user account, configurations, and working directories, including keys and cached files, for a future installation.

For a **full removal**, run `sudo retr uninstall --purge` instead of the standard `uninstall` command. This also removes the system user, the YAML files for registered instances, and the entire contents of their working directories. Files in other directories remain in place.

You can also perform a standard uninstall with the script from the latest release.

```sh
curl -fsSL https://github.com/nikoano/retriever/releases/latest/download/install.sh | sudo sh -s -- uninstall
```
