use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::json;

const REGISTRIES: [&str; 4] = ["docker.io", "ghcr.io", "quay.io", "registry.k8s.io"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
	Engine,
	BuildKit,
	Containerd,
	K3s,
	K0s,
	Podman,
	Crio,
	Kubernetes,
	Helm,
	Argo,
	Poetry,
	Environment,
	Debian,
	Ubuntu,
	Apk,
	Dnf,
}
pub const TARGETS: [(Target, &str); 16] = [
	(Target::Engine, "Docker Engine"),
	(Target::BuildKit, "BuildKit"),
	(Target::Containerd, "containerd"),
	(Target::K3s, "k3s"),
	(Target::K0s, "k0s"),
	(Target::Podman, "Podman"),
	(Target::Crio, "CRI-O"),
	(Target::Kubernetes, "Kubernetes"),
	(Target::Helm, "Helm"),
	(Target::Argo, "Argo CD"),
	(Target::Poetry, "Poetry"),
	(Target::Environment, "HTTP_PROXY"),
	(Target::Debian, "APT · Debian"),
	(Target::Ubuntu, "APT · Ubuntu"),
	(Target::Apk, "APK"),
	(Target::Dnf, "DNF"),
];

pub struct Output {
	pub path: String,
	pub preview: String,
	pub content: String,
}

impl Output {
	pub fn private(&self) -> bool {
		self.preview != self.content
	}
	pub fn save(&self, path: &Path) -> Result<()> {
		let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context(t(
			"Проверьте путь",
			"Check the path",
			"请检查路径",
		))?)?;
		tmp.write_all(self.content.as_bytes())?;
		tmp.as_file().sync_all()?;
		tmp.persist_noclobber(path).context(t(
			"Укажите новое имя файла",
			"Specify a new file name",
			"请指定新文件名",
		))?;
		Ok(())
	}
}

impl Target {
	pub fn proxy(self) -> bool {
		matches!(self, Self::Engine | Self::Environment)
	}
	pub fn credentials(self) -> bool {
		matches!(
			self,
			Self::Containerd
				| Self::K0s
				| Self::K3s
				| Self::Kubernetes
				| Self::Crio
				| Self::Argo
				| Self::Debian
				| Self::Ubuntu
				| Self::Dnf
		)
	}

	pub fn generate(self, form: &Form, parameter: &str) -> Result<Vec<Output>> {
		let mut input = form.clone();
		if !self.proxy() {
			input.proxy.clear();
			input.proxy_user.clear();
			input.proxy_password.clear();
			input.exclude.clear();
		}
		if !self.credentials() {
			input.password.clear();
		}
		if self == Self::Environment {
			input.mirror.clear();
		}
		let real = self.render(&input, parameter)?;
		for secret in [&mut input.password, &mut input.proxy_password] {
			if !secret.is_empty() {
				*secret = if secret == "********" {
					"*********"
				} else {
					"********"
				}
				.into();
			}
		}
		let masked = self.render(&input, parameter)?;
		Ok(real
			.into_iter()
			.zip(masked)
			.map(|((path, content), (_, preview))| Output {
				path,
				preview,
				content,
			})
			.collect())
	}

