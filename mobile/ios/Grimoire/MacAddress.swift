import CryptoKit
import Darwin
import Foundation

struct BridgeError: LocalizedError, Equatable, Sendable {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

/// Shared validator for Grimoire companion API paths.
enum APIPath {
    /// Builds a URL for an API path like /api/inbox or /api/events?after=3, or returns nil when
    /// the path could escape /api/ or point to another origin.
    static func url(origin: String, path: String) -> URL? {
        guard path.hasPrefix("/api/"), path.utf8.count <= 2048,
              let parts = URLComponents(string: path),
              parts.scheme == nil, parts.host == nil, parts.fragment == nil,
              // Already percent-encoded as given: Foundation would otherwise quietly encode spaces and the like.
              parts.percentEncodedPath + (parts.percentEncodedQuery.map { "?" + $0 } ?? "") == path,
              !parts.percentEncodedPath.split(separator: "/", omittingEmptySubsequences: false).contains(where: { $0 == "." || $0 == ".." }),
              var full = URLComponents(string: origin)
        else { return nil }
        full.percentEncodedPath = parts.percentEncodedPath
        full.percentEncodedQuery = parts.percentEncodedQuery
        return full.url
    }
}

/// Strict decimal IPv4 parser: four octets, 0-255, no leading zeros, signs, hex, or whitespace.
enum StrictIPv4 {
    static func octets(_ host: String) -> (Int, Int, Int, Int)? {
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return nil }
        var values: [Int] = []
        values.reserveCapacity(4)
        for part in parts {
            guard (1...3).contains(part.count),
                  part.allSatisfy({ $0.isASCII && $0.isNumber }),
                  part == "0" || !part.hasPrefix("0"),
                  let value = Int(part), value <= 255
            else { return nil }
            values.append(value)
        }
        return (values[0], values[1], values[2], values[3])
    }
}

/// The paired Mac's companion server over Tailscale. Only a literal Tailscale address on Grimoire's
/// port passes: IPv4 in 100.64.0.0/10 or IPv6 in fd7a:115c:a1e0::/48. Debug simulator builds also
/// accept 127.0.0.1 for a local mock server.
struct MacAddress: Equatable, Hashable, Sendable {
    static let port = 47621

    /// Canonical origin, like http://100.101.102.103:47621 or http://[fd7a:115c:a1e0::1]:47621.
    let origin: String

    init?(origin raw: String) {
        guard raw.count <= 64, raw.hasPrefix("http://") else { return nil }
        var rest = raw.dropFirst("http://".count)
        if rest.hasSuffix("/") { rest = rest.dropLast() }
        let portSuffix = ":\(Self.port)"
        guard rest.hasSuffix(portSuffix) else { return nil }
        let host = String(rest.dropLast(portSuffix.count))
        if host.hasPrefix("["), host.hasSuffix("]"), let v6 = Self.tailscaleIPv6(String(host.dropFirst().dropLast())) {
            origin = "http://[\(v6)]:\(Self.port)"
        } else if let v4 = Self.tailscaleIPv4(host) {
            origin = "http://\(v4):\(Self.port)"
        } else {
            return nil
        }
    }

    func url(path: String) -> URL? {
        APIPath.url(origin: origin, path: path)
    }

