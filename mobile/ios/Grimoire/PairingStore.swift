import Foundation
import Security

enum ConnectionMode: String, Codable, Equatable, Sendable {
    case auto
    case lan
    case tailscale
}

enum ConnectionRoute: String, Codable, Equatable, Sendable {
    case lan
    case tailscale
}

struct LanPairing: Codable, Equatable, Sendable {
    static let maxOrigins = 16
    static let maxRememberedOrigins = 8

    /// Canonical https://<rfc1918>:47621 origins, most recently working first.
    var origins: [String]
    /// Lowercase 64-character hex SHA-256 of the Mac's DER leaf certificate.
    let pin: String

    var certPin: CertPin? {
        CertPin(hex: pin)
    }

    var addresses: [LanAddress] {
        origins.compactMap(LanAddress.init(origin:))
    }

    var isValid: Bool {
        guard certPin != nil, !origins.isEmpty, origins.count <= Self.maxOrigins else { return false }
        return origins.allSatisfy { LanAddress(origin: $0) != nil }
    }

    /// Validates and canonicalizes a raw bridge dictionary `{ origins: string[], pin: string }`.
    static func parse(from dictionary: [String: Any]) throws -> LanPairing {
        guard let rawPin = dictionary["pin"] as? String, let pin = CertPin(hex: rawPin) else {
            throw BridgeError("Invalid local network certificate fingerprint.")
        }
        guard let rawOrigins = dictionary["origins"] as? [Any], !rawOrigins.isEmpty else {
            throw BridgeError("Local network pairing requires at least one private IPv4 origin.")
        }
        guard rawOrigins.count <= Self.maxOrigins else {
            throw BridgeError("Too many local network addresses were provided.")
        }
        var canonical: [String] = []
        var seen: Set<String> = []
        for entry in rawOrigins {
            guard let text = entry as? String, let address = LanAddress(origin: text) else {
                throw BridgeError("Local network addresses must use https://<private-IPv4>:\(LanAddress.port).")
            }
            if seen.insert(address.origin).inserted {
                canonical.append(address.origin)
            }
        }
        guard !canonical.isEmpty else {
            throw BridgeError("Local network pairing requires at least one private IPv4 origin.")
        }
        return LanPairing(origins: canonical, pin: pin.hex)
    }

    /// Returns a copy with `origin` promoted to index 0, deduplicated and bounded.
    func promoting(_ origin: LanAddress) -> LanPairing {
        var next = [origin.origin]
        for existing in origins where existing != origin.origin {
            if next.count >= Self.maxRememberedOrigins { break }
            next.append(existing)
        }
        return LanPairing(origins: next, pin: pin)
    }
}

struct Pairing: Codable, Equatable, Sendable {
    /// Canonical Tailscale origin (`http://...:47621`), or empty string when paired LAN-only.
    let host: String
    let token: String
    let deviceId: String
    let mac: String
    /// Optional local-network endpoint & certificate pin (absent on legacy Tailscale-only stores).
    var lan: LanPairing?
    /// Persisted connection preference (nil on legacy stores, treated as `.auto`).
    var mode: ConnectionMode?

    init(
        host: String,
        token: String,
        deviceId: String,
        mac: String,
        lan: LanPairing? = nil,
        mode: ConnectionMode? = nil
    ) {
        self.host = host
        self.token = token
        self.deviceId = deviceId
        self.mac = mac
        self.lan = lan
        self.mode = mode
    }

    var tailscaleAddress: MacAddress? {
        guard !host.isEmpty else { return nil }
        return MacAddress(origin: host)
    }

    var hasTailscale: Bool {
        tailscaleAddress != nil
    }

    var hasLan: Bool {
        lan?.isValid == true
    }

    var effectiveMode: ConnectionMode {
        mode ?? .auto
    }

    var isValid: Bool {
        if !host.isEmpty, tailscaleAddress == nil { return false }
        if let lan, !lan.isValid { return false }
        guard hasTailscale || hasLan else { return false }
        switch effectiveMode {
        case .auto: return true
        case .lan: return hasLan
        case .tailscale: return hasTailscale
        }
    }
}

