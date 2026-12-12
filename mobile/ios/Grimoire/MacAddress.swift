import Darwin
import Foundation

/// The paired Mac's companion server. Only a literal Tailscale address on Grimoire's port passes:
/// IPv4 in 100.64.0.0/10 or IPv6 in fd7a:115c:a1e0::/48. Debug builds also accept 127.0.0.1 for the
/// simulator mock.
struct MacAddress: Equatable {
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

    /// The URL for an API path like /api/inbox or /api/events?after=3, or nil when the path could
    /// point anywhere else.
    func url(path: String) -> URL? {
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
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return nil }
        var octets: [Int] = []
        for part in parts {
            // Plain decimal only: no leading zeros, signs, or hex that some parsers accept.
            guard (1...3).contains(part.count), part.allSatisfy({ $0.isASCII && $0.isNumber }),
                  part == "0" || !part.hasPrefix("0"), let value = Int(part), value <= 255
            else { return nil }
            octets.append(value)
        }
        guard octets[0] == 100, octets[1] & 0xC0 == 64 else { return nil }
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
