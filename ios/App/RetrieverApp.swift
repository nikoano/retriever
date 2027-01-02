import NetworkExtension
import SwiftUI

@main
struct RetrieverApp: App {
	@StateObject private var model = Model()
	@Environment(\.scenePhase) private var phase

	var body: some Scene {
		WindowGroup {
			Home(model: model)
				.opacity(phase == .active ? 1 : 0)
				.onChange(of: phase) { if $0 == .background { model.background() } }
				.task(id: phase) {
					guard phase == .active else { return }
					await model.activate()
					while !Task.isCancelled {
						model.tick()
						try? await Task.sleep(nanoseconds: 2_000_000_000)
					}
				}
		}
	}
}

private extension View {
	func message(_ notice: Binding<String?>) -> some View {
		alert("Retriever", isPresented: Binding(
			get: { notice.wrappedValue != nil },
			set: { if !$0 { notice.wrappedValue = nil } }
		)) {
			Button("OK") {}
		} message: { Text(notice.wrappedValue ?? "") }
	}
}

private struct Home: View {
	@Environment(\.horizontalSizeClass) private var width
	@ObservedObject var model: Model
	@State private var importing = false
	@State private var editing: Profile?
	@State private var removing: Profile?
	@AppStorage("checkUpdates") private var checkUpdates = true
	@AppStorage("lastUpdateCheck") private var lastUpdateCheck = 0.0
	@AppStorage("availableUpdate") private var availableUpdate = ""
	@State private var checking = false

	private func checkRelease(manual: Bool) async {
		guard model.loaded, !checking, !model.running else { return }
		let now = Date().timeIntervalSince1970
		guard manual || (checkUpdates && now - lastUpdateCheck >= 86400) else { return }
		checking = true
		defer { checking = false }
		lastUpdateCheck = now
		let link = model.library.current?.settings.link ?? ""
		guard let data = await Task.detached(operation: {
			try? Core.call("updates", Data(link.utf8))
		}).value, let version = String(data: data, encoding: .utf8) else {
			if manual { model.notice = text("Ошибка проверки обновлений", "Update check failed", "检查更新失败") }
			return
		}
		availableUpdate = version
		if manual && version.isEmpty {
			model.notice = text("Новых версий нет", "Up to date", "已是最新版本")
		}
	}

	var body: some View {
		NavigationStack {
			Group {
				if width == .regular {
					HStack(spacing: 0) {
						List { profiles }.frame(minWidth: 280, idealWidth: 320, maxWidth: 360)
						Divider()
						Form { details }
					}
				} else {
					Form {
						details
						profiles
					}
				}
			}
			.navigationTitle("Retriever")
			.task(id: model.loaded && !model.running && checkUpdates) {
				while !Task.isCancelled {
					await checkRelease(manual: false)
					try? await Task.sleep(nanoseconds: 3600_000_000_000)
				}
			}
			.toolbar {
				ToolbarItem(placement: .primaryAction) {
					if model.busy { ProgressView() }
					else {
						Button { importing = true } label: {
							Label(text("Добавить", "Add", "添加"), systemImage: "plus")
						}
						.disabled(!model.editable || model.library.profiles.count >= 128)
					}
				}
			}
			.message($model.notice)
			.sheet(isPresented: $importing) { ImportView(model: model) }
			.sheet(item: $editing) { profile in Editor(model: model, draft: profile) {} }
			.confirmationDialog(text("Удалить профиль?", "Delete profile?", "删除配置？"),
				isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
				titleVisibility: .visible, presenting: removing) { profile in
				Button(text("Удалить", "Delete", "删除"), role: .destructive) {
					Task { await model.remove(profile.id) }
				}
			} message: { profile in Text(profile.label) }
		}
	}

