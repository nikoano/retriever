import Foundation
import NetworkExtension
import SwiftUI

func text(_ ru: String, _ en: String, _ zh: String) -> String {
	switch Bundle.main.preferredLocalizations.first?.prefix(2) {
	case "ru": return ru
	case "zh": return zh
	default: return en
	}
}

struct Profile: Codable, Identifiable {
	let id: UUID
	var label: String
	var name: String
	var settings: Settings
	var proxy = false
	var automatic = false

	var connectionWarning: String? {
		guard let available = Core.connectionAvailable(settings.link) else {
			return text("Этот профиль не поддерживается. Импортируйте новое подключение.", "This profile is not supported. Import a new connection.", "不支持此配置。请导入新连接。")
		}
		return available ? nil : text("В этой сборке подключение через встречу недоступно. Профиль можно сохранить и изменить.", "This build cannot connect through meetings. You can save and edit the profile.", "此版本不支持通过会议连接。可以保存和编辑配置。")
	}

	init(_ connection: Connection) {
		id = UUID()
		label = connection.label
		name = label
		settings = Settings(link: connection.link)
	}
}

struct Library: Codable {
	var profiles: [Profile] = []
	var selected: UUID?
	var current: Profile? { profiles.first { $0.id == selected } }

	mutating func save(_ profile: Profile) throws {
		if let index = profiles.firstIndex(where: { $0.id == profile.id }) {
			profiles[index] = profile
		} else {
			guard profiles.count < 128 else { throw ClientError.request }
			profiles.append(profile)
		}
		selected = profile.id
	}

	mutating func remove(_ id: UUID) {
		profiles.removeAll { $0.id == id }
		if selected == id { selected = profiles.first?.id }
	}
}

@MainActor
final class Model: ObservableObject {
	private let vpn = VPN()
	private var foreground = false
	private var startingProxy = false
	private var stoppingProxy: Task<Void, Never>?
	private var sample = UUID()
	private(set) var connectionWarning: String?
	@Published private(set) var library = Library() {
		didSet { connectionWarning = library.current?.connectionWarning }
	}
	@Published private(set) var loaded = false
	@Published private(set) var busy = false
	@Published private(set) var proxy = false
	@Published private(set) var status = NEVPNStatus.disconnected
	@Published private(set) var automatic = false
	@Published private(set) var traffic: Traffic?
	@Published var notice: String?

	var connected: Bool { proxy || status == .connected }
	var running: Bool { proxy || automatic || (status != .disconnected && status != .invalid) }
	var editable: Bool { loaded && !busy && !running }
	var title: String {
		if proxy { return "127.0.0.1:7890" }
		switch status {
		case .connected: return text("VPN подключён", "VPN connected", "VPN 已连接")
		case .connecting: return text("Подключаем VPN", "Connecting VPN", "正在连接 VPN")
		case .reasserting: return text("Восстановление связи", "Reconnecting", "正在重新连接")
		case .disconnecting: return text("Отключаем VPN", "Disconnecting VPN", "正在断开 VPN")
		default:
			return automatic
				? text("VPN по запросу", "VPN on demand", "按需连接 VPN")
				: text("Отключено", "Disconnected", "已断开")
		}
	}

	private func update() {
		status = vpn.status
		automatic = vpn.automatic
		if !connected { traffic = nil }
	}

	@discardableResult
	private func perform(_ message: String, _ work: () async throws -> Void) async -> Bool {
		guard !busy else { return false }
		busy = true
		sample = UUID()
		defer {
			update()
			busy = false
		}
		do {
			try await work()
			return true
		} catch ClientError.keychain {
			notice = text("Связка ключей недоступна. Разблокируйте устройство и повторите.", "Keychain is unavailable. Unlock the device and retry.", "钥匙串不可用。请解锁设备后重试。")
		} catch ClientError.busy {
			notice = text("Сначала отключите VPN.", "Disconnect VPN first.", "请先断开 VPN。")
		} catch ClientError.meetingLink {
			notice = text("Укажите корректную ссылку на встречу в VK Звонках или Яндекс Телемосте.", "Enter a valid VK Calls or Yandex Telemost meeting link.", "请填写有效的 VK 通话或 Yandex Telemost 会议链接。")
		} catch {
			notice = message
		}
		return false
	}

	func activate() async {
		foreground = true
		guard !proxy else { return }
		await perform(text("Не удалось прочитать профили или настройки VPN.", "Could not read profiles or VPN preferences.", "无法读取配置或 VPN 设置。")) {
			loaded = false
			library = Library()
			try await vpn.reload()
			library = try Keychain.library.read(Library.self) ?? Library()
			loaded = true
		}
	}

	func background() {
		foreground = false
		startingProxy = false
		stopProxy()
	}

