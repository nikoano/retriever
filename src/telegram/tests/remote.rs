use super::*;
use crate::{
	management::{Capabilities, Hub, Operation, Phase, RemoteTrial, Report, Role, Switch},
	runtime::Supervisor,
};

struct Chat {
	_service: Supervisor,
	bot: Arc<Bot>,
	hub: Arc<Hub>,
	mock: Mock,
	dialogs: HashMap<i64, Dialog>,
}

fn permissions(role: Role) -> Capabilities {
	Capabilities {
		role,
		revision: 1,
		ssh: vec!["relay".into()],
		listeners: vec![
			Switch {
				name: "proxy".into(),
				enabled: true,
			},
			Switch {
				name: "secondary".into(),
				enabled: false,
			},
		],
		profiles: vec!["home".into()],
		..Default::default()
	}
}

impl Chat {
	async fn start(role: Role) -> Result<Self> {
		let (addr, _reserved) = crate::ssh::tests::reserve_tcp()?;
		let doc = wizard::parse(&format!(
			r#"
telegram: {{token: '123:SECRET', admins: [17, 18], transport: direct}}
management:
  hub:
    listen: '{addr}'
    clients:
      - {{name: phone, token: '0123456789abcdef0123456789abcdef'}}
      - {{name: desktop, token: '0123456789abcdef0123456789abcde0'}}
"#
		))?;
		let (bot, mock) = setup()?;
		let (control, service) = Supervisor::new(doc, None).await?;
		let hub = control.current().unwrap().hub.clone().unwrap();
		hub.update("phone", Report::default());
		hub.update("desktop", Report::default());
		hub.set_remote("desktop", permissions(role));
		Ok(Self {
			_service: service,
			bot: Arc::new(Bot {
				control: Some(control),
				..bot
			}),
			hub,
			mock,
			dialogs: HashMap::new(),
		})
	}

	async fn update(&mut self, data: Value) -> Result<()> {
		self.bot.update(&data, &mut self.dialogs).await
	}

	async fn click(&mut self, label: &str) -> Result<()> {
		self.update(callback(17, &instance_button(&self.mock, label)))
			.await
	}

	async fn open(&mut self) -> Result<()> {
		self.update(press(&self.bot, 17, "menu")).await?;
		self.click("Экземпляры").await?;
		self.click("desktop").await?;
		self.click("Управление клиентом").await?;
		assert!(last_text(&self.mock).contains("Клиент «desktop»"));
		Ok(())
	}

	fn page(&self) -> String {
		self.mock.0.lock().unwrap().last().unwrap().1.to_string()
	}

	fn pending(&self) -> Option<Operation> {
		self.hub.remote("desktop")?.latest.map(|job| {
			assert_eq!(job.phase, Phase::Queued);
			job.operation
		})
	}
}

#[tokio::test]
async fn diagnostics_are_scoped_to_one_prompt_and_one_client() -> Result<()> {
	let _lock = PORT_REBIND.read().await;
	let mut chat = Chat::start(Role::Diagnostics).await?;
	chat.dialogs.entry(17).or_default().importing = true;
	chat.open().await?;
	assert!(!chat.dialogs[&17].importing);
	let page = chat.page();
	assert!(page.contains("Doctor") && page.contains("Проверить маршрут"));
	for denied in [
		"Переподключить",
		"Управление входами",
		"Пробные профили",
		"Экспорт",
	] {
		assert!(!page.contains(denied));
	}
	chat.click("Проверить маршрут").await?;
	chat.update(message(2, 17, "https://alice:SECRET@example.com/private"))
		.await?;
	assert!(chat.pending().is_none());
	assert!(last_text(&chat.mock).contains("Домен не принят"));
	assert!(!chat.page().contains("SECRET"));
	chat.open().await?;
	chat.click("Проверить маршрут").await?;
	chat.update(message(3, 17, "ExAmPle.Org.")).await?;
	assert_eq!(
		chat.pending(),
		Some(Operation::Route {
			domain: "example.org".into()
		})
	);
	assert!(chat.hub.remote("phone").is_none());
	{
		let calls = chat.mock.0.lock().unwrap();
		let (method, data) = calls.last().unwrap();
		assert_eq!(*method, "editMessageText");
		assert_eq!(data["message_id"], MENU_ID);
	}
	chat.click("Обновить").await?;
	assert!(last_text(&chat.mock).contains("в очереди"));
	assert!(!chat.page().contains("Doctor"));
	Ok(())
}

