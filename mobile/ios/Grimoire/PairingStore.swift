import Foundation
import Security

struct Pairing: Codable {
    let host: String
    let token: String
    let deviceId: String
    let mac: String
}

/// The paired Mac and its token, kept in the Keychain on this device only. The token never reaches
/// the web view.
@MainActor
final class PairingStore {
    private static let service = "dev.talix.grimoire.mobile.pairing"
    private static let account = "mac"
    private static let installedKey = "grimoire.installed"

    private(set) var current: Pairing?
    /// Changes on every save or clear, so a reply to an older pairing can be told apart.
    private(set) var generation = 0

    init() {
        // Keychain items outlive the app. A fresh install starts unpaired.
        if !UserDefaults.standard.bool(forKey: Self.installedKey) {
            Self.delete()
            UserDefaults.standard.set(true, forKey: Self.installedKey)
        }
        if let saved = Self.load(), MacAddress(origin: saved.host) != nil {
            current = saved
        } else {
            Self.delete()
        }
    }

    func save(_ pairing: Pairing) throws {
        let data = try JSONEncoder().encode(pairing)
        Self.delete()
        let item: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: Self.account,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            kSecValueData as String: data,
        ]
        let status = SecItemAdd(item as CFDictionary, nil)
        generation += 1
        // The old item is already gone, so a failed save leaves the phone unpaired.
        current = status == errSecSuccess ? pairing : nil
        guard status == errSecSuccess else { throw BridgeError("Couldn't save the pairing in the Keychain (\(status)).") }
    }

    func clear() {
        Self.delete()
        current = nil
        generation += 1
    }

    private static func load() -> Pairing? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess, let data = result as? Data else { return nil }
        return try? JSONDecoder().decode(Pairing.self, from: data)
    }

    private static func delete() {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        SecItemDelete(query as CFDictionary)
    }
}
