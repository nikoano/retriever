mod themes;

use super::{Reply, error};
#[cfg(unix)]
use crate::config::Prepared;
#[cfg(unix)]
use anyhow::Context;
use anyhow::{Result, ensure};
use axum::body::Body;
use hyper::{Method, Response, StatusCode, header};
#[cfg(unix)]
use nix::{
	fcntl::{OFlag, open, openat},
	sys::stat::Mode,
};
use serde::Deserialize;
use std::path::PathBuf;
#[cfg(unix)]
use std::{fs::File, path::Path, sync::Arc};
#[cfg(unix)]
use tokio::io::AsyncReadExt;
#[cfg(unix)]
use tokio_util::io::ReaderStream;

#[derive(Clone, Deserialize, Hash)]
#[serde(deny_unknown_fields)]
pub struct Site {
	theme: Option<themes::Theme>,
	pub(crate) directory: Option<PathBuf>,
	#[cfg(unix)]
	#[serde(skip)]
	root: Arc<Prepared<File>>,
}

impl Site {
	pub fn validate(&self) -> Result<()> {
		ensure!(
			self.theme.is_some() != self.directory.is_some(),
			"http.site requires exactly one of theme or directory"
		);
		#[cfg(unix)]
		if let Some(directory) = &self.directory {
			self.prepare_directory(directory)?;
		}
		// В Windows обычный File::open может следовать junction и другим reparse points.
		#[cfg(windows)]
		ensure!(
			self.directory.is_none(),
			"http.site.directory requires Unix, select a built-in http.site.theme on Windows"
		);
		Ok(())
	}

	#[cfg(unix)]
	fn prepare_directory(&self, directory: &Path) -> Result<()> {
		let dir = directory.canonicalize().context("http.site.directory")?;
		ensure!(
			!std::env::current_dir()?.starts_with(&dir),
			"http.site.directory must be a dedicated public directory"
		);
		let flags = OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
		let mut root = open(".", flags, Mode::empty())?;
		for part in directory.components() {
			root = openat(&root, part.as_os_str(), flags, Mode::empty())
				.context("opening http.site.directory")?;
		}
		let root = File::from(root);
		asset(&root, "/").context("http.site.directory must contain a readable index.html")?;
		let _ = self.root.set(root);
		Ok(())
	}

	pub async fn serve(&self, method: &Method, path: &str) -> Result<Reply> {
		if !matches!(*method, Method::GET | Method::HEAD) {
			let mut response = error(StatusCode::METHOD_NOT_ALLOWED);
			response
				.headers_mut()
				.insert(header::ALLOW, header::HeaderValue::from_static("GET, HEAD"));
			return Ok(response);
		}
		if let Some(theme) = self.theme {
			let Some((data, mime)) = theme.asset(path) else {
				return Ok(error(StatusCode::NOT_FOUND));
			};
			let body = if *method == Method::HEAD {
				Body::empty()
			} else {
				Body::from(data)
			};
			return reply(body, data.len() as u64, mime);
		}
		#[cfg(unix)]
		return self.serve_directory(method, path).await;
		#[cfg(windows)]
		Ok(error(StatusCode::NOT_FOUND))
	}

	#[cfg(unix)]
	async fn serve_directory(&self, method: &Method, path: &str) -> Result<Reply> {
		let root = self.root.clone();
		let path = path.to_owned();
		let Ok((file, len, mime)) = tokio::task::spawn_blocking(move || {
			asset(root.get().context("missing site directory")?, &path)
		})
		.await?
		else {
			return Ok(error(StatusCode::NOT_FOUND));
		};
		let body = if *method == Method::HEAD {
			Body::empty()
		} else {
			Body::from_stream(ReaderStream::new(tokio::fs::File::from_std(file).take(len)))
		};
		reply(body, len, mime)
	}
}

fn reply(body: Body, len: u64, mime: &'static str) -> Result<Reply> {
	Ok(Response::builder()
		.header(header::CONTENT_TYPE, mime)
		.header(header::CONTENT_LENGTH, len)
		.header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
		.body(body)?)
}

#[cfg(unix)]
fn asset(root: &File, path: &str) -> Result<(File, u64, &'static str)> {
	let path = percent_encoding::percent_decode_str(path).decode_utf8()?;
	let path = path.strip_prefix('/').context("invalid path")?;
	ensure!(
		!path.contains(['\\', '%']) && !path.contains(char::is_control),
		"invalid path"
	);
	let mut parts = path.split('/');
	let name = match parts.next_back() {
		Some("") | None => "index.html",
		Some(name) => name,
	};
	ensure!(!name.starts_with('.'), "hidden file");
	let mime = match Path::new(name)
		.extension()
		.and_then(|v| v.to_str())
		.unwrap_or_default()
		.to_ascii_lowercase()
		.as_str()
	{
		"html" | "htm" => "text/html; charset=utf-8",
		"css" => "text/css; charset=utf-8",
		"js" | "mjs" => "text/javascript; charset=utf-8",
		"txt" => "text/plain; charset=utf-8",
		"json" => "application/json",
		"webmanifest" => "application/manifest+json",
		"svg" => "image/svg+xml",
		"png" => "image/png",
		"ico" => "image/x-icon",
		"jpg" | "jpeg" => "image/jpeg",
		"gif" => "image/gif",
		"webp" => "image/webp",
		"avif" => "image/avif",
		"woff" => "font/woff",
		"woff2" => "font/woff2",
		_ => anyhow::bail!("unsupported site asset"),
	};
	// Открываем каждый компонент относительно уже открытого каталога, без перехода по ссылкам.
	let flags = OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK;
	let mut dir = None;
	for part in parts {
		ensure!(
			!part.is_empty() && !part.starts_with('.'),
			"invalid directory"
		);
		dir = Some(File::from(openat(
			dir.as_ref().unwrap_or(root),
			part,
			flags | OFlag::O_DIRECTORY,
			Mode::empty(),
		)?));
	}
	let file = File::from(openat(
		dir.as_ref().unwrap_or(root),
		name,
		flags,
		Mode::empty(),
	)?);
	let metadata = file.metadata()?;
	ensure!(metadata.is_file(), "not a regular file");
	Ok((file, metadata.len(), mime))
}
