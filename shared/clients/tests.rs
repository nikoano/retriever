use super::*;

fn form(path: &Path) -> Form {
	Form {
		config: path.display().to_string(),
		proxy: "http://localhost:3128".into(),
		..Default::default()
	}
}

#[test]
fn docker_preserves_json_selected_fields_and_later_edits() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("config.json");
	let auth = r#""auths": { "repo": {"auth":"secret"} }, "number": 123456789012345678901"#;
	let original = format!(
		r#"{{{auth}, "proxies":{{"default":{{"httpProxy":"http://user:password@old","noProxy":"office"}}}}}}"#
	);
	fs::write(&path, &original)?;
	let mut settings = form(dir.path());
	settings.exclude = "*.example.com".into();
	let mut review = settings.preview(Tool::Docker)?;
	assert_eq!(review.count(), 1);
	assert_eq!(fs::read_to_string(&path)?, original);
	let first = &mut review.files[0].changes[0];
	assert!(first.conflict() && first.diff(false).contains("password"));
	first.selected = true;
	let plan = review.approve()?;
	plan.write()?;
	let out = fs::read_to_string(&path)?;
	assert!(out.contains(auth) && out.contains("office"));
	assert_eq!(out.matches("localhost").count(), 2);
	let changed = out
		.replacen("localhost", "manual", 1)
		.replace("secret", "userlogin");
	fs::write(&path, changed)?;
	let undo = Review::undo(Tool::Docker, &plan.backup)?;
	assert_eq!(undo.skipped, 1);
	undo.approve()?.write()?;
	let out = fs::read_to_string(path)?;
	assert!(out.contains("manual") && out.contains("userlogin") && !out.contains("httpsProxy"));
	Ok(())
}

#[test]
fn daemon_uses_explicit_scope_and_rejects_stale_preview() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let file = dir.path().join("config.json");
	let mut settings = form(dir.path());
	settings.daemon = "ssh://user@build".into();
	let approval = settings.preview(Tool::Docker)?.approve()?;
	assert!(!file.exists());
	fs::write(&file, "{}")?;
	assert!(approval.write().is_err());
	assert_eq!(fs::read_to_string(&file)?, "{}");
	let plan = settings.preview(Tool::Docker)?.approve()?;
	plan.write()?;
	let data: serde_json::Value = serde_json::from_slice(&fs::read(&file)?)?;
	assert_eq!(
		data["proxies"][&settings.daemon]["httpProxy"],
		settings.proxy
	);
	assert!(data["proxies"].get("default").is_none());
	assert!(settings.preview(Tool::Docker)?.files.is_empty());
	Review::undo(Tool::Docker, &plan.backup)?
		.approve()?
		.write()?;
	assert_eq!(fs::read_to_string(file)?, "{}");
	Ok(())
}

#[test]
fn ambiguous_files_do_not_get_rewritten() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("config.json");
	for bad in [
		r#"{"proxies":[]}"#,
		r#"{"proxies":{},"proxies":{}}"#,
		"[",
		"invalid",
	] {
		fs::write(&path, bad)?;
		assert!(form(dir.path()).preview(Tool::Docker).is_err());
		assert_eq!(fs::read_to_string(&path)?, bad);
	}
	fs::write(&path, "[http]\nproxy=a\nPROXY=b")?;
	assert!(form(&path).preview(Tool::Git).is_err());
	fs::write(&path, "<project/>")?;
	assert!(form(&path).preview(Tool::Maven).is_err());
	Ok(())
}

