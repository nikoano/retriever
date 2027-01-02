use super::*;
use std::net::{IpAddr, SocketAddr};

// Храним именно применённый документ. Во время пробы он отличается от сохранённого YAML.
#[derive(Clone)]
pub(super) struct Live {
	doc: Arc<Value>,
	temporary: bool,
	pub(super) yaml: Option<String>,
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct Network {
	proxy: Option<SocketAddr>,
	dns: Option<IpAddr>,
	adapter: String,
}

impl Network {
	fn for_profile(doc: Option<&Value>, options: &Options) -> Result<Self> {
		let Some(doc) = doc.filter(|_| options.system_proxy || options.system_dns) else {
			return Ok(Self::default());
		};
		let layout = engine::describe(doc)?;
		let proxy = if options.system_proxy {
			Some(layout.http.context(t(
				"Нужен локальный HTTP-прокси без авторизации",
				"A local HTTP proxy without authentication is required",
				"需要无需身份验证的本地 HTTP 代理",
			))?)
		} else {
			None
		};
		let dns = if options.system_dns {
			Some(layout.dns.context(t(
				"Нужен локальный DNS на 53, DoH и IP-адреса выходов для исключения цикла DNS",
				"Local DNS on port 53, DoH and upstream IP addresses are required to prevent DNS loops",
				"为防止 DNS 循环，需要 53 端口上的本地 DNS、DoH 和出口 IP 地址",
			))?)
		} else {
			None
		};
		Ok(Self {
			proxy,
			dns,
			adapter: options.adapter.clone(),
		})
	}

	fn prepare(&self) -> Result<system::Plan> {
		system::Plan::prepare(self.proxy, self.dns, &self.adapter)
	}
}

impl Worker {
	fn plan(&self, target: &Network) -> Result<Option<system::Plan>> {
		if target == &self.network && !self.state.recovery_pending {
			Ok(None)
		} else {
			Ok(Some(target.prepare()?))
		}
	}

	pub(super) fn restore_network(&mut self) -> Result<()> {
		let result = system::restore(&self.store.dir);
		self.state.recovery_pending = result.is_err();
		result.context(t(
			"Не удалось восстановить параметры сети. Журнал сохранён для повторной попытки",
			"Could not restore network settings. The recovery log was kept for another attempt.",
			"无法恢复网络设置。恢复日志已保留，可再次尝试。",
		))?;
		self.network = Network::default();
		Ok(())
	}

	fn set_network(&mut self, target: Network, plan: Option<system::Plan>) -> Result<()> {
		if let Some(plan) = plan {
			self.restore_network()?;
			if let Err(error) = plan.apply(&self.store.dir) {
				self.state.recovery_pending = system::pending(&self.store.dir);
				return Err(error);
			}
			self.network = target;
		}
		Ok(())
	}

	pub(super) fn change_network(&mut self, options: &Options) -> Result<()> {
		let target = Network::for_profile(self.live.as_ref().map(|l| l.doc.as_ref()), options)?;
		let plan = self.plan(&target)?;
		self.set_network(target, plan)
	}

	fn accepted(&mut self, live: Option<Live>) {
		self.generation = self.engine.as_ref().and_then(Engine::generation);
		self.state.running = self.generation.is_some();
		self.state.temporary = live.as_ref().is_some_and(|l| l.temporary);
		if self.state.temporary
			&& let Some(l) = &live
		{
			self.state.disabled.clear();
			self.state
				.layout(engine::describe(&l.doc).unwrap_or_default());
			self.state.revision += 1;
		} else {
			self.state.profile(&self.settings);
		}
		if !self.state.running {
			self.state.history = Default::default();
		}
		self.live = live;
	}

	async fn stop_engine(&mut self) -> Result<()> {
		if let Some(engine) = self.engine.take() {
			engine.stop().await?;
		}
		Ok(())
	}

	pub(super) async fn stop(&mut self) -> Result<()> {
		if self.vpn_running() {
			self.stop_vpn().await?;
		}
		// Даже при повреждённом журнале или недоступном адаптере нужно закрыть порты.
		let stopped = self.stop_engine().await;
		self.accepted(None);
		self.restore_network()?;
		stopped
	}

	async fn deploy(&mut self, target: Option<&Live>) -> Result<()> {
		let Some(target) = target else {
			return self.stop_engine().await;
		};
		if let Some(engine) = &self.engine
			&& engine.same_management(&target.doc)
		{
			return engine.apply((*target.doc).clone(), target.temporary).await;
		}
		let base = if target.temporary {
			active(self.settings.profile())?
		} else {
			None
		};
		self.stop_engine().await?;
		self.engine =
			Some(Engine::start_with((*target.doc).clone(), target.temporary, base).await?);
		Ok(())
	}

