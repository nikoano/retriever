use super::*;
use crate::language::t;
use anyhow::Context;

const QUEUE_LIMIT: Duration = Duration::from_secs(120);
const RESULT_LIMIT: Duration = Duration::from_secs(180);

struct Permissions {
	boot_id: String,
	seen: Instant,
	caps: Capabilities,
}

enum Message {
	Agent(String),
	Expired([&'static str; 3]),
}

struct Pending {
	job: Job,
	since: Instant,
	phase: Phase,
	message: Option<Message>,
}

impl Pending {
	fn status(&self) -> JobStatus {
		JobStatus {
			id: self.job.id.clone(),
			operation: self.job.operation.clone(),
			phase: self.phase,
			message: self.message.as_ref().map(|message| match message {
				Message::Agent(text) => text.clone(),
				Message::Expired([ru, en, zh]) => t(*ru, *en, *zh).to_owned(),
			}),
		}
	}

	fn expire(&mut self, reason: [&'static str; 3]) {
		self.phase = Phase::Expired;
		self.message = Some(Message::Expired(reason));
	}
}

#[derive(Default)]
pub(super) struct Queue {
	permissions: Option<Permissions>,
	latest: Option<Pending>,
}

impl Queue {
	fn refresh(&mut self, boot: Option<&str>, now: Instant) {
		if let Some(p) = &self.permissions
			&& (boot != Some(&p.boot_id) || now.duration_since(p.seen) >= QUEUE_LIMIT)
		{
			self.permissions = None;
		}
		let Some(item) = &mut self.latest else { return };
		let age = now.duration_since(item.since);
		match item.phase {
			Phase::Queued if age >= QUEUE_LIMIT => item.expire([
				"Клиент не забрал команду вовремя.",
				"Client did not collect the command in time.",
				"客户端未及时领取命令。",
			]),
			Phase::Queued if self.permissions.is_none() => item.expire([
				"Параметры клиента изменились.",
				"Client settings changed.",
				"客户端设置已更改。",
			]),
			Phase::Sent if age >= RESULT_LIMIT => item.expire([
				"Нет подтверждения от клиента. Проверьте состояние.",
				"No confirmation from the client. Check its status.",
				"客户端未确认，请检查状态。",
			]),
			_ => (),
		}
	}

	fn complete(&mut self, receipt: Receipt) {
		let Some(item) = &mut self.latest else { return };
		// Применение профиля может сменить bootId до следующего опроса.
		// Ответ сверяется с тем запуском, которому выдано конкретное задание.
		if item.phase == Phase::Sent
			&& item.job.id == receipt.id
			&& item.job.boot_id == receipt.boot_id
		{
			item.phase = if receipt.ok {
				Phase::Succeeded
			} else {
				Phase::Failed
			};
			item.message = Some(Message::Agent(receipt.message));
		}
	}

	fn poll(
		&mut self,
		boot: Option<&str>,
		poll: ControlPoll,
		now: Instant,
	) -> Result<Option<Job>, StatusCode> {
		self.refresh(boot, now);
		let acknowledged = poll.receipt.is_some();
		if let Some(receipt) = poll.receipt {
			self.complete(receipt);
		}
		if boot != Some(poll.boot_id.as_str())
			|| self
				.permissions
				.as_ref()
				.is_some_and(|p| poll.capabilities.revision < p.caps.revision)
		{
			return if acknowledged {
				Ok(None)
			} else {
				Err(StatusCode::CONFLICT)
			};
		}
		if let Some(item) = &mut self.latest
			&& item.phase == Phase::Queued
			&& (item.job.boot_id != poll.boot_id
				|| item.job.revision != poll.capabilities.revision
				|| !poll.capabilities.allows(&item.job.operation))
		{
			item.expire([
				"Изменились права, конфигурация или состояние клиента.",
				"Client permissions, configuration or status changed.",
				"客户端权限、配置或状态已更改。",
			]);
		}
		self.permissions = Some(Permissions {
			boot_id: poll.boot_id,
			caps: poll.capabilities,
			seen: now,
		});
		if !acknowledged
			&& let Some(item) = &mut self.latest
			&& item.phase == Phase::Queued
		{
			// Помечаем до записи в сокет. При обрыве не повторяем действие вслепую.
			item.phase = Phase::Sent;
			item.since = now;
			return Ok(Some(item.job.clone()));
		}
		Ok(None)
	}

	fn remote(&self, now: Instant) -> Option<RemoteState> {
		let p = self.permissions.as_ref()?;
		if p.caps.role == Role::Monitor {
			return None;
		}
		let mut capabilities = p.caps.clone();
		if let Some(trial) = &mut capabilities.trial {
			trial.remaining_secs = trial
				.remaining_secs
				.saturating_sub(now.duration_since(p.seen).as_secs());
		}
		Some(RemoteState {
			boot_id: p.boot_id.clone(),
			capabilities,
			latest: self.latest.as_ref().map(Pending::status),
		})
	}
}

impl Slot {
	// Берём оба состояния в одном порядке. Новый отчёт не может сменить
	// запуск между проверкой полномочий и выдачей команды.
	fn locked<T>(&self, op: impl FnOnce(&mut Queue, Option<&str>, Instant) -> T) -> T {
		let record = self.record.lock().unwrap();
		let mut queue = self.queue.lock().unwrap();
		let now = Instant::now();
		let boot = record.latest.as_ref().and_then(|(seen, report)| {
			(!report.stopped && now.duration_since(*seen).as_secs() < 2 * report.interval_secs)
				.then_some(report.boot_id.as_str())
		});
		op(&mut queue, boot, now)
	}

	pub(super) fn control(&self, data: &[u8]) -> Reply {
		let Ok(poll) = serde_json::from_slice::<ControlPoll>(data) else {
			return error(StatusCode::BAD_REQUEST);
		};
		if !poll.valid() {
			return error(StatusCode::UNPROCESSABLE_ENTITY);
		}
		match self.locked(|queue, boot, now| queue.poll(boot, poll, now)) {
			Err(code) => error(code),
			Ok(None) => accepted(),
			Ok(Some(job)) => match serde_json::to_vec(&job) {
				Ok(bytes) => Response::builder()
					.header(header::CONTENT_TYPE, "application/json")
					.body(Body::from(bytes))
					.unwrap(),
				Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR),
			},
		}
	}
}

impl Hub {
	pub(crate) fn remote(&self, name: &str) -> Option<RemoteState> {
		let slot = self.slots.iter().find(|s| s.name == name)?;
		slot.locked(|queue, boot, now| {
			queue.refresh(boot, now);
			queue.remote(now)
		})
	}
	pub(crate) fn enqueue(
		&self,
		name: &str,
		boot_id: &str,
		revision: u64,
		operation: Operation,
	) -> Result<String> {
		let slot = self.slots.iter().find(|s| s.name == name).context(t(
			"Неизвестный клиент.",
			"Unknown client.",
			"未知客户端。",
		))?;
		slot.locked(|queue, boot, now| {
			queue.refresh(boot, now);
			let remote = queue.remote(now).context(t(
				"Нет актуальных разрешений клиента.",
				"No current client permissions.",
				"无有效的客户端权限。",
			))?;
			ensure!(
				remote.boot_id == boot_id && remote.capabilities.revision == revision,
				t(
					"Конфигурация клиента изменилась.",
					"Client configuration changed.",
					"客户端配置已更改。"
				)
			);
			ensure!(
				remote.capabilities.allows(&operation),
				t(
					"Операция недоступна на клиенте.",
					"Operation unavailable on this client.",
					"此客户端不支持该操作。"
				)
			);
			ensure!(
				!remote
					.latest
					.is_some_and(|s| matches!(s.phase, Phase::Queued | Phase::Sent)),
				t(
					"Предыдущая команда ещё не завершена.",
					"The previous command has not finished.",
					"上一个命令尚未完成。"
				)
			);
			let job = Job {
				id: uuid::Uuid::new_v4().to_string(),
				boot_id: boot_id.into(),
				revision,
				operation,
			};
			ensure!(
				job.valid(),
				t("Недопустимая команда.", "Invalid command.", "无效命令。")
			);
			let id = job.id.clone();
			queue.latest = Some(Pending {
				job,
				since: now,
				phase: Phase::Queued,
				message: None,
			});
			Ok(id)
		})
	}

	#[cfg(test)]
	pub(crate) fn set_remote(&self, name: &str, caps: Capabilities) {
		let slot = self.slots.iter().find(|s| s.name == name).unwrap();
		slot.locked(|queue, boot, now| {
			queue.permissions = Some(Permissions {
				boot_id: boot.unwrap().into(),
				caps,
				seen: now,
			});
		});
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use hyper_util::rt::TokioIo;

	fn start(hub: &Hub, name: &str) -> ControlPoll {
		let report = Report {
			interval_secs: 600,
			..Report::default()
		};
		let boot_id = report.boot_id.clone();
		hub.update(name, report);
		ControlPoll {
			boot_id,
			capabilities: Capabilities {
				revision: 1,
				role: Role::Diagnostics,
				..Default::default()
			},
			receipt: None,
		}
	}

	fn poll(hub: &Hub, request: &ControlPoll) -> Result<Option<Job>> {
		hub.slots[0]
			.locked(|q, id, t| q.poll(id, request.clone(), t))
			.map_err(|status| anyhow::anyhow!("control HTTP {status}"))
	}

	fn last(hub: &Hub) -> JobStatus {
		hub.remote("node").unwrap().latest.unwrap()
	}

	async fn http(hub: &Arc<Hub>, token: &str, data: Vec<u8>) -> Result<(StatusCode, Vec<u8>)> {
		exchange(hub, token, Method::POST, data).await
	}

	async fn exchange(
		hub: &Arc<Hub>,
		token: &str,
		method: Method,
		data: Vec<u8>,
	) -> Result<(StatusCode, Vec<u8>)> {
		let (client, server) = tokio::io::duplex(8192);
		let hub = hub.clone();
		tokio::spawn(async move {
			let service = hyper::service::service_fn(move |req| {
				let hub = hub.clone();
				async move { Ok::<_, std::convert::Infallible>(hub.serve(req).await) }
			});
			let _ = hyper::server::conn::http1::Builder::new()
				.serve_connection(TokioIo::new(server), service)
				.await;
		});
		let mut req = Request::builder()
			.method(method.clone())
			.uri(CONTROL_PATH)
			.header(header::HOST, "local")
			.header(header::AUTHORIZATION, format!("Bearer {token}"));
		if method == Method::POST {
			req = req.header(header::CONTENT_TYPE, "application/json");
		}
		let req = req.body(Body::from(data))?;
		let response = net::exchange(Box::new(client), req).await?;
		assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
		Ok((
			response.status(),
			to_bytes(Body::new(response.into_body()), MAX_BODY)
				.await?
				.to_vec(),
		))
	}

	#[tokio::test]
	async fn authenticated_preflight_does_not_register_an_agent_or_consume_jobs() -> Result<()> {
		let hub = Hub::fixture(&["node"]);
		let token = "test-only-token-node";
		assert_eq!(
			exchange(&hub, "invalid-credential", Method::HEAD, vec![])
				.await?
				.0,
			401
		);
		let (status, body) = exchange(&hub, token, Method::HEAD, vec![]).await?;
		assert_eq!(status, StatusCode::NO_CONTENT);
		assert!(body.is_empty());
		assert_eq!(hub.instances()[0].state, "never");
		assert!(hub.remote("node").is_none());
		let request = start(&hub, "node");
		assert!(poll(&hub, &request)?.is_none());
		let id = hub.enqueue("node", &request.boot_id, 1, Operation::Doctor)?;
		assert_eq!(exchange(&hub, token, Method::HEAD, vec![]).await?.0, 204);
		assert_eq!(last(&hub).phase, Phase::Queued);
		assert_eq!(poll(&hub, &request)?.unwrap().id, id);
		Ok(())
	}

	#[tokio::test]
	async fn poll_is_authenticated_scoped_and_delivers_at_most_once() -> Result<()> {
		let hub = Hub::fixture(&["node", "second"]);
		let mut first = start(&hub, "node");
		let second = start(&hub, "second");
		let token = "test-only-token-node";
		let request = serde_json::to_vec(&first)?;
		assert!(hub.remote("node").is_none());
		assert!(
			hub.enqueue("node", &first.boot_id, 1, Operation::Doctor)
				.is_err()
		);
		assert_eq!(
			http(&hub, "unknown-client-token", request.clone()).await?.0,
			401
		);
		assert_eq!(http(&hub, token, vec![]).await?.0, 400);
		let mut malformed = first.clone();
		malformed.boot_id.clear();
		assert_eq!(
			http(&hub, token, serde_json::to_vec(&malformed)?).await?.0,
			422
		);
		assert_eq!(http(&hub, token, request.clone()).await?.0, 204);
		let id = hub.enqueue("node", &first.boot_id, 1, Operation::Doctor)?;
		assert!(matches!(last(&hub).phase, Phase::Queued));
		assert!(
			hub.enqueue("node", &first.boot_id, 1, Operation::Doctor)
				.is_err()
		);
		assert_eq!(
			http(&hub, "test-only-token-second", request.clone())
				.await?
				.0,
			409
		);
		assert_eq!(
			http(&hub, "test-only-token-second", serde_json::to_vec(&second)?)
				.await?
				.0,
			204
		);
		let (one, two) = tokio::try_join!(
			http(&hub, token, request.clone()),
			http(&hub, token, request.clone())
		)?;
		let mut answers = [one, two];
		answers.sort_by_key(|r| r.0);
		assert_eq!(
			(answers[0].0, answers[1].0),
			(StatusCode::OK, StatusCode::NO_CONTENT)
		);
		let job: Job = serde_json::from_slice(&answers[0].1)?;
		assert!(
			job.operation == Operation::Doctor && job.boot_id == first.boot_id && job.revision == 1
		);
		assert_eq!(job.id, id);
		assert!(matches!(last(&hub).phase, Phase::Sent));
		assert!(
			hub.enqueue("node", &first.boot_id, 1, Operation::Doctor)
				.is_err()
		);
		let receipt = Receipt {
			id,
			boot_id: first.boot_id.clone(),
			ok: true,
			message: "done".into(),
		};
		for wrong in [
			Receipt {
				id: uuid::Uuid::new_v4().to_string(),
				..receipt.clone()
			},
			Receipt {
				boot_id: second.boot_id.clone(),
				..receipt.clone()
			},
		] {
			first.receipt = Some(wrong);
			assert_eq!(http(&hub, token, serde_json::to_vec(&first)?).await?.0, 204);
			assert!(matches!(last(&hub).phase, Phase::Sent));
		}
		first.receipt = Some(receipt.clone());
		assert_eq!(http(&hub, token, serde_json::to_vec(&first)?).await?.0, 204);
		first.receipt = Some(Receipt {
			ok: false,
			message: "late".into(),
			..receipt
		});
		assert_eq!(http(&hub, token, serde_json::to_vec(&first)?).await?.0, 204);
		assert!(matches!(last(&hub).phase, Phase::Succeeded));
		assert_eq!(last(&hub).message.as_deref(), Some("done"));
		assert!(hub.remote("second").unwrap().latest.is_none());
		Ok(())
	}

	#[test]
	fn new_boot_discards_pending_commands_but_can_deliver_a_previous_result() -> Result<()> {
		let hub = Hub::fixture(&["node"]);
		let first = start(&hub, "node");
		assert!(poll(&hub, &first)?.is_none());
		hub.enqueue("node", &first.boot_id, 1, Operation::Doctor)?;
		let second = start(&hub, "node");
		assert!(hub.remote("node").is_none());
		assert!(poll(&hub, &first).is_err());
		assert!(poll(&hub, &second)?.is_none());
		assert!(matches!(last(&hub).phase, Phase::Expired));
		assert!(
			hub.enqueue("node", &first.boot_id, 1, Operation::Doctor)
				.is_err()
		);
		let id = hub.enqueue("node", &second.boot_id, 1, Operation::Doctor)?;
		assert!(poll(&hub, &second)?.is_some());
		let mut third = start(&hub, "node");
		third.receipt = Some(Receipt {
			id,
			boot_id: second.boot_id,
			ok: false,
			message: "failed".into(),
		});
		assert!(poll(&hub, &third)?.is_none());
		assert!(matches!(last(&hub).phase, Phase::Failed));
		assert!(hub.remote("node").unwrap().boot_id == third.boot_id);
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn queue_and_receipts_have_separate_deadlines() -> Result<()> {
		let hub = Hub::fixture(&["node"]);
		let mut request = start(&hub, "node");
		assert!(poll(&hub, &request)?.is_none());
		hub.enqueue("node", &request.boot_id, 1, Operation::Doctor)?;
		tokio::time::advance(QUEUE_LIMIT).await;
		assert!(hub.remote("node").is_none());
		assert!(poll(&hub, &request)?.is_none());
		assert!(matches!(last(&hub).phase, Phase::Expired));
		let id = hub.enqueue("node", &request.boot_id, 1, Operation::Doctor)?;
		assert!(poll(&hub, &request)?.is_some());
		tokio::time::advance(RESULT_LIMIT).await;
		request.receipt = Some(Receipt {
			id,
			boot_id: request.boot_id.clone(),
			ok: true,
			message: "late".into(),
		});
		assert!(poll(&hub, &request)?.is_none());
		assert!(matches!(last(&hub).phase, Phase::Expired));
		hub.enqueue("node", &request.boot_id, 1, Operation::Doctor)?;
		Ok(())
	}

	#[test]
	fn target_role_and_revision_are_rechecked_before_dispatch() -> Result<()> {
		let hub = Hub::fixture(&["node"]);
		let mut request = start(&hub, "node");
		let action = Operation::Reconnect {
			upstream: "ssh".into(),
		};
		assert!(poll(&hub, &request)?.is_none());
		assert!(
			hub.enqueue("node", &request.boot_id, 1, action.clone())
				.is_err()
		);
		request.capabilities.role = Role::Control;
		request.capabilities.ssh.push("ssh".into());
		assert!(poll(&hub, &request)?.is_none());
		assert!(
			hub.enqueue("node", &request.boot_id, 2, action.clone())
				.is_err()
		);
		hub.enqueue("node", &request.boot_id, 1, action.clone())?;
		request.capabilities.ssh.clear();
		assert!(poll(&hub, &request)?.is_none());
		assert!(matches!(last(&hub).phase, Phase::Expired));
		request.capabilities.ssh.push("ssh".into());
		assert!(poll(&hub, &request)?.is_none());
		hub.enqueue("node", &request.boot_id, 1, action)?;
		request.capabilities.role = Role::Diagnostics;
		assert!(poll(&hub, &request)?.is_none());
		assert!(matches!(last(&hub).phase, Phase::Expired));
		hub.enqueue("node", &request.boot_id, 1, Operation::Doctor)?;
		request.capabilities.revision += 1;
		assert!(poll(&hub, &request)?.is_none());
		assert!(matches!(last(&hub).phase, Phase::Expired));
		request.capabilities.revision -= 1;
		assert!(poll(&hub, &request).is_err());
		Ok(())
	}

	#[test]
	fn reloaded_hub_preserves_reports_but_never_carries_over_commands() -> Result<()> {
		let hub = Hub::fixture(&["node"]);
		let request = start(&hub, "node");
		assert!(poll(&hub, &request)?.is_none());
		hub.enqueue("node", &request.boot_id, 1, Operation::Doctor)?;
		let mut config = HubConfig {
			listen: "127.0.0.1:9200".parse()?,
			tls: Tls::Off,
			services: vec![],
			readers: vec![],
			clients: vec![Client {
				name: "node".into(),
				token: "test-only-token-node".into(),
			}],
		};
		let reloaded = Hub::new(&config, Some(&hub));
		assert!(reloaded.remote("node").is_none());
		assert!(poll(&reloaded, &request)?.is_none());
		assert!(reloaded.remote("node").unwrap().latest.is_none());
		config.clients[0].token = "rotated-test-token".into();
		let rotated = Hub::new(&config, Some(&hub));
		assert!(rotated.remote("node").is_none());
		assert!(poll(&rotated, &request).is_err());
		Ok(())
	}

	#[tokio::test(start_paused = true)]
	async fn trial_buttons_expire_without_a_new_poll() -> Result<()> {
		let hub = Hub::fixture(&["node"]);
		let mut request = start(&hub, "node");
		request.capabilities.role = Role::Admin;
		request.capabilities.trial = Some(RemoteTrial {
			id: 4,
			remaining_secs: 9,
		});
		assert!(poll(&hub, &request)?.is_none());
		assert!(
			hub.enqueue("node", &request.boot_id, 1, Operation::Undo { trial: 3 })
				.is_err()
		);
		tokio::time::advance(Duration::from_secs(9)).await;
		assert!(
			hub.enqueue("node", &request.boot_id, 1, Operation::Keep { trial: 4 })
				.is_err()
		);
		Ok(())
	}
}
