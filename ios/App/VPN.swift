import Foundation
import NetworkExtension

@MainActor
final class VPN {
	private var manager: NETunnelProviderManager?
	private var providerID: String { (Bundle.main.bundleIdentifier ?? "") + ".tunnel" }

	var status: NEVPNStatus { manager?.connection.status ?? .disconnected }
	var automatic: Bool { manager?.isOnDemandEnabled == true }
	var idle: Bool { !automatic && (status == .disconnected || status == .invalid) }

	func reload() async throws {
		let all = try await NETunnelProviderManager.loadAllFromPreferences()
		let ours = all.filter {
			($0.protocolConfiguration as? NETunnelProviderProtocol)?.providerBundleIdentifier == providerID
		}
		guard ours.count <= 1 else { throw ClientError.configuration }
		manager = ours.first
	}

	func clear() async throws {
		try await reload()
		guard idle else { throw ClientError.busy }
		try await manager?.removeFromPreferences()
		manager = nil
		try Keychain.vpn.remove()
	}

	func start(_ profile: Profile) async throws {
		try await reload()
		guard idle else { throw ClientError.busy }
		let previous = try Keychain.vpn.read(VPNProfile.self)
		try Keychain.vpn.write(VPNProfile(id: profile.id, settings: profile.settings))
		let vpn = manager ?? NETunnelProviderManager()
		let config = NETunnelProviderProtocol()
		config.providerBundleIdentifier = providerID
		config.serverAddress = "Retriever"
		config.providerConfiguration = ["profile": profile.id.uuidString]
		config.includeAllNetworks = true
		config.excludeLocalNetworks = false
		vpn.localizedDescription = "Retriever"
		vpn.protocolConfiguration = config
		vpn.isEnabled = true
		vpn.onDemandRules = profile.automatic ? [NEOnDemandRuleConnect()] : []
		vpn.isOnDemandEnabled = profile.automatic
		do {
			try await vpn.saveToPreferences()
		} catch {
			manager = nil
			if let previous {
				try Keychain.vpn.write(previous)
			} else {
				try Keychain.vpn.remove()
			}
			try await reload()
			throw error
		}
		manager = vpn
		do {
			try await vpn.loadFromPreferences()
			guard let saved = vpn.protocolConfiguration as? NETunnelProviderProtocol,
				saved.providerBundleIdentifier == providerID,
				saved.providerConfiguration?["profile"] as? String == profile.id.uuidString else {
				throw ClientError.configuration
			}
			switch status {
			case .connected, .connecting, .reasserting: return
			case .disconnected: try vpn.connection.startVPNTunnel()
			default: throw ClientError.configuration
			}
		} catch {
			try await stop()
			throw error
		}
	}

	func stop() async throws {
		try await reload()
		guard let manager else { return }
		if manager.isOnDemandEnabled {
			manager.isOnDemandEnabled = false
			do {
				try await manager.saveToPreferences()
			} catch {
				manager.isOnDemandEnabled = true
				throw error
			}
		}
		manager.connection.stopVPNTunnel()
	}

	func recover() throws {
		guard status == .connected, let session = manager?.connection as? NETunnelProviderSession else {
			throw ClientError.busy
		}
		try session.sendProviderMessage(Data("recover".utf8))
	}

	func traffic(_ receive: @escaping @MainActor (Traffic?) -> Void) {
		guard status == .connected, let session = manager?.connection as? NETunnelProviderSession else {
			return receive(nil)
		}
		do {
			try session.sendProviderMessage(Data("stats".utf8)) { [weak self, weak session] response in
				Task { @MainActor in
					guard let self, let session, self.manager?.connection === session, self.status == .connected else { return }
					receive(response.flatMap { try? Core.traffic($0) })
				}
			}
		} catch {
			receive(nil)
		}
	}
}