#[tokio::test]
async fn remote_buttons_are_personal_single_use_and_rechecked() -> Result<()> {
	let _lock = PORT_REBIND.read().await;
	let mut chat = Chat::start(Role::Control).await?;
	chat.open().await?;
	assert!(!chat.page().contains("Пробные профили"));
	let inputs = instance_button(&chat.mock, "Управление входами");
	chat.update(callback(18, &inputs)).await?;
	assert!(last_text(&chat.mock).contains("устарел"));
	chat.update(callback(17, &inputs)).await?;
	chat.click("Включить вход «secondary»").await?;
	let confirm = last_button(&chat.mock);
	let question = last_text(&chat.mock);
	assert!(question.contains("desktop") && question.contains("secondary"));
	chat.update(callback(18, &confirm)).await?;
	assert!(chat.pending().is_none());
	let mut new = permissions(Role::Control);
	new.revision += 1;
	chat.hub.set_remote("desktop", new.clone());
	chat.update(callback(17, &confirm)).await?;
	assert!(chat.pending().is_none());
	assert!(last_text(&chat.mock).contains("устарел"));
	chat.open().await?;
	chat.click("Переподключить SSH").await?;
	chat.click("Переподключить SSH-выход «relay»").await?;
	let stale = last_button(&chat.mock);
	chat.hub.update("desktop", Report::default());
	chat.hub.set_remote("desktop", new);
	chat.update(callback(17, &stale)).await?;
	assert!(chat.pending().is_none());
	assert!(last_text(&chat.mock).contains("устарел"));
	chat.open().await?;
	chat.click("Управление входами").await?;
	chat.click("Выключить вход «proxy»").await?;
	let confirm = last_button(&chat.mock);
	assert!(chat.pending().is_none());
	chat.update(callback(17, &confirm)).await?;
	assert_eq!(
		chat.pending(),
		Some(Operation::Listener {
			name: "proxy".into(),
			enabled: false
		})
	);
	chat.update(callback(17, &confirm)).await?;
	assert!(last_text(&chat.mock).contains("истёк"));
	Ok(())
}

#[tokio::test]
async fn remote_profile_and_trial_actions_require_confirmation() -> Result<()> {
	let _lock = PORT_REBIND.read().await;
	let mut chat = Chat::start(Role::Admin).await?;
	let mut caps = permissions(Role::Admin);
	caps.profiles = (0..7).map(|id| format!("profile-{id}")).collect();
	chat.hub.set_remote("desktop", caps.clone());
	chat.open().await?;
	chat.click("Пробные профили").await?;
	chat.click("Далее →").await?;
	chat.click("Запустить пробный профиль «profile-6»").await?;
	assert!(last_text(&chat.mock).contains("profile-6"));
	assert!(chat.pending().is_none());
	let confirm = last_button(&chat.mock);
	chat.hub
		.set_remote("desktop", permissions(Role::Diagnostics));
	chat.update(callback(17, &confirm)).await?;
	assert!(chat.pending().is_none());
	caps.temporary = true;
	caps.revision += 1;
	caps.trial = Some(RemoteTrial {
		id: 4,
		remaining_secs: 90,
	});
	chat.hub.set_remote("desktop", caps);
	chat.open().await?;
	let page = chat.page();
	assert!(page.contains("Оставить пробный профиль") && page.contains("Откатить пробный профиль"));
	assert!(!page.contains("Управление входами") && !page.contains("Пробные профили"));
	chat.click("Откатить пробный профиль").await?;
	assert!(chat.pending().is_none());
	chat.click("Подтвердить").await?;
	assert_eq!(chat.pending(), Some(Operation::Undo { trial: 4 }));
	Ok(())
}

#[tokio::test]
async fn doctor_and_remote_switch_are_not_local_actions() -> Result<()> {
	let _lock = PORT_REBIND.read().await;
	let mut chat = Chat::start(Role::Diagnostics).await?;
	chat.open().await?;
	let doctor = instance_button(&chat.mock, "Doctor");
	chat.update(callback(17, &doctor)).await?;
	assert_eq!(chat.pending(), Some(Operation::Doctor));
	assert!(last_text(&chat.mock).contains("в очереди"));
	chat.update(callback(17, &doctor)).await?;
	assert!(last_text(&chat.mock).contains("устарел"));
	assert!(chat.dialogs[&17].probe.is_none());
	Ok(())
}

#[test]
fn management_summary_shows_granted_role_without_profile_or_credentials() -> Result<()> {
	let mut settings: config::Config = noyalib::from_str(FIXTURE)?;
	settings.management = noyalib::from_str(
		r#"
agent:
  url: https://never-shown.example.com
  token: "secret-never-shown"
  role: admin
  profiles:
    private-profile:
      http:
        listen: 127.0.0.1:8082
        auth:
          username: admin-never-shown
          password: secret-never-shown
      upstreams: [{type: direct}]
"#,
	)?;
	let info = Info::describe(&settings)?;
	assert!(info.notice().contains("удалённые действия с правами admin"));
	assert!(info.summary().contains("Agent · admin"));
	for hidden in ["never-shown", "private-profile", "127.0.0.1:8082"] {
		assert!(!info.summary().contains(hidden) && !info.notice().contains(hidden));
	}
	Ok(())
}