	@ViewBuilder private var profiles: some View {
		Section(text("Обновления", "Updates", "更新")) {
			Toggle(text("Проверять ежедневно", "Check daily", "每天检查"), isOn: $checkUpdates)
			if let installed = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String,
				availableUpdate.compare(installed, options: .numeric) == .orderedDescending {
				Text(text("Доступна версия ", "Version available ", "新版本 ") + availableUpdate)
			}
			Button(text("Проверить обновления", "Check for updates", "检查更新")) {
				Task { await checkRelease(manual: true) }
			}.disabled(!model.loaded || model.running || checking)
		}
		Section(text("Профили", "Profiles", "配置")) {
			ForEach(model.library.profiles) { profile in
				Button {
					Task { await model.select(profile.id) }
				} label: {
					HStack {
						VStack(alignment: .leading, spacing: 4) {
							Text(profile.name).foregroundStyle(.primary)
							if profile.name != profile.label {
								Text(profile.label).font(.caption).foregroundStyle(.secondary)
							}
						}
						Spacer()
						if model.library.selected == profile.id {
							Image(systemName: "checkmark.circle.fill").foregroundColor(.accentColor)
						}
					}
				}
			}
			Button { importing = true } label: {
				Label(text("Добавить подключение", "Add connection", "添加连接"), systemImage: "qrcode")
			}
			.disabled(model.library.profiles.count >= 128)
		}
		.disabled(!model.editable)
	}

	@ViewBuilder private var details: some View {
		let warning = model.connectionWarning
		Section {
			VStack(alignment: .leading, spacing: 12) {
				HStack {
					Image(systemName: model.connected ? "checkmark.shield.fill" : "shield")
						.font(.title).foregroundColor(model.connected ? .green : .secondary)
					Text(model.title).font(.title2.bold())
				}
				if let profile = model.library.current {
					Text(profile.label).font(.body.monospaced()).textSelection(.enabled)
					if let warning {
						Label(warning, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
					} else {
						Text(profile.proxy ? text("Прокси на устройстве", "Local proxy", "本地代理") :
							(profile.automatic ? text("VPN по запросу", "VPN on demand", "按需连接 VPN") : "VPN"))
							.font(.subheadline).foregroundStyle(.secondary)
					}
				}
				if model.running || model.library.current != nil {
					Button {
						Task {
							if model.running { await model.disconnect() }
							else { await model.connect() }
						}
					} label: {
						Text(model.running ? text("Отключить", "Disconnect", "断开") : text("Подключить", "Connect", "连接"))
							.frame(maxWidth: .infinity).padding(.vertical, 5)
					}
					.buttonStyle(.borderedProminent)
					.disabled(model.busy || ((!model.loaded || warning != nil) && !model.running) || model.status == .disconnecting)
				} else if !model.loaded && !model.busy {
					Button(text("Повторить", "Retry", "重试")) { Task { await model.activate() } }
				} else if !model.busy {
					Text(text("Перенесите подключение из Desktop по QR-коду, ссылке или файлу YAML.", "Bring a connection from Desktop using a QR code, a link or a YAML file.", "通过二维码、链接或 YAML 文件从桌面端导入连接。"))
				}
			}
			.padding(.vertical, 8)
		}
		if let traffic = model.traffic {
			Section(text("За сеанс", "Session", "本次连接")) {
				LabeledContent(text("Получено", "Received", "已接收"), value: bytes(traffic.rx))
				LabeledContent(text("Передано", "Sent", "已发送"), value: bytes(traffic.tx))
				LabeledContent(text("Открытые соединения", "Open connections", "活动连接"), value: String(traffic.active))
				LabeledContent(text("Ошибки", "Errors", "错误"), value: String(traffic.errors))
			}
		}
		if let profile = model.library.current {
			Section {
				if model.connected {
					Button(text("Восстановить связь", "Reconnect", "重新连接")) { model.recover() }
				} else {
					Button(text("Проверить выход", "Check upstream", "检查出口")) { Task { await model.check() } }
						.disabled(!model.editable || warning != nil)
				}
				Button(text("Настроить профиль", "Edit profile", "编辑配置")) { editing = profile }
					.disabled(!model.editable)
				Button(text("Удалить профиль", "Delete profile", "删除配置"), role: .destructive) { removing = profile }
					.disabled(!model.editable)
			} footer: {
				if warning == nil && profile.proxy {
					Text(text("SOCKS5 и HTTP CONNECT на 127.0.0.1:7890 доступны приложениям без пароля. При сворачивании прокси останавливается.", "Apps can use SOCKS5 and HTTP CONNECT on 127.0.0.1:7890 without a password. The proxy stops in the background.", "应用可免密使用 127.0.0.1:7890 的 SOCKS5 和 HTTP CONNECT。切换至后台时代理会停止。"))
				} else if warning == nil {
					Text(text("Состояние VPN показывает работу туннеля. Для проверки выхода отключите VPN.", "VPN status shows whether the tunnel is running. Disconnect to test the upstream.", "VPN 状态仅表示隧道是否运行。请断开 VPN 后检查出口。"))
				}
			}
		}
	}

	private func bytes(_ value: UInt64) -> String {
		ByteCountFormatter.string(fromByteCount: Int64(clamping: value), countStyle: .binary)
	}
}

struct Editor: View {
	@Environment(\.dismiss) private var dismiss
	@Environment(\.scenePhase) private var phase
	@ObservedObject var model: Model
	@State var draft: Profile
	@State private var originalMeeting: String?
	@State private var meeting = ""
	@State private var warning: String?
	let saved: () -> Void

