import CryptoKit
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

    /// True when both pairings reach the same Mac: the same certificate pin or Tailscale address.
    func isSameMac(as other: Pairing) -> Bool {
        if let pin = lan?.pin, pin == other.lan?.pin { return true }
        return !host.isEmpty && host == other.host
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
    func update(_ data: Data) -> OSStatus
    @discardableResult func delete() -> OSStatus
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

    private func save(_ data: Data) -> OSStatus {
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

    @discardableResult func delete() -> OSStatus {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: Self.account,
        ]
        return SecItemDelete(query as CFDictionary)
    }
}

/// One paired Mac. `id` is an opaque, non-secret handle the page uses to pick a Mac.
struct SavedMac: Codable, Equatable, Sendable {
    let id: String
    var pairing: Pairing
}

private struct SavedMacs: Codable {
    var macs: [SavedMac]
}

/// The paired Macs and their tokens, kept in one Keychain item on this device only. Tokens never
/// reach the web view.
@MainActor
final class PairingStore {
    private static let installedKey = "grimoire.installed"

    private let storage: PairingStorage
    /// Oldest first. Calls without an id require a single Mac.
    private(set) var macs: [SavedMac] = []
    /// Each Mac's generation changes when it's paired again or removed, so a reply to an older
    /// pairing can be told apart. Metadata updates (mode or remembered LAN IP) keep it.
    private var generations: [String: Int] = [:]
    private var lastGeneration = 0

    init(storage: PairingStorage = KeychainPairingStorage(), checkFreshInstall: Bool = true) {
        self.storage = storage
        // Keychain items outlive the app. A fresh install starts unpaired.
        if checkFreshInstall, !UserDefaults.standard.bool(forKey: Self.installedKey) {
            storage.delete()
            UserDefaults.standard.set(true, forKey: Self.installedKey)
        }
        let loaded = storage.load().map(Self.decode) ?? []
        for mac in loaded {
            macs.append(mac)
            generations[mac.id] = nextGeneration()
        }
    }

    /// Reads the current list, or a single pairing saved before the phone could pair with several Macs.
    private static func decode(_ data: Data) -> [SavedMac] {
        if let saved = try? JSONDecoder().decode(SavedMacs.self, from: data) {
            var seen: Set<String> = []
            return saved.macs.filter { $0.pairing.isValid && !$0.id.isEmpty && seen.insert($0.id).inserted }
        }
        guard let legacy = try? JSONDecoder().decode(Pairing.self, from: data), legacy.isValid else { return [] }
        return [SavedMac(id: legacyId(for: legacy), pairing: legacy)]
    }

    /// Derived, so the upgraded pairing keeps the same id even before the new format is written.
    private static func legacyId(for pairing: Pairing) -> String {
        let digest = SHA256.hash(data: Data("grimoire.mac:\(pairing.deviceId)".utf8))
        return digest.prefix(16).map { String(format: "%02x", $0) }.joined()
    }

    var defaultId: String? {
        macs.count == 1 ? macs.first?.id : nil
    }

    func pairing(_ id: String) -> Pairing? {
        macs.first { $0.id == id }?.pairing
    }

    func generation(of id: String) -> Int? {
        generations[id]
    }

    /// Check again after the network request in case two pairing attempts overlapped.
    @discardableResult
    func save(_ pairing: Pairing) throws -> String {
        guard pairing.isValid else {
            throw BridgeError("The pairing details aren't valid.")
        }
        var next = macs
        guard !next.contains(where: { $0.pairing.isSameMac(as: pairing) }) else {
            throw BridgeError("This Mac is already paired. Forget or unpair it in Settings, then pair again.")
        }
        let id = UUID().uuidString.lowercased()
        next.append(SavedMac(id: id, pairing: pairing))
        // An update leaves the other Macs in the Keychain if it fails.
        let status = storage.update(try JSONEncoder().encode(SavedMacs(macs: next)))
        guard status == errSecSuccess else {
            throw BridgeError("Couldn't save the pairing in the Keychain (\(status)).")
        }
        macs = next
        generations[id] = nextGeneration()
        return id
    }

    /// Updates the persisted connection mode for one Mac without invalidating in-flight requests.
    func updateMode(_ mode: ConnectionMode, for id: String) throws -> Pairing {
        guard var updated = pairing(id) else {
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
        let next = replacing(id, with: updated)
        let status = storage.update(try JSONEncoder().encode(SavedMacs(macs: next)))
        guard status == errSecSuccess else {
            throw BridgeError("Couldn't update the connection mode in the Keychain (\(status)).")
        }
        macs = next
        return updated
    }

    /// Promotes a verified LAN origin to the front of one Mac's LAN list.
    /// Returns the updated pairing if changed. Never changes the generation.
    @discardableResult
    func rememberLanOrigin(_ origin: LanAddress, matchingPin pin: String, for id: String) -> Pairing? {
        guard var updated = pairing(id), let lan = updated.lan, lan.pin == pin else { return pairing(id) }
        if lan.origins.first == origin.origin {
            return updated
        }
        updated.lan = lan.promoting(origin)
        macs = replacing(id, with: updated)
        // Keep the verified IP in memory even if the Keychain is temporarily unavailable.
        if let data = try? JSONEncoder().encode(SavedMacs(macs: macs)) {
            _ = storage.update(data)
        }
        return updated
    }

    /// Forgets one Mac. The others stay paired.
    func remove(_ id: String) throws {
        guard macs.contains(where: { $0.id == id }) else { return }
        let next = macs.filter { $0.id != id }
        if next.isEmpty {
            let status = storage.delete()
            guard status == errSecSuccess || status == errSecItemNotFound else {
                throw BridgeError("Couldn't remove this Mac from the Keychain.")
            }
        } else {
            let status = storage.update(try JSONEncoder().encode(SavedMacs(macs: next)))
            guard status == errSecSuccess else {
                throw BridgeError("Couldn't remove this Mac from the Keychain.")
            }
        }
        macs = next
        generations[id] = nil
    }

    private func replacing(_ id: String, with pairing: Pairing) -> [SavedMac] {
        macs.map { $0.id == id ? SavedMac(id: id, pairing: pairing) : $0 }
    }

    private func nextGeneration() -> Int {
        lastGeneration += 1
        return lastGeneration
    }
}