    // A carrier may use the same address range. Check the selected route before sending any credentials.
    static func hasTunnelRoute(to url: URL) -> Bool {
        guard let host = url.host(percentEncoded: false)?.trimmingCharacters(in: CharacterSet(charactersIn: "[]")) else { return false }
        #if DEBUG && targetEnvironment(simulator)
        if host == "127.0.0.1" { return true }
        #endif
        var hints = addrinfo()
        hints.ai_flags = AI_NUMERICHOST | AI_NUMERICSERV
        hints.ai_socktype = SOCK_DGRAM
        var result: UnsafeMutablePointer<addrinfo>?
        guard getaddrinfo(host, String(port), &hints, &result) == 0, let result else { return false }
        defer { freeaddrinfo(result) }
        let target = result.pointee
        let fd = socket(target.ai_family, SOCK_DGRAM, 0)
        guard fd >= 0 else { return false }
        defer { close(fd) }
        // UDP connect selects a source address without sending a packet.
        guard connect(fd, target.ai_addr, target.ai_addrlen) == 0 else { return false }
        var source = sockaddr_storage()
        var length = socklen_t(MemoryLayout.size(ofValue: source))
        return withUnsafeMutablePointer(to: &source) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { local in
                guard getsockname(fd, local, &length) == 0, let selected = numeric(local),
                      tailscaleIPv4(selected) != nil || tailscaleIPv6(selected) != nil else { return false }
                var first: UnsafeMutablePointer<ifaddrs>?
                guard getifaddrs(&first) == 0, let first else { return false }
                defer { freeifaddrs(first) }
                var entry: UnsafeMutablePointer<ifaddrs>? = first
                while let current = entry?.pointee {
                    if String(cString: current.ifa_name).hasPrefix("utun"), let address = current.ifa_addr,
                       numeric(address) == selected { return true }
                    entry = current.ifa_next
                }
                return false
            }
        }
    }

    private static func numeric(_ address: UnsafePointer<sockaddr>) -> String? {
        var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
        guard getnameinfo(address, socklen_t(address.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 else { return nil }
        return String(cString: host)
    }

    private static func tailscaleIPv4(_ host: String) -> String? {
        #if DEBUG && targetEnvironment(simulator)
        if host == "127.0.0.1" { return host }
        #endif
        guard let (a, b, _, _) = StrictIPv4.octets(host) else { return nil }
        guard a == 100, b & 0xC0 == 64 else { return nil }
        return host
    }

    private static func tailscaleIPv6(_ host: String) -> String? {
        guard !host.contains("%"), !host.contains(".") else { return nil }
        var address = in6_addr()
        guard inet_pton(AF_INET6, host, &address) == 1 else { return nil }
        let prefix: [UInt8] = [0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0]
        let bytes = withUnsafeBytes(of: address) { Array($0) }
        guard Array(bytes.prefix(6)) == prefix else { return nil }
        var text = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
        guard inet_ntop(AF_INET6, &address, &text, socklen_t(text.count)) != nil else { return nil }
        return String(cString: text)
    }
}

/// The paired Mac's companion server over encrypted LAN. Strict https://RFC1918_IPv4:47621 only.
struct LanAddress: Equatable, Hashable, Sendable {
    static let port = MacAddress.port

    /// Canonical origin, like https://192.168.1.42:47621.
    let origin: String
    /// Canonical literal RFC 1918 IPv4 address.
    let host: String

    init?(origin raw: String) {
        guard raw.count <= 64, raw.hasPrefix("https://") else { return nil }
        var rest = raw.dropFirst("https://".count)
        if rest.hasSuffix("/") { rest = rest.dropLast() }
        let portSuffix = ":\(Self.port)"
        guard rest.hasSuffix(portSuffix) else { return nil }
        let host = String(rest.dropLast(portSuffix.count))
        guard let canonical = Self.privateIPv4(host) else { return nil }
        self.host = canonical
        self.origin = "https://\(canonical):\(Self.port)"
    }

    init?(privateIPv4 rawHost: String) {
        guard let canonical = Self.privateIPv4(rawHost) else { return nil }
        self.host = canonical
        self.origin = "https://\(canonical):\(Self.port)"
    }

    func url(path: String) -> URL? {
        APIPath.url(origin: origin, path: path)
    }

    /// Returns the host if it is a strict decimal RFC 1918 private IPv4 address:
    /// 10.0.0.0/8, 172.16.0.0/12, or 192.168.0.0/16.
    static func privateIPv4(_ host: String) -> String? {
        guard let (a, b, _, _) = StrictIPv4.octets(host) else { return nil }
        if a == 10 { return host }
        if a == 172, (16...31).contains(b) { return host }
        if a == 192, b == 168 { return host }
        return nil
    }

    static func isPrivateIPv4(_ host: String) -> Bool {
        privateIPv4(host) != nil
    }
}

/// Exact SHA-256 fingerprint of the paired Mac's DER leaf certificate (64 lowercase hex characters).
struct CertPin: Equatable, Hashable, Sendable {
    let hex: String
    let bytes: Data

    init?(hex raw: String) {
        let utf8 = Array(raw.utf8)
        guard utf8.count == 64 else { return nil }
        var decoded = Data(capacity: 32)
        for index in stride(from: 0, to: 64, by: 2) {
            guard let hi = Self.lowercaseHexNibble(utf8[index]),
                  let lo = Self.lowercaseHexNibble(utf8[index + 1])
            else { return nil }
            decoded.append((hi << 4) | lo)
        }
        self.hex = raw
        self.bytes = decoded
    }

    /// Bonjour service instance name advertised by the paired Mac: "Grimoire-" + first 16 lowercase hex chars.
    var bonjourInstanceName: String {
        "Grimoire-\(hex.prefix(16))"
    }

    /// Constant-time comparison against a 32-byte SHA-256 digest.
    func matches(digest: Data) -> Bool {
        guard digest.count == bytes.count else { return false }
        var diff: UInt8 = 0
        for (a, b) in zip(digest, bytes) {
            diff |= a ^ b
        }
        return diff == 0
    }

    func matches(derCertificate: Data) -> Bool {
        matches(digest: Self.sha256(der: derCertificate))
    }

    static func sha256(der: Data) -> Data {
        Data(SHA256.hash(data: der))
    }

    static func hexString(for digest: Data) -> String {
        let digits: [UInt8] = Array("0123456789abcdef".utf8)
        var out: [UInt8] = []
        out.reserveCapacity(digest.count * 2)
        for byte in digest {
            out.append(digits[Int(byte >> 4)])
            out.append(digits[Int(byte & 0x0f)])
        }
        return String(decoding: out, as: UTF8.self)
    }

    private static func lowercaseHexNibble(_ byte: UInt8) -> UInt8? {
        switch byte {
        case UInt8(ascii: "0")...UInt8(ascii: "9"):
            return byte - UInt8(ascii: "0")
        case UInt8(ascii: "a")...UInt8(ascii: "f"):
            return byte - UInt8(ascii: "a") + 10
        default:
            return nil
        }
    }
}