	var body: some View {
		NavigationStack {
			Form {
				Section(text("Выход", "Upstream", "出口")) {
					Text(draft.label).font(.body.monospaced())
					if let warning {
						Label(warning, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
					}
					TextField(text("Название", "Name", "名称"), text: $draft.name)
				}
				if originalMeeting != nil {
					Section {
						SecureField(text("Ссылка на встречу", "Meeting link", "会议链接"), text: $meeting)
							.keyboardType(.URL)
							.textInputAutocapitalization(.never)
							.autocorrectionDisabled()
					} header: { Text("TURN") } footer: {
						Text(text("Ссылка на встречу обязательна. По ней Retriever определит площадку — VK Звонки или Яндекс Телемост.", "A meeting link is required. The link determines whether to use VK Calls or Yandex Telemost.", "必须填写会议链接。系统会根据链接自动选择 VK 通话或 Yandex Telemost。"))
					}
				}
				Section {
					Picker(text("Режим", "Mode", "模式"), selection: $draft.proxy) {
						Text("VPN").tag(false)
						Text(text("Прокси", "Proxy", "代理")).tag(true)
					}
					.pickerStyle(.segmented)
					if !draft.proxy {
						Toggle(text("Подключать по запросу", "Connect on demand", "按需连接"), isOn: $draft.automatic)
							.disabled(warning != nil)
					}
				} footer: {
					Text(draft.proxy
						? text("Только на переднем плане. Адрес 127.0.0.1:7890.", "Foreground only on 127.0.0.1:7890.", "仅限前台运行，地址为 127.0.0.1:7890。")
						: text("Правило автоподключения действует с первого подключения до отключения в Retriever.", "The on-demand rule applies from the first connection until you disconnect in Retriever.", "首次连接后按需规则生效，直到在 Retriever 内断开连接。"))
				}
				Section {
					TextField("https://hub.example.org", text: $draft.settings.hub).keyboardType(.URL)
					SecureField(text("Токен", "Token", "令牌"), text: $draft.settings.token)
				} header: { Text("Hub") } footer: {
					Text(text("Только мониторинг. Оставьте оба поля пустыми для отключения.", "Monitoring only. Leave both fields blank to disable.", "仅用于监控。两项留空即可关闭。"))
				}
				.textInputAutocapitalization(.never)
				.autocorrectionDisabled()
			}
			.disabled(model.busy)
			.onAppear {
				warning = draft.connectionWarning
				if originalMeeting == nil, let link = Core.meetingLink(draft.settings.link) {
					originalMeeting = link
					meeting = link
				}
			}
			.opacity(phase == .active ? 1 : 0)
			.navigationTitle(text("Профиль", "Profile", "配置"))
			.navigationBarTitleDisplayMode(.inline)
			.toolbar {
				ToolbarItem(placement: .cancellationAction) {
					Button(text("Отмена", "Cancel", "取消")) { dismiss() }.disabled(model.busy)
				}
				ToolbarItem(placement: .confirmationAction) {
					Button(text("Сохранить", "Save", "保存")) {
						Task {
							let replacement: String? = originalMeeting.flatMap { $0 == meeting ? nil : meeting }
							if await model.save(draft, meetingLink: replacement) {
								dismiss()
								saved()
							}
						}
					}
					.disabled(!model.editable)
				}
			}
			.interactiveDismissDisabled(model.busy)
			.message($model.notice)
		}
	}
}