	private func stopProxy() {
		guard proxy, stoppingProxy == nil else { return }
		busy = true
		let task = UIApplication.shared.beginBackgroundTask(withName: "Stop proxy")
		stoppingProxy = Task {
			await Task.detached { Core.stop() }.value
			proxy = false
			traffic = nil
			busy = false
			stoppingProxy = nil
			UIApplication.shared.endBackgroundTask(task)
		}
	}

	func tick() {
		guard foreground, !busy else { return }
		update()
		sample = UUID()
		let current = sample
		if proxy {
			do {
				traffic = try Core.traffic(Core.call("stats"))
			} catch {
				notice = text("Локальный прокси остановился.", "The local proxy stopped.", "本地代理已停止。")
				stopProxy()
			}
		} else if connected {
			vpn.traffic { [weak self] stats in
				guard let self, self.sample == current else { return }
				self.traffic = stats
			}
		}
	}

	private func persist(_ next: Library) async throws {
		guard !proxy, loaded else { throw ClientError.busy }
		try await vpn.clear()
		try Keychain.library.write(next)
		library = next
	}

	func save(_ draft: Profile, meetingLink: String?) async -> Bool {
		guard editable else { return false }
		return await perform(text("Проверьте адрес Hub и токен. Можно оставить оба поля пустыми.", "Check the Hub address and token. Both may be left blank.", "请检查 Hub 地址和令牌，也可以将两项都留空。")) {
			var profile = draft
			profile.name = draft.name.trimmingCharacters(in: .whitespacesAndNewlines)
			if let meetingLink {
				do {
					let updated = try await Task.detached { try Core.withMeetingLink(draft.settings.link, meetingLink) }.value
					profile.label = updated.label
					profile.settings.link = updated.link
				} catch { throw ClientError.meetingLink }
			}
			if profile.name.isEmpty || profile.name == draft.label { profile.name = profile.label }
			if profile.proxy || profile.connectionWarning != nil { profile.automatic = false }
			profile.settings.hub = draft.settings.hub.trimmingCharacters(in: .whitespacesAndNewlines)
			let data = try JSONEncoder().encode(profile.settings)
			_ = try await Task.detached { try Core.call("check", data) }.value
			var next = library
			try next.save(profile)
			try await persist(next)
		}
	}

	func select(_ id: UUID) async {
		guard editable, library.selected != id, library.profiles.contains(where: { $0.id == id }) else { return }
		await perform(text("Не удалось выбрать профиль.", "Could not select the profile.", "无法选择配置。")) {
			var next = library
			next.selected = id
			try await persist(next)
		}
	}

	func remove(_ id: UUID) async {
		guard editable else { return }
		await perform(text("Не удалось удалить профиль.", "Could not delete the profile.", "无法删除配置。")) {
			var next = library
			next.remove(id)
			try await persist(next)
		}
	}

	func connect() async {
		guard editable, let profile = library.current else { return }
		if let connectionWarning {
			notice = connectionWarning
			return
		}
		await perform(text("Не удалось подключиться. Проверьте выход и разрешение VPN.", "Connection failed. Check the upstream and VPN permission.", "连接失败。请检查出口和 VPN 权限。")) {
			if profile.proxy {
				guard foreground else { return }
				let task = UIApplication.shared.beginBackgroundTask(withName: "Start proxy")
				startingProxy = true
				defer {
					startingProxy = false
					UIApplication.shared.endBackgroundTask(task)
				}
				try await vpn.clear()
				guard startingProxy else { return }
				let data = try JSONEncoder().encode(profile.settings)
				_ = try await Task.detached { try Core.call("proxy", data) }.value
				if startingProxy {
					proxy = true
				} else {
					await Task.detached { Core.stop() }.value
				}
			} else {
				try await vpn.start(profile)
			}
		}
	}

	func disconnect() async {
		if proxy {
			stopProxy()
			await stoppingProxy?.value
			return
		}
		guard running else { return }
		await perform(text("Не удалось отключить VPN. Проверьте настройки iOS.", "Could not disconnect VPN. Check iOS settings.", "无法断开 VPN。请检查系统设置。")) {
			try await vpn.stop()
		}
	}

	func check() async {
		guard editable, let profile = library.current else { return }
		if let connectionWarning {
			notice = connectionWarning
			return
		}
		await perform(text("Выход не прошёл проверку.", "Upstream check failed.", "出口检查失败。")) {
			try await vpn.reload()
			guard vpn.idle else { throw ClientError.busy }
			_ = try await Task.detached { try Core.call("doctor", Data(profile.settings.link.utf8)) }.value
			notice = text("Проверка через выход прошла.", "Upstream check passed.", "出口检查通过。")
		}
	}

	func recover() {
		guard !busy, connected else { return }
		do {
			if proxy { try Core.call("recover") } else { try vpn.recover() }
		} catch {
			notice = text("Не удалось восстановить связь.", "Could not reconnect.", "无法重新连接。")
		}
	}
}
