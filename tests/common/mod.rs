use std::{net::SocketAddr, process::Stdio, time::Duration};

use anyhow::{Context, Result, ensure};
use tokio::{
	io::{AsyncBufReadExt, BufReader},
	net::TcpSocket,
	process::{Child, Command},
	time::timeout,
};

pub fn cli(action: &str) -> Command {
	let mut cmd = Command::new(env!("CARGO_BIN_EXE_retriever"));
	cmd.env_clear()
		.env("TOKIO_WORKER_THREADS", "2")
		.arg(action)
		.kill_on_drop(true);
	if let Some(path) = std::env::var_os("LLVM_PROFILE_FILE") {
		cmd.env("LLVM_PROFILE_FILE", path);
	}
	cmd
}

// Bind без listen не принимает пробные подключения даже при наследовании сокета между fork и exec.
// В Linux SO_REUSEADDR позволяет слушателю Tokio занять адрес, пока резерв ещё удерживается тестом.
pub fn reserve<const N: usize>() -> Result<([SocketAddr; N], Vec<TcpSocket>)> {
	let mut ports = [SocketAddr::from(([127, 0, 0, 1], 0)); N];
	let mut held = Vec::with_capacity(N);
	for addr in &mut ports {
		let socket = TcpSocket::new_v4()?;
		socket.set_reuseaddr(true)?;
		socket.bind(*addr)?;
		*addr = socket.local_addr()?;
		held.push(socket);
	}
	Ok((ports, held))
}

pub async fn start(cmd: &mut Command, expected: &[SocketAddr]) -> Result<Child> {
	let mut child = cmd.stderr(Stdio::piped()).kill_on_drop(true).spawn()?;
	let mut lines = BufReader::new(child.stderr.take().context("missing stderr")?).lines();
	let mut pending = expected.to_vec();
	let mut log = String::new();
	// TCP-проба туннеля сама создала бы соединение с целью и изменила статистику.
	timeout(Duration::from_secs(8), async {
		while !pending.is_empty() {
			let line = lines
				.next_line()
				.await?
				.context("retriever closed stderr")?;
			log.push_str(&line);
			log.push('\n');
			if let Some((_, address)) = line.rsplit_once("listening on ")
				&& let Ok(addr) = address.parse::<SocketAddr>()
			{
				pending.retain(|p| *p != addr);
			}
		}
		ensure!(child.try_wait()?.is_none(), "retriever exited");
		Ok::<_, anyhow::Error>(())
	})
	.await
	.context("listener startup timed out")
	.and_then(|r| r)
	.with_context(|| format!("waiting for {pending:?}\n{log}"))?;
	tokio::spawn(async move {
		while let Ok(Some(message)) = lines.next_line().await {
			eprintln!("{message}");
		}
	});
	Ok(child)
}