protocol PairingStorage {
    func load() -> Data?
    func save(_ data: Data) -> OSStatus
    func update(_ data: Data) -> OSStatus
    func delete()
}

struct KeychainPairingStorage: PairingStorage {
    private static let service = "dev.talix.grimoire.mobile.pairing"
    private static let account = "mac"

    func load() -> Data? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: Self.account,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data else { return nil }
        return data
    }

    func save(_ data: Data) -> OSStatus {
        delete()
        let item: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: Self.account,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            kSecValueData as String: data,
        ]
        return SecItemAdd(item as CFDictionary, nil)
    }

    func update(_ data: Data) -> OSStatus {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: Self.account,
        ]
        let attributes: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let status = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
        if status == errSecItemNotFound {
            return save(data)
        }
        return status
    }

    func delete() {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: Self.account,
        ]
        SecItemDelete(query as CFDictionary)
    }
}

/// The paired Mac and its token, kept in the Keychain on this device only. The token never reaches
/// the web view.
@MainActor
final class PairingStore {
    private static let installedKey = "grimoire.installed"

    private let storage: PairingStorage
    private(set) var current: Pairing?
    /// Changes on every new pairing save or clear, so a reply to an older pairing can be told apart.
    /// Metadata updates (mode or remembered LAN IP) keep the same generation.
    private(set) var generation = 0

    init(storage: PairingStorage = KeychainPairingStorage(), checkFreshInstall: Bool = true) {
        self.storage = storage
        // Keychain items outlive the app. A fresh install starts unpaired.
        if checkFreshInstall, !UserDefaults.standard.bool(forKey: Self.installedKey) {
            storage.delete()
            UserDefaults.standard.set(true, forKey: Self.installedKey)
        }
        if let data = storage.load(),
           let saved = try? JSONDecoder().decode(Pairing.self, from: data),
           saved.isValid {
            current = saved
        } else {
            storage.delete()
        }
    }

    func save(_ pairing: Pairing) throws {
        guard pairing.isValid else {
            throw BridgeError("The pairing details aren't valid.")
        }
        let data = try JSONEncoder().encode(pairing)
        let status = storage.save(data)
        generation += 1
        // The old item is already gone, so a failed save leaves the phone unpaired.
        current = status == errSecSuccess ? pairing : nil
        guard status == errSecSuccess else {
            throw BridgeError("Couldn't save the pairing in the Keychain (\(status)).")
        }
    }

    /// Updates the persisted connection mode for the active pairing without invalidating in-flight requests.
    func updateMode(_ mode: ConnectionMode) throws -> Pairing {
        guard var updated = current else {
            throw BridgeError("This phone isn't paired.")
        }
        switch mode {
        case .auto:
            break
        case .lan:
            guard updated.hasLan else {
                throw BridgeError("This pairing doesn't have a local network address.")
            }
        case .tailscale:
            guard updated.hasTailscale else {
                throw BridgeError("This pairing doesn't have a Tailscale address.")
            }
        }
        if updated.effectiveMode == mode, updated.mode == mode {
            return updated
        }
        updated.mode = mode
        let data = try JSONEncoder().encode(updated)
        let status = storage.update(data)
        guard status == errSecSuccess else {
            throw BridgeError("Couldn't update the connection mode in the Keychain (\(status)).")
        }
        current = updated
        return updated
    }

    /// Promotes a verified LAN origin to the front of the current pairing's LAN list.
    /// Returns the updated pairing if changed. Never bumps `generation`.
    @discardableResult
    func rememberLanOrigin(_ origin: LanAddress, matchingPin pin: String) -> Pairing? {
        guard var updated = current, let lan = updated.lan, lan.pin == pin else { return current }
        if lan.origins.first == origin.origin {
            return updated
        }
        updated.lan = lan.promoting(origin)
        if let data = try? JSONEncoder().encode(updated), storage.update(data) == errSecSuccess {
            current = updated
        } else {
            // Keep the verified IP in memory even if the Keychain is temporarily unavailable.
            current = updated
        }
        return updated
    }

    func clear() {
        storage.delete()
        current = nil
        generation += 1
    }
}
