import Foundation
import Network
import NetworkExtension

final class PacketTunnelProvider: NEPacketTunnelProvider, @unchecked Sendable {
	private let queue = DispatchQueue(label: "retriever.tunnel")
	private var session: UUID?
	private var pending: (@Sendable (Error?) -> Void)?
	private var monitor: NWPathMonitor?
	private var path: NWPath?
	private var timer: DispatchSourceTimer?

	private func network(_ plan: TunnelPlan) -> NEPacketTunnelNetworkSettings {
		let settings = NEPacketTunnelNetworkSettings(tunnelRemoteAddress: plan.remote)
		let v4 = NEIPv4Settings(addresses: [plan.ipv4], subnetMasks: ["255.255.255.255"])
		v4.includedRoutes = [.default()]
		let v6 = NEIPv6Settings(addresses: [plan.ipv6], networkPrefixLengths: [128])
		v6.includedRoutes = [.default()]
		let dns = NEDNSSettings(servers: plan.dns)
		dns.matchDomains = [""]
		settings.ipv4Settings = v4
		settings.ipv6Settings = v6
		settings.dnsSettings = dns
		settings.mtu = NSNumber(value: plan.mtu)
		return settings
	}

	override func startTunnel(options: [String: NSObject]?, completionHandler: @escaping @Sendable (Error?) -> Void) {
		queue.async { [self] in
			guard session == nil else { return completionHandler(ClientError.busy) }
			do {
				guard let config = protocolConfiguration as? NETunnelProviderProtocol,
					let id = config.providerConfiguration?["profile"] as? String,
					let profile = try Keychain.vpn.read(VPNProfile.self),
					profile.id.uuidString == id else { throw ClientError.configuration }
				let plan = try Core.prepare(profile.settings)
				let current = UUID()
				session = current
				pending = completionHandler
				setTunnelNetworkSettings(network(plan)) { [self] error in
					queue.async { [self] in
						guard current == session, let finish = pending else { return }
						pending = nil
						do {
							if let error { throw error }
							let flow = packetFlow
							_ = try withExtendedLifetime(flow) {
								try Core.call("run", flow: Unmanaged.passUnretained(flow).toOpaque())
							}
							observe(current)
							finish(nil)
						} catch {
							close()
							finish(ClientError.configuration)
						}
					}
				}
			} catch {
				completionHandler(ClientError.configuration)
			}
		}
	}

	private func observe(_ current: UUID) {
		let monitor = NWPathMonitor()
		self.monitor = monitor
		monitor.pathUpdateHandler = { [weak self] next in
			guard let self, self.session == current else { return }
			if let old = self.path, old != next, next.status == .satisfied {
				_ = try? Core.call("recover")
			}
			self.path = next
		}
		monitor.start(queue: queue)

		let timer = DispatchSource.makeTimerSource(queue: queue)
		self.timer = timer
		timer.schedule(deadline: .now() + 3, repeating: 3)
		timer.setEventHandler { [weak self] in
			guard let self, self.session == current else { return }
			if (try? Core.call("stats")) == nil {
				self.close()
				self.cancelTunnelWithError(ClientError.request)
			}
		}
		timer.resume()
	}

	private func close() {
		guard session != nil else { return }
		session = nil
		timer?.cancel()
		timer = nil
		monitor?.cancel()
		monitor = nil
		path = nil
		Core.stop()
		pending?(ClientError.configuration)
		pending = nil
	}

	override func stopTunnel(with reason: NEProviderStopReason, completionHandler: @escaping @Sendable () -> Void) {
		queue.async { [self] in
			close()
			completionHandler()
		}
	}

	override func wake() {
		queue.async { [self] in
			if session != nil && pending == nil { _ = try? Core.call("recover") }
		}
	}

	override func handleAppMessage(_ messageData: Data, completionHandler: (@Sendable (Data?) -> Void)?) {
		queue.async { [self] in
			guard session != nil, pending == nil,
				messageData == Data("stats".utf8) || messageData == Data("recover".utf8),
				let action = String(data: messageData, encoding: .utf8) else {
				completionHandler?(nil)
				return
			}
			let response = try? Core.call(action)
			completionHandler?(response)
		}
	}
}