#[test]
fn npm_and_git_comments_sections_crlf_and_undo() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("file");
	for (tool, original) in [
		(
			Tool::Git,
			"[http]\r\n\tProxy = http://old # note\r\n[user]\r\nname = Developer\r\n",
		),
		(
			Tool::Npm,
			"@company:registry=https://private/\r\n; note\r\nproxy=http://old\r\n",
		),
		(
			Tool::Pip,
			"[global]\r\nproxy = http://old\r\n[install]\r\nquiet = true\r\n",
		),
	] {
		fs::write(&path, original)?;
		let mut settings = form(&path);
		if tool.mirror() {
			settings.mirror = "https://mirror.example.com".into();
		}
		if tool == Tool::Npm {
			settings.password = "token-123".into();
		}
		if tool == Tool::Git {
			settings.exclude = "git.example.com".into();
		}
		let mut review = settings.preview(tool)?;
		for change in &mut review.files[0].changes {
			assert_eq!(
				change.diff(false).contains("token-123"),
				change.new.as_ref().is_some_and(|s| s.contains("token-123"))
			);
			change.selected = true;
		}
		let plan = review.approve()?;
		plan.write()?;
		let out = fs::read_to_string(&path)?;
		assert!(
			out.contains(&original.replace("http://old", &settings.proxy))
				|| out.contains("quiet = true")
		);
		assert!(!out.replace("\r\n", "").contains('\n'));
		assert!(settings.preview(tool)?.files.is_empty());
		Review::undo(tool, &plan.backup)?.approve()?.write()?;
		assert_eq!(fs::read_to_string(&path)?, original);
	}
	Ok(())
}

#[test]
fn maven_preserves_other_servers_and_escapes_values() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("settings.xml");
	let original = r#"<settings xmlns="http://maven.apache.org/SETTINGS/1.0.0">
<!-- keep -->
<servers><server><id>private</id><password>old</password></server></servers>
<proxies/>
</settings>"#;
	fs::write(&path, original)?;
	let mut settings = form(&path);
	settings.mirror = "https://mirror.example.com".into();
	settings.password = "test&<secret>".into();
	settings.exclude = "foo,bar".into();
	let review = settings.preview(Tool::Maven)?;
	assert!(
		review.files[0]
			.changes
			.iter()
			.any(|c| c.diff(false).contains("secret"))
	);
	let plan = review.approve()?;
	plan.write()?;
	let xml = fs::read_to_string(&path)?;
	assert!(xml.contains("<password>old</password>") && xml.contains("<!-- keep -->"));
	assert!(xml.contains("<proxy>") && xml.contains("<nonProxyHosts>foo|bar</nonProxyHosts>"));
	assert!(xml.contains("test&amp;&lt;secret&gt;"));
	assert!(settings.preview(Tool::Maven)?.files.is_empty());
	fs::write(&path, xml.replace("old", "manual"))?;
	Review::undo(Tool::Maven, &plan.backup)?
		.approve()?
		.write()?;
	let xml = fs::read_to_string(path)?;
	roxmltree::Document::parse(&xml)?;
	assert!(xml.contains("manual") && !xml.contains("retriever-"));
	Ok(())
}

#[test]
fn gradle_without_binary_uses_separate_script_and_rolls_back_both_files() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let mut settings = form(dir.path());
	settings.mirror = "https://packages.example.com".into();
	settings.password = "test-password".into();
	settings.executable = dir.path().join("not-installed").display().to_string();
	let script = dir.path().join("init.d/retriever.init.gradle");
	let props = dir.path().join("gradle.properties");
	let plan = settings.preview(Tool::Gradle)?.approve()?;
	assert!(!script.exists() && !props.exists());
	plan.write()?;
	assert!(!fs::read_to_string(&script)?.contains("test-password"));
	assert!(fs::read_to_string(&props)?.contains("systemProp.https.proxyHost=localhost"));
	assert!(settings.preview(Tool::Gradle)?.files.is_empty());
	Review::undo(Tool::Gradle, &plan.backup)?
		.approve()?
		.write()?;
	assert!(!script.exists() && !props.exists());
	fs::write(&script, "// user")?;
	assert!(settings.preview(Tool::Gradle).is_err());
	Ok(())
}

