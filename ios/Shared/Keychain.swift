import Foundation
import Security

enum Keychain: String {
	case library
	case vpn

	private func query() throws -> [String: Any] {
		guard let shared = Bundle.main.object(forInfoDictionaryKey: "RetrieverKeychainGroup") as? String,
			shared.hasSuffix(".vpn"), !shared.contains("$") else { throw ClientError.keychain }
		let group = self == .vpn ? shared : String(shared.dropLast(4))
		return [
			kSecClass as String: kSecClassGenericPassword,
			kSecAttrService as String: "retriever.profiles",
			kSecAttrAccount as String: rawValue,
			kSecAttrAccessGroup as String: group,
			kSecAttrSynchronizable as String: false
		]
	}

	func read<T: Decodable>(_ type: T.Type) throws -> T? {
		var request = try query()
		request[kSecReturnData as String] = true
		request[kSecMatchLimit as String] = kSecMatchLimitOne
		var value: CFTypeRef?
		let status = SecItemCopyMatching(request as CFDictionary, &value)
		if status == errSecItemNotFound { return nil }
		guard status == errSecSuccess, let bytes = value as? Data else { throw ClientError.keychain }
		return try JSONDecoder().decode(type, from: bytes)
	}

	func write<T: Encodable>(_ value: T) throws {
		let request = try query()
		let access = self == .vpn ? kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly : kSecAttrAccessibleWhenUnlockedThisDeviceOnly
		let fields: [String: Any] = [
			kSecValueData as String: try JSONEncoder().encode(value),
			kSecAttrAccessible as String: access
		]
		let status = SecItemUpdate(request as CFDictionary, fields as CFDictionary)
		if status == errSecItemNotFound {
			let item = request.merging(fields) { _, field in field }
			guard SecItemAdd(item as CFDictionary, nil) == errSecSuccess else { throw ClientError.keychain }
		} else if status != errSecSuccess {
			throw ClientError.keychain
		}
	}

	func remove() throws {
		let status = SecItemDelete(try query() as CFDictionary)
		guard status == errSecSuccess || status == errSecItemNotFound else { throw ClientError.keychain }
	}
}