	fn render(self, form: &Form, param: &str) -> Result<Vec<(String, String)>> {
		let url = form.mirror_url()?;
		let proxy = form.proxy_url(Tool::Npm)?;
		let pass = &form.password;
		let auth = !pass.is_empty();
		let mut out = vec![];
		let mut add = |path: &str, text: String| {
			out.push((path.to_owned(), text.trim_end().to_owned() + "\n"))
		};
		let proxy = proxy.as_ref().map(|u| u.as_str().trim_end_matches('/'));
		if self == Self::Environment {
			let url = proxy.context(t(
				"Укажите HTTP(S)-прокси",
				"Specify an HTTP(S) proxy",
				"请指定 HTTP(S) 代理",
			))?;
			let mut sh = String::new();
			let mut ps = String::new();
			for (key, value) in [
				("HTTP_PROXY", url),
				("HTTPS_PROXY", url),
				("NO_PROXY", &form.exclude),
			] {
				if value.is_empty() {
					continue;
				}
				ps += &format!("$env:{key} = '{}'\n", value.replace('\'', "''"));
				sh += &format!(
					"export {key}='{}'\nexport {}=\"${key}\"\n",
					value.replace('\'', "'\\''"),
					key.to_lowercase()
				);
			}
			add("proxy.ps1", ps);
			add("proxy.sh", sh);
			return Ok(out);
		}
		if let Some(u) = &url {
			ensure!(
				u.scheme() == "https"
					&& u.host_str()
						.unwrap()
						.chars()
						.all(|c| c.is_ascii_alphanumeric() || ".-_[]:".contains(c)),
				t(
					"Для сервера укажите домен HTTPS без пути",
					"Specify the server HTTPS domain without a path",
					"请指定不含路径的服务器 HTTPS 域名"
				)
			);
		}
		if self == Self::Engine {
			ensure!(
				proxy.is_some() || url.is_some(),
				t(
					"Нужен адрес зеркала или прокси",
					"Mirror or proxy address required",
					"需要镜像或代理地址"
				)
			);
			let mut config = json!({});
			if let Some(url) = url {
				config["registry-mirrors"] = json!([url.as_str().trim_end_matches('/')]);
			}
			if let Some(proxy) = proxy {
				config["proxies"] = json!({"http-proxy":proxy,"https-proxy":proxy});
				if !form.exclude.is_empty() {
					config["proxies"]["no-proxy"] = json!(form.exclude);
				}
			}
			add(
				"/etc/docker/daemon.json",
				serde_json::to_string_pretty(&config)?,
			);
			return Ok(out);
		}
		let url = url.context(t("Укажите зеркало", "Specify a mirror", "请指定镜像"))?;
		let base = url.as_str().trim_end_matches('/');
		let host = base.strip_prefix("https://").unwrap();
		let basic = STANDARD.encode(format!("reader:{pass}"));
		let docker = json!({"auths":{(host):{"auth":basic}}});
		let param = param.trim();
		ensure!(
			param.len() <= 100
				&& param
					.chars()
					.all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
				&& !param.contains("..")
				&& !param.starts_with(['.', '-']),
			t(
				"Проверьте имя источника или версию",
				"Check source name or version",
				"请检查来源名称或版本"
			)
		);
		match self {
			Self::BuildKit => {
				let mut text = String::new();
				for name in REGISTRIES {
					text += &format!("[registry.\"{name}\"]\n  mirrors = [\"{host}\"]\n\n");
				}
				add("/etc/buildkit/buildkitd.toml", text);
			}
			Self::K3s => {
				let mut text = "mirrors:\n".to_string();
				for name in REGISTRIES {
					text += &format!("  {name}:\n    endpoint: [\"{base}\"]\n");
				}
				if auth {
					text += &format!(
						"configs:\n  \"{host}\":\n    auth:\n      username: reader\n      password: {}\n",
						json!(pass)
					);
				}
				add("/etc/rancher/k3s/registries.yaml", text);
			}
			Self::Containerd | Self::K0s => {
				let (dir, config) = if self == Self::K0s {
					(
						"/etc/k0s/containerd.d/certs.d",
						"/etc/k0s/containerd.d/cri-registry.toml",
					)
				} else {
					("/etc/containerd/certs.d", "/etc/containerd/config.toml")
				};
				add(
					config,
					format!(
						"version = 3\n[plugins.\"io.containerd.cri.v1.images\".registry]\n  config_path = \"{dir}\""
					),
				);
				for name in REGISTRIES {
					let origin = if name == "docker.io" {
						"registry-1.docker.io"
					} else {
						name
					};
					let mut text = format!(
						"server = \"https://{origin}\"\n\n[host.\"{base}\"]\n  capabilities = [\"pull\", \"resolve\"]\n"
					);
					if auth {
						text += &format!(
							"\n[host.\"{base}\".header]\n  Authorization = \"Basic {basic}\"\n"
						);
					}
					add(&format!("{dir}/{name}/hosts.toml"), text);
				}
			}
			Self::Podman | Self::Crio => {
				let mut text = String::new();
				for name in REGISTRIES {
					text += &format!(
						"[[registry]]\nlocation = \"{name}\"\n[[registry.mirror]]\nlocation = \"{host}/{name}\"\n\n"
					);
				}
				add("/etc/containers/registries.conf.d/50-retriever.conf", text);
				if self == Self::Crio && auth {
					add(
						"/etc/crio/retriever-auth.json",
						serde_json::to_string_pretty(&docker)?,
					);
					add(
						"/etc/crio/crio.conf.d/50-retriever.conf",
						"[crio.image]\nglobal_auth_file = \"/etc/crio/retriever-auth.json\"".into(),
					);
				} else if self == Self::Podman {
					add(
						"podman-login.sh",
						format!("podman login --username reader '{host}'"),
					);
				}
			}
			Self::Kubernetes => {
				let mut pod = "".to_string();
				if auth {
					let payload = STANDARD.encode(serde_json::to_vec(&docker)?);
					add(
						"retriever-login.yaml",
						format!(
							"apiVersion: v1\nkind: Secret\nmetadata:\n  name: retriever-login\ntype: kubernetes.io/dockerconfigjson\ndata:\n  .dockerconfigjson: {payload}"
						),
					);
					pod += "imagePullSecrets:\n  - name: retriever-login\n";
				}
				pod += &format!(
					"containers:\n  - name: app\n    image: {host}/docker.io/library/alpine:3.22"
				);
				add("pod-spec.yaml", pod);
			}
			Self::Helm | Self::Argo => {
				ensure!(
					!param.is_empty(),
					t(
						"Укажите ключ из mirror.sources.helm",
						"Specify a key from mirror.sources.helm",
						"请指定 mirror.sources.helm 中的键"
					)
				);
				let repo = format!("{base}/helm/{param}/");
				if self == Self::Helm {
					add(
						"helm-repo.sh",
						format!(
							"helm repo add retriever-{param} '{repo}' --username reader --password-stdin"
						),
					);
				} else {
					let mut text = format!(
						"apiVersion: v1\nkind: Secret\nmetadata:\n  name: retriever-helm\n  namespace: argocd\n  labels:\n    argocd.argoproj.io/secret-type: repository\nstringData:\n  type: helm\n  name: retriever-{param}\n  url: \"{repo}\"\n"
					);
					if auth {
						text += &format!("  username: reader\n  password: {}\n", json!(pass));
					}
					add("argocd-repository.yaml", text);
				}
			}
			Self::Poetry => {
				add(
					"poetry.txt",
					format!(
						"poetry source add --priority=primary retriever '{base}/pypi/simple/'\npoetry config http-basic.retriever reader"
					),
				);
			}
			Self::Debian | Self::Ubuntu => {
				ensure!(
					!param.is_empty(),
					t(
						"Укажите кодовое имя выпуска Debian или Ubuntu",
						"Specify the Debian or Ubuntu release codename",
						"请指定 Debian 或 Ubuntu 发行版代号"
					)
				);
				let distro = if self == Self::Debian {
					"debian"
				} else {
					"ubuntu"
				};
				add(
					&format!("{distro}.list"),
					format!(
						"deb {base}/{distro}/ {param} main\ndeb {base}/{distro}-security/ {param}-security main"
					),
				);
				if auth {
					add(
						"/etc/apt/auth.conf.d/retriever.conf",
						format!("machine https://{host} login reader password {pass}"),
					);
				}
			}
			Self::Apk => {
				ensure!(
					!param.is_empty()
						&& param.split('.').count() == 2
						&& param.split('.').all(|s| s.parse::<u16>().is_ok()),
					t(
						"Укажите версию Alpine в формате 3.24",
						"Specify the Alpine version in the format 3.24",
						"请按 3.24 的格式指定 Alpine 版本"
					)
				);
				add(
					"/etc/apk/repositories",
					format!("{base}/alpine/v{param}/main\n{base}/alpine/v{param}/community"),
				);
			}
			Self::Dnf => {
				let mut text =
					format!("baseurl={base}/rpm/releases/$releasever/Everything/$basearch/os/\n");
				if auth {
					ensure!(
						!pass.contains(['$', '#', ';', '\\']),
						t(
							"Пароль содержит специальные символы DNF",
							"Password contains special DNF characters",
							"密码包含 DNF 特殊字符"
						)
					);
					text += &format!("username=reader\npassword={pass}\n");
				}
				add("fedora.repo.fragment", text);
			}
			Self::Engine | Self::Environment => unreachable!(),
		}
		Ok(out)
	}
}