#[test]
fn rejects_inline_credentials_and_injection() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let mut settings = form(dir.path());
	for address in [
		"http://user:secret@proxy",
		"http://ok\nevil=true",
		"http://host/a",
		"http://host?key=value",
	] {
		settings.proxy = address.into();
		assert!(settings.preview(Tool::Docker).is_err());
	}
	Ok(())
}

#[test]
fn netrc_only_targets_named_machine() -> Result<()> {
	let key = Key::Netrc("mirror".into());
	let base = "machine other login user password pass\n";
	let (old, text) = key.edit(base, Some("machine mirror login reader password x"))?;
	assert!(old.is_none());
	assert_eq!(key.edit(&text, None)?.1, base);
	assert!(
		key.edit("machine other\nlogin reader\npassword x", Some("new"))
			.is_err()
	);
	Ok(())
}

#[tokio::test]
async fn probe_uses_mirror_and_only_runs_on_request() -> Result<()> {
	use tokio::io::{AsyncReadExt, AsyncWriteExt};
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
	let form = Form {
		mirror: format!("http://{}", listener.local_addr()?),
		password: "pass".into(),
		..Default::default()
	};
	let server = tokio::spawn(async move {
		let (mut stream, _) = listener.accept().await.unwrap();
		let mut buf = [0; 2048];
		let n = stream.read(&mut buf).await.unwrap();
		let msg = String::from_utf8_lossy(&buf[..n]);
		assert!(
			msg.starts_with("GET /npm/is-number ")
				&& msg.to_lowercase().contains("authorization: basic ")
		);
		stream
			.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
			.await
			.unwrap();
	});
	form.probe(Tool::Npm).await?;
	server.await?;
	Ok(())
}

#[test]
fn existing_maven_routes_require_explicit_switch() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let path = dir.path().join("settings.xml");
	let initial = "<settings><mirrors><mirror><id>work</id><mirrorOf>central</mirrorOf><url>https://work/</url></mirror></mirrors><proxies><proxy><id>office</id><host>local</host></proxy></proxies></settings>";
	fs::write(&path, initial)?;
	let mut settings = form(&path);
	settings.mirror = "https://mirror.example.com".into();
	let mut review = settings.preview(Tool::Maven)?;
	assert_eq!(review.count(), 0);
	for ch in &mut review.files[0].changes {
		ch.selected = true;
	}
	let plan = review.approve()?;
	plan.write()?;
	let out = fs::read_to_string(&path)?;
	assert!(
		out.contains("<mirrorOf>!central</mirrorOf>")
			&& out.contains("https://work/")
			&& out.contains("<active>false</active>")
	);
	assert!(settings.preview(Tool::Maven)?.files.is_empty());
	Review::undo(Tool::Maven, &plan.backup)?
		.approve()?
		.write()?;
	assert_eq!(fs::read_to_string(path)?, initial);
	Ok(())
}

#[test]
fn proxy_auth_is_visible_in_both_reviews() -> Result<()> {
	let dir = tempfile::tempdir()?;
	for tool in TOOLS.into_iter().filter(|t| t.proxy()) {
		let mut settings = form(&dir.path().join(tool.name()));
		settings.proxy_user = "test".into();
		settings.proxy_password = "supersecret".into();
		let preview = settings.preview(tool)?;
		let shown = |r: &Review| {
			r.files
				.iter()
				.flat_map(|f| &f.changes)
				.any(|c| c.diff(r.form.is_none()).contains("supersecret"))
		};
		assert!(shown(&preview));
		let plan = preview.approve()?;
		plan.write()?;
		assert!(shown(&Review::undo(tool, &plan.backup)?));
	}
	Ok(())
}

#[test]
fn late_failure_restores_earlier_files() -> Result<()> {
	let root = tempfile::tempdir()?;
	let mut settings = form(root.path());
	settings.mirror = "https://mirror.example.com".into();
	let plan = settings.preview(Tool::Gradle)?.approve()?;
	let script = root.path().join("init.d/retriever.init.gradle");
	fs::create_dir(root.path().join("init.d"))?;
	fs::write(&script, "user")?;
	assert!(plan.write().is_err());
	assert_eq!(fs::read_to_string(script)?, "user");
	assert!(!root.path().join("gradle.properties").exists());
	Ok(())
}

