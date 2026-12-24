import Foundation

struct Settings: Codable {
	var link: String
	var hub = ""
	var token = ""
}

struct Connection: Decodable, Identifiable {
	let id = UUID()
	let label: String
	let link: String
	private enum CodingKeys: String, CodingKey { case label, link }
}

struct Traffic: Decodable {
	let rx, tx, active, errors: UInt64
}

struct TunnelPlan: Decodable {
	let remote, ipv4, ipv6: String
	let dns: [String]
	let mtu: Int
}

struct VPNProfile: Codable {
	let id: UUID
	let settings: Settings
}

enum ClientError: Error {
	case request, keychain, configuration, busy, meetingLink
}

enum Core {
	static let limit = 4 * 1024 * 1024

	@discardableResult
	static func call(_ action: String, _ input: Data = Data(), flow: UnsafeMutableRawPointer? = nil) throws -> Data {
		guard input.count <= limit else { throw ClientError.request }
		let response = action.withCString { name in
			input.withUnsafeBytes { bytes in
				retriever_ios_call(name, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, flow)
			}
		}
		guard let response else { throw ClientError.request }
		defer { retriever_ios_free(response) }
		return Data(bytes: response, count: strlen(response))
	}

	static func connections(_ data: Data) throws -> [Connection] {
		try JSONDecoder().decode([Connection].self, from: call("import", data))
	}

	static func connectionAvailable(_ link: String) -> Bool? {
		guard let data = try? call("connectionAvailable", Data(link.utf8)) else { return nil }
		return try? JSONDecoder().decode(Bool.self, from: data)
	}

	static func meetingLink(_ link: String) -> String? {
		guard let data = try? call("meetingLink", Data(link.utf8)) else { return nil }
		return String(decoding: data, as: UTF8.self)
	}

	static func withMeetingLink(_ link: String, _ replacement: String) throws -> Connection {
		let data = try JSONEncoder().encode([link, replacement])
		return try JSONDecoder().decode(Connection.self, from: call("withMeetingLink", data))
	}

	static func prepare(_ settings: Settings) throws -> TunnelPlan {
		try JSONDecoder().decode(TunnelPlan.self, from: call("prepare", JSONEncoder().encode(settings)))
	}

	static func traffic(_ data: Data) throws -> Traffic {
		try JSONDecoder().decode(Traffic.self, from: data)
	}

	static func stop() {
		_ = try? call("stop")
	}
}