	async fn rollback(&mut self, changed_base: bool) -> Result<()> {
		let previous = self.live.clone();
		let Some(old) = previous.as_ref() else {
			return self.stop().await;
		};
		// При восстановлении самой пробы прежняя база Telegram тоже должна сохраниться.
		if changed_base && old.temporary {
			self.stop_engine().await?;
		}
		let unchanged = self.engine.as_ref().is_some_and(|e| {
			e.temporary() == old.temporary && e.current().as_ref() == Some(&old.doc)
		});
		if !unchanged {
			self.deploy(previous.as_ref()).await?;
		}
		self.accepted(previous);
		self.change_network(&self.settings.options.clone())
	}

	async fn failed_change(&mut self, error: anyhow::Error, changed_base: bool) -> Result<()> {
		if let Err(rollback) = self.rollback(changed_base).await {
			let stopped = self.stop().await;
			if let Err(stop) = stopped {
				bail!(tr!(
					"{error}. Ошибка отката: {rollback}. Ошибка остановки: {stop}",
					"{error}. Rollback failed: {rollback}. Could not stop services: {stop}",
					"{error}。回滚失败：{rollback}。无法停止服务：{stop}"
				));
			}
			bail!(tr!(
				"{error}. Ошибка отката: {rollback}. Службы остановлены",
				"{error}. Rollback failed: {rollback}. Services stopped.",
				"{error}。回滚失败：{rollback}。服务已停止。"
			));
		}
		Err(error)
	}

	async fn transition(&mut self, target: Option<Live>, save: Option<Settings>) -> Result<()> {
		let doc = target.as_ref().map(|t| t.doc.as_ref());
		if let Some(doc) = doc {
			engine::validate(doc)?;
		}
		let network = Network::for_profile(doc, &self.settings.options)?;
		let plan = self.plan(&network)?;
		// Ключ, шифрование, создание и синхронизация файла проверяются до остановки служб.
		let pending = match &save {
			Some(next) => Some(self.store.prepare(next).await?),
			None => None,
		};
		if let Err(error) = self.deploy(target.as_ref()).await {
			return self.failed_change(error, false).await;
		}
		let result = self.set_network(network, plan).and_then(|_| {
			if let Some(file) = pending {
				file.commit()?;
			}
			Ok(())
		});
		if let Err(error) = result {
			return self
				.failed_change(error, target.as_ref().is_some_and(|l| !l.temporary))
				.await;
		}
		if let Some(next) = save {
			self.settings = next;
		}
		self.accepted(target);
		Ok(())
	}

	pub(super) async fn activate(&mut self, doc: Value, yaml: Option<String>) -> Result<()> {
		let live = Live {
			doc: Arc::new(doc),
			temporary: yaml.is_some(),
			yaml,
		};
		self.transition(Some(live), None).await
	}

	pub(super) async fn commit(&mut self, next: Settings, run: bool) -> Result<()> {
		let doc = active(next.profile())?;
		if !run && let Some(v) = &doc {
			engine::validate(v)?;
		}
		let target = doc.filter(|_| run).map(|doc| Live {
			doc: Arc::new(doc),
			temporary: false,
			yaml: None,
		});
		// В отладочной сборке вложенные переходы профиля и контроллера
		// вместе не помещаются в стандартный стек потока при проверке ключей WEB.
		Box::pin(self.transition(target, Some(next))).await
	}

	pub(super) async fn synchronize(&mut self) -> Result<()> {
		let Some(engine) = self.engine.as_ref() else {
			return Ok(());
		};
		if self.generation == engine.generation() {
			return Ok(());
		}
		let Some(doc) = engine.current() else {
			self.accepted(None);
			return self.restore_network();
		};
		let temporary = engine.temporary();
		let result = Network::for_profile(Some(&doc), &self.settings.options)
			.and_then(|target| self.set_network(target.clone(), self.plan(&target)?));
		if let Err(error) = result {
			return self.failed_change(error, !temporary).await;
		}
		self.accepted(Some(Live {
			doc,
			temporary,
			yaml: None,
		}));
		if temporary {
			self.state.log(
				t(
					"Активна временная конфигурация",
					"Temporary configuration active",
					"正在使用临时配置",
				),
				false,
			);
		}
		Ok(())
	}
}