#[test]
fn package_settings_preserve_existing_content_and_undo() -> Result<()> {
	let dir = tempfile::tempdir()?;
	for (tool, name, base) in [
		(Tool::Uv, "uv.toml", "# comment\nno-cache = true\n"),
		(
			Tool::Bun,
			".bunfig.toml",
			"[install]\n# comment\nexact = true\n",
		),
		(Tool::Cargo, "config.toml", "[build]\njobs = 2 # comment\n"),
		(Tool::Go, "env", "GOPRIVATE=internal.example\n"),
		(
			Tool::Yarn,
			".yarnrc.yml",
			"# comment\nnpmScopes:\n  company:\n    npmRegistryServer: https://internal.example/\n",
		),
		(
			Tool::Pnpm,
			".npmrc",
			"@office:registry=https://internal.example/\n",
		),
		(
			Tool::Gems,
			".gemrc",
			"---\n:sources:\n- https://rubygems.org/\n- https://internal.example/\n",
		),
		(
			Tool::Bundler,
			"bundle-config",
			"---\nBUNDLE_FROZEN: \"true\"\n",
		),
		(
			Tool::Composer,
			"config.json",
			r#"{"config":{"process-timeout":345},"repositories":{"company":{"type":"composer","url":"https://internal.example/"}}}"#,
		),
		(
			Tool::Nuget,
			"NuGet.Config",
			r#"<configuration><!-- comment --><packageSources><add key="office" value="https://internal.example/" /></packageSources></configuration>"#,
		),
	] {
		let root = dir.path().join(tool.name());
		fs::create_dir(&root)?;
		let path = root.join(name);
		fs::write(&path, base)?;
		let mut f = Form {
			config: if tool.directory() { &root } else { &path }
				.display()
				.to_string(),
			mirror: "https://mirror.example.com".into(),
			..Default::default()
		};
		if !matches!(tool, Tool::Uv | Tool::Go) {
			f.password = "authtest".into();
		}
		let review = f.preview(tool).context(tool.name())?;
		assert!(!review.files.is_empty(), "{}", tool.name());
		let mut review = review;
		for ch in review.files.iter_mut().flat_map(|f| &mut f.changes) {
			assert_eq!(
				ch.diff(false).contains("authtest"),
				ch.new.as_ref().is_some_and(|s| s.contains("authtest")),
				"{}",
				tool.name()
			);
			ch.selected = true;
		}
		let plan = review.approve().context(tool.name())?;
		plan.write()?;
		let out = fs::read_to_string(&path)?;
		assert!(
			out.contains("mirror.example.com"),
			"{}: {}",
			tool.name(),
			out
		);
		for needle in ["comment", "internal.example", "BUNDLE_FROZEN", "GOPRIVATE"] {
			if base.contains(needle) {
				assert!(out.contains(needle), "{}", tool.name());
			}
		}
		assert!(f.preview(tool)?.files.is_empty(), "{}", tool.name());
		Review::undo(tool, &plan.backup)?.approve()?.write()?;
		assert_eq!(fs::read_to_string(&path)?, base);
	}
	Ok(())
}