#[tokio::test]
async fn remote_confirmation_names_only_the_client_and_profile() -> Result<()> {
	let _lock = PORT_REBIND.read().await;
	let mut chat = Chat::start(Role::Admin).await?;
	chat.open().await?;
	chat.click("Пробные профили").await?;
	chat.click("Запустить пробный профиль «home»").await?;
	let question = last_text(&chat.mock);
	assert!(question.contains("desktop") && question.contains("home"));
	chat.click("Подтвердить").await?;
	assert_eq!(
		chat.pending(),
		Some(Operation::Apply {
			profile: "home".into()
		})
	);
	chat.click("Обновить").await?;
	let calls = chat.mock.0.lock().unwrap();
	assert!(calls.iter().all(|(method, data)| match *method {
		"answerCallbackQuery" => true,
		"editMessageText" => data["message_id"] == MENU_ID && data["chat_id"] == 17,
		_ => false,
	}));
	let text = format!("{calls:?}");
	for hidden in [
		"SECRET",
		"secretOfMirror",
		"another_secret",
		"0123456789abcdef",
		"authorizedKeys",
		"admins",
		"management.agent",
		"privateKey",
	] {
		assert!(!text.contains(hidden));
	}
	Ok(())
}

#[tokio::test]
async fn localized_client_trial_keeps_the_same_target_and_permissions() -> Result<()> {
	let _lock = PORT_REBIND.read().await;
	for (code, manage, restore, keep, warning, confirm, queued, refresh) in [
		(
			"en",
			"Manage client",
			"Restore startup configuration",
			"Keep trial profile",
			"timer will be canceled",
			"Confirm",
			"queued",
			"Refresh",
		),
		(
			"zh-CN",
			"管理客户端",
			"恢复启动配置",
			"保留试运行配置",
			"回滚计时器将取消",
			"确认",
			"已排队",
			"刷新",
		),
	] {
		let mut chat = Chat::start(Role::Admin).await?;
		chat.hub.update(
			"desktop",
			Report {
				uptime_secs: 75,
				partial: true,
				..Report::default()
			},
		);
		let mut caps = permissions(Role::Admin);
		caps.temporary = true;
		chat.hub.set_remote("desktop", caps.clone());
		let localized = |mut event: Value| {
			event["callback_query"]["from"]["language_code"] = json!(code);
			event
		};
		chat.update(localized(press(&chat.bot, 17, "instances")))
			.await?;
		chat.update(localized(callback(
			17,
			&instance_button(&chat.mock, "desktop"),
		)))
		.await?;
		let open = instance_button(&chat.mock, manage);
		chat.update(localized(callback(17, &open))).await?;
		assert!(chat.page().contains(restore));
		caps.trial = Some(RemoteTrial {
			id: 4,
			remaining_secs: 90,
		});
		chat.hub.set_remote("desktop", caps);
		chat.update(localized(callback(17, &open))).await?;
		assert!(!chat.page().contains(restore));
		chat.update(localized(callback(17, &instance_button(&chat.mock, keep))))
			.await?;
		assert!(last_text(&chat.mock).contains(warning));
		assert!(chat.pending().is_none());
		for label in [confirm, refresh] {
			chat.update(localized(callback(17, &instance_button(&chat.mock, label))))
				.await?;
			assert!(last_text(&chat.mock).contains(queued));
			assert_eq!(chat.pending(), Some(Operation::Keep { trial: 4 }));
		}
	}
	Ok(())
}

#[tokio::test]
async fn contention_returns_localized_errors_without_queuing_a_second_action() -> Result<()> {
	use crate::runtime::Command;
	let _lock = PORT_REBIND.read().await;
	let chat = Chat::start(Role::Admin).await?;
	let control = chat.bot.control.as_ref().unwrap();
	let panel = Panel {
		chat: 17,
		message: Some(MENU_ID),
	};
	let _cache = control.cache_guard()?;
	assert!(
		Language::En
			.sync_scope(|| chat.bot.mirror().text)
			.contains("Cache busy")
	);
	Language::Zh
		.scope(
			chat.bot
				.execute(Action::Purge, &mut Dialog::default(), panel),
		)
		.await?;
	assert!(last_text(&chat.mock).contains("请稍后再清除缓存"));
	// В тестовом Hub обработчик команд ещё не запущен, первая команда остаётся в очереди.
	let revision = control.current().map(|view| view.generation);
	let mut first = control.submit(revision, Command::Restore)?;
	Language::En
		.scope(chat.bot.switch(panel, revision, Command::Restore))
		.await?;
	assert!(last_text(&chat.mock).contains("Services are already switching"));
	assert!(futures_util::poll!(&mut first).is_pending());
	Ok(())
}