#[test]
fn cargo_credentials_follow_registry_and_manual_changes() -> Result<()> {
	let d = tempfile::tempdir()?;
	let mut form = Form {
		config: d.path().display().to_string(),
		mirror: "https://first.example.com".into(),
		password: "first".into(),
		..Default::default()
	};
	form.preview(Tool::Cargo)?.approve()?.write()?;
	form.mirror = "https://next.example.com".into();
	form.password.clear();
	assert!(form.preview(Tool::Cargo).is_err());
	form.password = "second".into();
	let mut review = form.preview(Tool::Cargo)?;
	assert_eq!(review.count(), 0);
	review.files[0]
		.changes
		.iter_mut()
		.for_each(|c| c.selected = true);
	assert!(review.approve().is_err());
	review.files[1]
		.changes
		.iter_mut()
		.for_each(|c| c.selected = true);
	let plan = review.approve()?;
	plan.write()?;
	let file = d.path().join("config.toml");
	fs::write(
		&file,
		fs::read_to_string(&file)?.replace("next.example.com", "manual.example.com"),
	)?;
	let undo = Review::undo(Tool::Cargo, &plan.backup)?;
	assert_eq!(undo.count(), 0);
	assert_eq!(undo.skipped, 3);
	Ok(())
}

#[test]
fn all_templates_parse_without_revealing_credentials() -> Result<()> {
	use super::templates::{TARGETS, Target};
	use base64::{Engine as _, engine::general_purpose::STANDARD};
	let form = Form {
		mirror: "https://mirror.example.com:8443".into(),
		password: "secret&test".into(),
		proxy: "http://10.2.3.4:3128".into(),
		proxy_user: "local".into(),
		proxy_password: "proxy-password".into(),
		exclude: "localhost,*.lan".into(),
		..Default::default()
	};
	let encoded = STANDARD.encode("reader:secret&test");
	for (target, name) in TARGETS {
		let arg = match target {
			Target::Apk => "3.24",
			Target::Ubuntu => "noble",
			Target::Debian => "trixie",
			Target::Helm | Target::Argo => "argo",
			_ => "",
		};
		let generated = target.generate(&form, arg).context(name)?;
		assert!(!generated.is_empty());
		assert_eq!(
			generated.iter().any(|f| f.private()),
			target.credentials() || target.proxy(),
			"{name}"
		);
		for item in generated {
			if item.content.contains(&encoded) || item.content.contains("proxy-password") {
				assert!(item.private(), "{name}");
			}
			let file = &item.path;
			let body = &item.content;
			if file.ends_with(".toml")
				|| file.ends_with(".conf") && matches!(target, Target::Crio | Target::Podman)
			{
				body.parse::<toml_edit::DocumentMut>()?;
			}
			if file.ends_with(".json") {
				serde_json::from_str::<serde_json::Value>(body)?;
			}
			if file.ends_with(".yaml") {
				let data: noyalib::Value = noyalib::from_str(body)?;
				if target == Target::K3s {
					assert_eq!(
						data["configs"]["mirror.example.com:8443"]["auth"]["password"].as_str(),
						Some("secret&test")
					);
				}
				if file == "retriever-login.yaml" {
					let json =
						STANDARD.decode(data["data"][".dockerconfigjson"].as_str().unwrap())?;
					let creds: serde_json::Value = serde_json::from_slice(&json)?;
					assert_eq!(creds["auths"]["mirror.example.com:8443"]["auth"], encoded);
				}
			}
			if target == Target::Engine {
				let config: serde_json::Value = serde_json::from_str(body)?;
				assert_eq!(
					config["proxies"]["http-proxy"],
					"http://local:proxy-password@10.2.3.4:3128"
				);
				assert_eq!(config["registry-mirrors"][0], form.mirror);
			}
			if target == Target::Containerd && file.ends_with("hosts.toml") {
				assert!(body.contains("[host.\"https://mirror.example.com:8443\".header]"));
				assert!(body.contains(&encoded));
			}
		}
	}
	Ok(())
}

#[test]
fn templates_are_offline_and_do_not_overwrite_files() -> Result<()> {
	use templates::Target;
	let form = Form {
		mirror: "https://mirror.example.com".into(),
		..Default::default()
	};
	let mut k3s = Target::K3s.generate(&form, "")?;
	let output = k3s.pop().unwrap();
	assert!(!output.private() && !output.content.contains("password"));
	let tmp = tempfile::tempdir()?;
	let path = tmp.path().join("registries.yaml");
	output.save(&path)?;
	assert_eq!(fs::read_to_string(&path)?, output.content);
	fs::write(&path, "manual")?;
	assert!(output.save(&path).is_err());
	assert_eq!(fs::read_to_string(&path)?, "manual");
	assert!(Target::Helm.generate(&form, "../other").is_err());
	assert!(Target::Argo.generate(&form, "name\ninjected").is_err());
	assert!(Target::Apk.generate(&form, "v3.24").is_err());
	Ok(())
}

#[test]
fn undo_leaves_new_settings_without_empty_repository_records() -> Result<()> {
	for tool in [Tool::Cargo, Tool::Composer] {
		let root = tempfile::tempdir()?;
		let form = Form {
			config: root.path().display().to_string(),
			mirror: "https://mirror.example.com".into(),
			..Default::default()
		};
		let plan = form.preview(tool)?.approve()?;
		plan.write()?;
		let path = &plan.backup.0[0].path;
		let text = fs::read_to_string(path)?;
		let edited = if tool == Tool::Cargo {
			format!("{text}\n[build]\njobs=3 # manual\n")
		} else {
			text.replacen('{', r#"{"config":{"process-timeout":789},"#, 1)
		};
		fs::write(path, edited)?;
		Review::undo(tool, &plan.backup)?.approve()?.write()?;
		let result = fs::read_to_string(path)?;
		if tool == Tool::Cargo {
			let doc = result.parse::<toml_edit::DocumentMut>()?;
			assert!(doc.get("source").is_none() && doc.get("registries").is_none());
			assert!(result.contains("jobs=3 # manual"));
		} else {
			let doc: serde_json::Value = serde_json::from_str(&result)?;
			assert!(doc["repositories"].get("packagist.org").is_none());
			assert_eq!(doc["config"]["process-timeout"], 789);
		}
	}
	Ok(())
}

#[test]
fn docker_cidr_mixed_preview_and_undo() -> Result<()> {
	let root = tempfile::tempdir()?;
	let path = root.path().join("config.json");
	let original = r#"{"auths":{"company":{"auth":"hidden"}},"proxies":{"default":{"httpProxy":"http://u:oldpass@old:3128","noProxy":"localhost,192.168.0.0/16"},"tcp://remote:2376":{"allProxy":"socks5h://other:1080"}}}"#;
	fs::write(&path, original)?;
	let mut f = form(root.path());
	f.proxy.clear();
	let before = f.settings(Tool::Docker)?;
	let rows = &before.files[&path];
	assert_eq!(rows.len(), 2);
	let old = rows["proxies.default.httpProxy"]
		.current
		.as_deref()
		.unwrap();
	assert!(old.contains("old:3128") && old.contains("oldpass"));
	assert_eq!(
		rows["proxies.default.noProxy"].current.as_deref(),
		Some("localhost,192.168.0.0/16")
	);
	f.daemon = "tcp://remote:2376".into();
	let remote = f.settings(Tool::Docker)?;
	assert_eq!(remote.files[&path].len(), 1);
	assert!(remote.files[&path].contains_key("proxies.tcp://remote:2376.allProxy"));
	f.daemon.clear();
	f.proxy = "http://[::1]:7890".into();
	f.proxy_user = "reader".into();
	f.proxy_password = "newpass@1".into();
	f.exclude = "localhost,127.0.0.1,192.168.0.0/16,cr.yandex,*.cr.yandex".into();
	f.docker_mixed = true;
	let settings = f.settings(Tool::Docker)?;
	assert!(settings.error.is_none());
	let rows = &settings.files[&path];
	assert_eq!(rows.len(), 4);
	assert!(
		rows["proxies.default.allProxy"]
			.proposed
			.as_deref()
			.unwrap()
			.contains("socks5h://reader:newpass%401@[::1]:7890")
	);
	assert_eq!(
		rows["proxies.default.noProxy"].proposed.as_ref(),
		Some(&f.exclude)
	);
	assert!(
		rows.values()
			.flat_map(|s| s.current.iter().chain(&s.proposed))
			.any(|v| v.contains("newpass%401"))
	);
	assert_eq!(fs::read_to_string(&path)?, original);
	let mut review = f.preview(Tool::Docker)?;
	assert_eq!(review.count(), 2);
	for change in &mut review.files[0].changes {
		if change.secret {
			assert!(change.diff(false).contains("pass"));
		}
		change.selected = true;
	}
	let plan = review.approve()?;
	plan.write()?;
	let data: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
	let scope = &data["proxies"]["default"];
	assert_eq!(scope["httpProxy"], "http://reader:newpass%401@[::1]:7890");
	assert_eq!(scope["httpsProxy"], scope["httpProxy"]);
	assert_eq!(scope["allProxy"], "socks5h://reader:newpass%401@[::1]:7890");
	assert_eq!(scope["noProxy"], f.exclude);
	assert!(f.preview(Tool::Docker)?.files.is_empty());
	let undo = Review::undo(Tool::Docker, &plan.backup)?;
	assert!(
		undo.files[0]
			.changes
			.iter()
			.any(|c| c.diff(true).contains("192.168.0.0/16"))
	);
	undo.approve()?.write()?;
	assert_eq!(fs::read_to_string(path)?, original);
	Ok(())
}

#[test]
fn docker_only_accepts_real_networks_and_mixed_is_opt_in() -> Result<()> {
	let root = tempfile::tempdir()?;
	let mut f = form(root.path());
	f.exclude = "localhost, 2001:db8::/32".into();
	assert_eq!(f.preview(Tool::Docker)?.count(), 3);
	for tool in TOOLS
		.into_iter()
		.filter(|t| t.exceptions() && *t != Tool::Docker)
	{
		assert!(f.proxy_url(tool).is_err());
	}
	for invalid in ["192.168.0.0/33", "::/129", "bad/path", "a b", "a;b", "a\nb"] {
		f.exclude = invalid.into();
		assert!(f.preview(Tool::Docker).is_err(), "{invalid}");
	}
	f.exclude.clear();
	f.proxy = "socks5h://localhost:7890".into();
	assert_eq!(f.preview(Tool::Docker)?.count(), 1);
	f.docker_mixed = true;
	assert_eq!(f.preview(Tool::Docker)?.count(), 3);
	f.proxy = "https://localhost:7890".into();
	assert!(f.preview(Tool::Docker).is_err());
	Ok(())
}

#[test]
fn connection_settings_show_current_and_proposed_for_each_client() -> Result<()> {
	for tool in TOOLS {
		let root = tempfile::tempdir()?;
		let mut f = Form {
			config: root.path().join("client").display().to_string(),
			..Default::default()
		};
		let set = |form: &mut Form, host: &str| {
			if tool.mirror() {
				form.mirror = format!("https://{host}");
			}
			if tool.proxy() {
				form.proxy = format!("http://{host}:3128");
			}
		};
		set(&mut f, "existing.example");
		f.preview(tool)?.approve()?.write()?;
		f.mirror.clear();
		f.proxy.clear();
		let current = f.settings(tool).context(tool.name())?;
		assert!(
			current
				.files
				.values()
				.flat_map(|rows| rows.values())
				.any(|row| row
					.current
					.as_deref()
					.is_some_and(|v| v.contains("existing.example"))
					&& row.proposed.is_none()),
			"{}",
			tool.name()
		);
		set(&mut f, "replacement.example");
		let updated = f.settings(tool).context(tool.name())?;
		assert!(
			updated.error.is_none(),
			"{}: {:?}",
			tool.name(),
			updated.error
		);
		assert!(
			updated
				.files
				.values()
				.flat_map(|rows| rows.values())
				.any(|row| row
					.proposed
					.as_deref()
					.is_some_and(|v| v.contains("replacement.example"))),
			"{}",
			tool.name()
		);
	}
	Ok(())
}
