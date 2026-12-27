import CryptoKit
import Foundation
import Network
import Security

// MARK: - Minimal Test Runner

private var passedTests = 0
private var failedTests: [String] = []

private func expect(_ condition: @autoclosure () -> Bool, _ message: String, file: StaticString = #file, line: UInt = #line) throws {
    guard condition() else {
        throw TestFailure("\(file):\(line): \(message)")
    }
}

private func expectEqual<T: Equatable>(_ actual: T, _ expected: T, _ message: String = "", file: StaticString = #file, line: UInt = #line) throws {
    guard actual == expected else {
        let prefix = message.isEmpty ? "" : "\(message) — "
        throw TestFailure("\(file):\(line): \(prefix)expected \(expected), got \(actual)")
    }
}

private struct TestFailure: Error, CustomStringConvertible {
    let description: String
    init(_ description: String) { self.description = description }
}

@MainActor
private func runTest(_ name: String, _ body: () async throws -> Void) async {
    do {
        try await body()
        passedTests += 1
        print("PASS  \(name)")
    } catch {
        failedTests.append("\(name): \(error)")
        print("FAIL  \(name): \(error)")
    }
}

// MARK: - Test Doubles

/// The default Mac, as the single-pairing tests see it.
@MainActor
private extension PairingStore {
    var current: Pairing? { defaultId.flatMap { pairing($0) } }
    var generation: Int { defaultId.flatMap { generation(of: $0) } ?? 0 }

    func updateMode(_ mode: ConnectionMode) throws -> Pairing {
        try updateMode(mode, for: defaultId ?? "")
    }

    @discardableResult
    func rememberLanOrigin(_ origin: LanAddress, matchingPin pin: String) -> Pairing? {
        rememberLanOrigin(origin, matchingPin: pin, for: defaultId ?? "")
    }
}

private final class InMemoryPairingStorage: PairingStorage {
    var data: Data?
    var updateStatus: OSStatus = errSecSuccess
    var updateCount = 0
    var deleteCount = 0

    func load() -> Data? { data }

    func update(_ data: Data) -> OSStatus {
        updateCount += 1
        if updateStatus == errSecSuccess {
            self.data = data
        }
        return updateStatus
    }

    func delete() -> OSStatus {
        deleteCount += 1
        data = nil
        return errSecSuccess
    }
}

private final class MockNetworkMonitor: NetworkMonitoring, @unchecked Sendable {
    private var handler: (@Sendable (NetworkPathSnapshot) -> Void)?
    private(set) var current: NetworkPathSnapshot

    init(initial: NetworkPathSnapshot = .unknown) {
        self.current = initial
    }

    func start(onChange: @escaping @Sendable (NetworkPathSnapshot) -> Void) {
        self.handler = onChange
    }

    func stop() {
        handler = nil
    }

    func emit(_ next: NetworkPathSnapshot) {
        current = next
        handler?(next)
    }
}

private final class MockDiscovery: LanDiscovering, @unchecked Sendable {
    private let lock = NSLock()
    var originsToReturn: [LanAddress] = []
    var delayNs: UInt64 = 0
    private(set) var callCount = 0
    private(set) var requestedPins: [CertPin] = []

    func discoverOrigins(pin: CertPin, timeout: TimeInterval) async -> [LanAddress] {
        let (delay, result): (UInt64, [LanAddress]) = lock.withLock {
            callCount += 1
            requestedPins.append(pin)
            return (delayNs, originsToReturn)
        }

        if delay > 0 {
            try? await Task.sleep(nanoseconds: delay)
        }
        return Task.isCancelled ? [] : result
    }
}

private struct RecordedCall: Sendable {
    let route: ConnectionRoute
    let origin: String
    let method: String
    let path: String
    let hadToken: Bool
}

private final class MockTransport: TransportClient, @unchecked Sendable {
    private let lock = NSLock()
    var tailscaleTunnelUp = true
    var healthResults: [String: LanHealthResult] = [:]
    var healthDelaysNs: [String: UInt64] = [:]
    var lanResponses: [String: Result<HTTPResponse, Error>] = [:]
    var tailscaleResponse: Result<HTTPResponse, Error> = .success(HTTPResponse(status: 200, data: Data("{\"ok\":true}".utf8)))
    var lanSendHandler: (@Sendable (String, LanAddress, CertPin, String, Data?, String?) async throws -> HTTPResponse)?
    var tailscaleSendHandler: (@Sendable (String, MacAddress, String, Data?, String?) async throws -> HTTPResponse)?

    private(set) var healthCalls: [String] = []
    private(set) var sendCalls: [RecordedCall] = []
    private(set) var cancelAllCount = 0

    func hasTailscaleTunnelRoute(to address: MacAddress) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return tailscaleTunnelUp
    }

    func sendTailscale(
        method: String,
        address: MacAddress,
        path: String,
        bodyData: Data?,
        token: String?,
        timeout: TimeInterval?
    ) async throws -> HTTPResponse {
        let (tunnelUp, handler, fallback): (
            Bool,
            (@Sendable (String, MacAddress, String, Data?, String?) async throws -> HTTPResponse)?,
            Result<HTTPResponse, Error>
        ) = lock.withLock {
            sendCalls.append(RecordedCall(route: .tailscale, origin: address.origin, method: method, path: path, hadToken: token != nil))
            return (tailscaleTunnelUp, tailscaleSendHandler, tailscaleResponse)
        }

        guard tunnelUp else {
            throw TransportError(kind: .noTailscaleTunnel, route: .tailscale, message: "No tunnel")
        }
        if let handler {
            return try await handler(method, address, path, bodyData, token)
        }
        return try fallback.get()
    }

    func sendLan(
        method: String,
        address: LanAddress,
        pin: CertPin,
        path: String,
        bodyData: Data?,
        token: String?,
        timeout: TimeInterval?
    ) async throws -> HTTPResponse {
        let (handler, scripted): (
            (@Sendable (String, LanAddress, CertPin, String, Data?, String?) async throws -> HTTPResponse)?,
            Result<HTTPResponse, Error>?
        ) = lock.withLock {
            sendCalls.append(RecordedCall(route: .lan, origin: address.origin, method: method, path: path, hadToken: token != nil))
            return (lanSendHandler, lanResponses[address.origin])
        }

        if let handler {
            return try await handler(method, address, pin, path, bodyData, token)
        }
        if let scripted {
            return try scripted.get()
        }
        return HTTPResponse(status: 200, data: Data("{\"via\":\"lan\"}".utf8))
    }

    func healthCheckLan(address: LanAddress, pin: CertPin, timeout: TimeInterval) async -> LanHealthResult {
        let (delay, result): (UInt64, LanHealthResult) = lock.withLock {
            healthCalls.append(address.origin)
            return (healthDelaysNs[address.origin] ?? 0, healthResults[address.origin] ?? .unreachable)
        }

        if delay > 0 {
            do {
                try await Task.sleep(nanoseconds: delay)
            } catch {
                return .cancelled
            }
        }
        return Task.isCancelled ? .cancelled : result
    }

    func retainOnlyLanPin(_ pin: CertPin?) {}

    func cancelAll() {
        lock.lock()
        cancelAllCount += 1
        lock.unlock()
    }

    func postCallCount() -> Int {
        lock.lock()
        defer { lock.unlock() }
        return sendCalls.filter { $0.method == "POST" }.count
    }

    func callSnapshot() -> [RecordedCall] {
        lock.lock()
        defer { lock.unlock() }
        return sendCalls
    }

    func healthCallSnapshot() -> [String] {
        lock.lock()
        defer { lock.unlock() }
        return healthCalls
    }

    func resetCounts() {
        lock.lock()
        healthCalls.removeAll()
        sendCalls.removeAll()
        lock.unlock()
    }
}

// MARK: - Plain HTTP Loopback Server (one canned reply per connection, then close)

private final class PlainHTTPServer: @unchecked Sendable {
    private let listener: NWListener
    private let queue = DispatchQueue(label: "grimoire.test.http-server")
    private let lock = NSLock()
    private var pending: [String]
    private var received: [String] = []
    private(set) var port: UInt16 = 0

    var requests: [String] {
        lock.lock()
        defer { lock.unlock() }
        return received
    }

    init(replies: [String]) throws {
        pending = replies
        listener = try NWListener(using: .tcp, on: .any)
        let ready = DispatchSemaphore(value: 0)
        listener.newConnectionHandler = { [weak self] conn in self?.handle(conn) }
        listener.stateUpdateHandler = { state in
            if case .ready = state { ready.signal() }
            if case .failed = state { ready.signal() }
        }
        listener.start(queue: queue)
        ready.wait()
        guard let assigned = listener.port?.rawValue else { throw TestFailure("Listener had no port") }
        port = assigned
    }

    private func handle(_ conn: NWConnection) {
        conn.start(queue: queue)
        read(conn, Data())
    }

    private func read(_ conn: NWConnection, _ soFar: Data) {
        conn.receive(minimumIncompleteLength: 1, maximumLength: 65536) { [weak self] data, _, _, error in
            guard let self, error == nil else { return conn.cancel() }
            var buffer = soFar
            if let data { buffer.append(data) }
            let text = String(decoding: buffer, as: UTF8.self)
            guard let split = text.range(of: "\r\n\r\n") else { return self.read(conn, buffer) }
            let length = text[..<split.lowerBound].components(separatedBy: "\r\n")
                .first { $0.lowercased().hasPrefix("content-length:") }
                .flatMap { Int($0.split(separator: ":")[1].trimmingCharacters(in: .whitespaces)) } ?? 0
            guard text[split.upperBound...].utf8.count >= length else { return self.read(conn, buffer) }
            self.lock.lock()
            self.received.append(text)
            let reply = self.pending.isEmpty ? "HTTP/1.1 500 X\r\nContent-Length: 0\r\n\r\n" : self.pending.removeFirst()
            self.lock.unlock()
            conn.send(content: Data(reply.utf8), isComplete: true, completion: .contentProcessed { _ in conn.cancel() })
        }
    }

    func stop() { listener.cancel() }
}

// MARK: - In-Process Local TLS Test Server (Ephemeral Loopback Port)

private final class LocalTLSServer: @unchecked Sendable {
    private let listener: NWListener
    private let queue = DispatchQueue(label: "grimoire.test.tls-server")
    private let lock = NSLock()
    private var receivedHTTPBytes = 0
    private var connectionCount = 0
    private var requestCount = 0
    private var respondRedirect = false

    private(set) var port: UInt16 = 0

    init(p12Path: String, password: String, respondRedirect: Bool = false) throws {
        self.respondRedirect = respondRedirect
        let p12Data = try Data(contentsOf: URL(fileURLWithPath: p12Path))
        var imported: CFArray?
        let options: [String: Any] = [kSecImportExportPassphrase as String: password]
        let status = SecPKCS12Import(p12Data as CFData, options as CFDictionary, &imported)
        guard status == errSecSuccess,
              let items = imported as? [[String: Any]],
              let first = items.first,
              let identity = first[kSecImportItemIdentity as String] as! SecIdentity?
        else {
            throw TestFailure("SecPKCS12Import failed (\(status)) for \(p12Path)")
        }

        let tlsOptions = NWProtocolTLS.Options()
        guard let secIdentity = sec_identity_create(identity) else {
            throw TestFailure("sec_identity_create failed")
        }
        sec_protocol_options_set_local_identity(tlsOptions.securityProtocolOptions, secIdentity)
        sec_protocol_options_set_min_tls_protocol_version(tlsOptions.securityProtocolOptions, .TLSv12)

        let tcpOptions = NWProtocolTCP.Options()
        let params = NWParameters(tls: tlsOptions, tcp: tcpOptions)
        params.allowLocalEndpointReuse = true

        let listener = try NWListener(using: params)
        self.listener = listener

        let readySem = DispatchSemaphore(value: 0)
        var listenError: Error?
        listener.newConnectionHandler = { [weak self] conn in
            self?.handleConnection(conn)
        }
        listener.stateUpdateHandler = { state in
            switch state {
            case .ready:
                readySem.signal()
            case .failed(let err):
                listenError = err
                readySem.signal()
            default:
                break
            }
        }
        listener.start(queue: queue)
        readySem.wait()
        if let listenError { throw listenError }
        guard let assignedPort = listener.port?.rawValue else {
            throw TestFailure("Listener had no port")
        }
        self.port = assignedPort
    }

    var totalReceivedHTTPBytes: Int {
        lock.lock()
        defer { lock.unlock() }
        return receivedHTTPBytes
    }

    var totalConnections: Int {
        lock.lock()
        defer { lock.unlock() }
        return connectionCount
    }

    var totalRequests: Int {
        lock.lock()
        defer { lock.unlock() }
        return requestCount
    }

    func stop() {
        listener.cancel()
    }

    private func handleConnection(_ conn: NWConnection) {
        lock.lock()
        connectionCount += 1
        lock.unlock()
        conn.start(queue: queue)
        receiveLoop(conn)
    }

    private func receiveLoop(_ conn: NWConnection) {
        conn.receive(minimumIncompleteLength: 1, maximumLength: 65536) { [weak self] data, _, isComplete, error in
            guard let self else { return }
            if let data, !data.isEmpty {
                let redirect: Bool
                self.lock.lock()
                self.receivedHTTPBytes += data.count
                self.requestCount += 1
                redirect = self.respondRedirect
                self.lock.unlock()

                let responseText: String
                if redirect {
                    responseText = "HTTP/1.1 302 Found\r\nLocation: https://example.com/evil\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\n{}"
                } else {
                    responseText = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\n{}"
                }
                conn.send(content: Data(responseText.utf8), completion: .contentProcessed { _ in
                    if !isComplete && error == nil {
                        self.receiveLoop(conn)
                    }
                })
            } else if isComplete || error != nil {
                conn.cancel()
            }
        }
    }
}

// MARK: - Test Suite Entry

@main
struct ConnectivityTestMain {
    static func main() async {
        let pinHexA = String(repeating: "a", count: 64)
        let pinA = CertPin(hex: pinHexA)!
        let lan1 = LanAddress(origin: "https://192.168.1.42:47621")!
        let lan2 = LanAddress(origin: "https://10.0.0.5:47621")!
        let lanDiscovered = LanAddress(origin: "https://192.168.1.99:47621")!
        let tsMac = MacAddress(origin: "http://100.101.102.103:47621")!

        // 1. Address, Pin, Path, Bonjour filter validation
        await runTest("LanAddress strict RFC 1918 IPv4 validation") {
            let valid = [
                ("https://10.0.0.1:47621", "https://10.0.0.1:47621"),
                ("https://10.255.255.255:47621/", "https://10.255.255.255:47621"),
                ("https://172.16.0.1:47621", "https://172.16.0.1:47621"),
                ("https://172.31.255.254:47621", "https://172.31.255.254:47621"),
                ("https://192.168.0.1:47621", "https://192.168.0.1:47621"),
                ("https://192.168.1.42:47621/", "https://192.168.1.42:47621"),
            ]
            for (input, expected) in valid {
                let parsed = LanAddress(origin: input)
                try expectEqual(parsed?.origin, expected, "Should accept \(input)")
            }

            let invalid = [
                "http://192.168.1.42:47621",
                "https://192.168.1.42:443",
                "https://192.168.1.42",
                "https://127.0.0.1:47621",
                "https://100.64.0.1:47621",
                "https://169.254.1.2:47621",
                "https://172.15.255.255:47621",
                "https://172.32.0.1:47621",
                "https://8.8.8.8:47621",
                "https://192.168.01.1:47621",
                "https://mac.local:47621",
                "https://[::1]:47621",
                "https://[fd7a:115c:a1e0::1]:47621",
                "HTTPS://192.168.1.42:47621",
            ]
            for input in invalid {
                try expect(LanAddress(origin: input) == nil, "Should reject \(input)")
            }
        }

        await runTest("MacAddress Tailscale validation preserved") {
            try expectEqual(MacAddress(origin: "http://100.64.0.1:47621")?.origin, "http://100.64.0.1:47621")
            try expectEqual(MacAddress(origin: "http://100.127.255.254:47621")?.origin, "http://100.127.255.254:47621")
            try expectEqual(MacAddress(origin: "http://[fd7a:115c:a1e0::1]:47621")?.origin, "http://[fd7a:115c:a1e0::1]:47621")
            try expect(MacAddress(origin: "https://100.64.0.1:47621") == nil, "Tailscale must be http")
            try expect(MacAddress(origin: "http://192.168.1.42:47621") == nil, "Tailscale must reject RFC 1918")
            try expect(MacAddress(origin: "http://100.63.0.1:47621") == nil, "Tailscale must reject outside 100.64/10")
            try expect(MacAddress(origin: "http://100.128.0.1:47621") == nil, "Tailscale must reject outside 100.64/10")
        }

        await runTest("CertPin strict 64 lowercase hex, Bonjour instance name, constant-time match") {
            let validHex = "0123456789abcdef" + String(repeating: "0", count: 48)
            let pin = CertPin(hex: validHex)
            try expect(pin != nil, "Valid lowercase 64 hex pin")
            try expectEqual(pin?.bonjourInstanceName, "Grimoire-0123456789abcdef")

            try expect(CertPin(hex: validHex.uppercased()) == nil, "Must reject uppercase hex")
            try expect(CertPin(hex: String(validHex.dropLast())) == nil, "Must reject 63 hex")
            try expect(CertPin(hex: validHex + "0") == nil, "Must reject 65 hex")
            try expect(CertPin(hex: String(repeating: "g", count: 64)) == nil, "Must reject non-hex")

            let sampleDER = Data("test-leaf-cert-bytes".utf8)
            let digestHex = CertPin.hexString(for: CertPin.sha256(der: sampleDER))
            let exactPin = CertPin(hex: digestHex)!
            try expect(exactPin.matches(derCertificate: sampleDER), "Exact DER should match")
            var tampered = sampleDER
            tampered[0] ^= 0x01
            try expect(!exactPin.matches(derCertificate: tampered), "Tampered DER must not match")
        }

        await runTest("BonjourLanDiscovery.filterResolvedIPv4 filters private IPv4 and port 47621 only") {
            let filtered = BonjourLanDiscovery.filterResolvedIPv4(
                addresses: ["8.8.8.8", "127.0.0.1", "169.254.1.5", "100.64.1.2", "192.168.1.50", "10.0.0.8", "192.168.1.50", "fe80::1"],
                port: 47621
            )
            try expectEqual(filtered.map(\.origin), ["https://192.168.1.50:47621", "https://10.0.0.8:47621"])

            let wrongPort = BonjourLanDiscovery.filterResolvedIPv4(addresses: ["192.168.1.50"], port: 443)
            try expect(wrongPort.isEmpty, "Wrong port must be rejected")
        }

        await runTest("APIPath validation blocks traversal and non-/api paths") {
            try expectEqual(lan1.url(path: "/api/health")?.absoluteString, "https://192.168.1.42:47621/api/health")
            try expectEqual(lan1.url(path: "/api/events?after=5&wait=25")?.absoluteString, "https://192.168.1.42:47621/api/events?after=5&wait=25")
            try expect(lan1.url(path: "/health") == nil, "Non-/api/ rejected")
            try expect(lan1.url(path: "/api/../etc/passwd") == nil, "Dot-dot traversal rejected")
            try expect(lan1.url(path: "/api/pair#frag") == nil, "Fragment rejected")
            try expect(lan1.url(path: "/api/has space") == nil, "Unencoded space rejected")
        }

        // 2. Legacy PairingStore & Mode Persistence
        await runTest("PairingStore loads legacy Tailscale-only Keychain JSON cleanly") {
            let storage = InMemoryPairingStorage()
            storage.data = Data(#"{"host":"http://100.101.102.103:47621","token":"tok_1234567890abcdef","deviceId":"dev-1","mac":"Studio Mac"}"#.utf8)
            let store = PairingStore(storage: storage, checkFreshInstall: false)
            let current = try expectNotNil(store.current, "Legacy pairing must load")
            try expectEqual(current.host, "http://100.101.102.103:47621")
            try expectEqual(current.hasTailscale, true)
            try expectEqual(current.hasLan, false)
            try expectEqual(current.effectiveMode, .auto)
            try expectEqual(storage.deleteCount, 0)
        }

        await runTest("PairingStore persists LAN-only pairing, mode updates, and remembered IP without bumping generation") {
            let storage = InMemoryPairingStorage()
            let store = PairingStore(storage: storage, checkFreshInstall: false)
            let pairing = Pairing(
                host: "",
                token: "tok_1234567890abcdef",
                deviceId: "dev-2",
                mac: "Nearby Mac",
                lan: LanPairing(origins: [lan1.origin], pin: pinHexA),
                mode: .lan
            )
            try store.save(pairing)
            let genAfterSave = store.generation
            try expectEqual(genAfterSave, 1)
            try expectEqual(store.current?.hasLan, true)
            try expectEqual(store.current?.hasTailscale, false)

            // Reject impossible tailscale-only mode on LAN-only pairing
            var rejected = false
            do {
                _ = try store.updateMode(.tailscale)
            } catch {
                rejected = true
            }
            try expect(rejected, "Must reject tailscale mode when pairing has no Tailscale address")

            // Switching LAN-only pairing to auto works and does NOT bump generation
            _ = try store.updateMode(.auto)
            try expectEqual(store.generation, genAfterSave)
            try expectEqual(store.current?.effectiveMode, .auto)

            // Remembering a discovered LAN IP promotes to index 0 without bumping generation
            let beforeUpdates = storage.updateCount
            store.rememberLanOrigin(lanDiscovered, matchingPin: pinHexA)
            try expectEqual(store.generation, genAfterSave)
            try expectEqual(store.current?.lan?.origins, [lanDiscovered.origin, lan1.origin])
            try expectEqual(storage.updateCount, beforeUpdates + 1)

            // Remembering the same index-0 IP is a no-op (zero extra Keychain writes)
            store.rememberLanOrigin(lanDiscovered, matchingPin: pinHexA)
            try expectEqual(storage.updateCount, beforeUpdates + 1)

            // Reload from storage verifies persistence
            let reloaded = PairingStore(storage: storage, checkFreshInstall: false)
            try expectEqual(reloaded.current?.effectiveMode, .auto)
            try expectEqual(reloaded.current?.lan?.origins, [lanDiscovered.origin, lan1.origin])
        }

        // 3. ConnectionRouter Behavior, Failover, Switch-Back, Cooldown, Bonjour, No-POST-Retry
        await runTest("Nearby LAN-only pairing without Tailscale preflights health and dispatches POST /api/pair once") {
            let transport = MockTransport()
            transport.tailscaleTunnelUp = false
            transport.healthResults[lan1.origin] = .unreachable
            transport.healthDelaysNs[lan1.origin] = 200_000_000 // 200ms slow dead IP
            transport.healthResults[lan2.origin] = .healthy
            transport.healthDelaysNs[lan2.origin] = 5_000_000 // 5ms live IP
            transport.lanResponses[lan2.origin] = .success(HTTPResponse(
                status: 200,
                data: Data(#"{"token":"tok_1234567890abcdef","deviceId":"d1","mac":"Mac"}"#.utf8)
            ))

            let router = ConnectionRouter(
                transport: transport,
                discovery: MockDiscovery(),
                networkMonitor: MockNetworkMonitor(),
                timing: RouterTiming(healthTimeout: 1.0, bonjourTimeout: 0.5, lanCooldownSteps: [5, 15, 30, 60], bonjourMinInterval: 10, postPreflightStaleAge: 15)
            )
            let start = ProcessInfo.processInfo.systemUptime
            let result = try await router.pair(
                tailscale: nil,
                lan: LanPairing(origins: [lan1.origin, lan2.origin], pin: pinHexA),
                mode: .auto,
                path: "/api/pair",
                bodyData: Data(#"{"code":"ABCD2345","name":"iPhone"}"#.utf8)
            )
            let elapsedMs = (ProcessInfo.processInfo.systemUptime - start) * 1000

            try expectEqual(result.target, .lan(lan2, pinA))
            try expectEqual(result.response.status, 200)
            try expectEqual(transport.postCallCount(), 1)
            try expect(elapsedMs < 150, "Parallel health race should pick fast origin without waiting 200ms for dead origin (took \(String(format: "%.1f", elapsedMs))ms)")
        }

        await runTest("Auto mode: LAN-first -> Tailscale fallback -> bounded cooldown -> Wi-Fi switch-back") {
            var fakeNow: TimeInterval = 1000
            let transport = MockTransport()
            transport.tailscaleTunnelUp = true
            transport.healthResults[lan1.origin] = .healthy
            let monitor = MockNetworkMonitor(initial: NetworkPathSnapshot(
                isSatisfied: true, usesWifi: true, usesWired: false, usesCellular: false, usesOther: false, signature: "wifi-home"
            ))
            let storage = InMemoryPairingStorage()
            let store = PairingStore(storage: storage, checkFreshInstall: false)
            let pairing = Pairing(
                host: tsMac.origin,
                token: "tok_1234567890abcdef",
                deviceId: "d1",
                mac: "Mac",
                lan: LanPairing(origins: [lan1.origin], pin: pinHexA),
                mode: .auto
            )
            try store.save(pairing)

            let router = ConnectionRouter(
                transport: transport,
                discovery: MockDiscovery(),
                networkMonitor: monitor,
                timing: RouterTiming(healthTimeout: 0.5, bonjourTimeout: 0.2, lanCooldownSteps: [5, 15, 30, 60], bonjourMinInterval: 10, postPreflightStaleAge: 15),
                now: { fakeNow }
            )
            router.bind(
                pairingProvider: { [weak store] in
                    guard let store, let current = store.current else { return nil }
                    return (current, store.generation)
                },
                rememberLanOrigin: { [weak store] origin, pin in
                    store?.rememberLanOrigin(origin, matchingPin: pin)
                }
            )

            // 1. At home: LAN-first
            let r1 = try await router.send(method: "GET", path: "/api/hello", bodyData: nil, pairing: store.current!, generation: store.generation)
            try expectEqual(r1.status, 200)
            try expectEqual(router.status(for: store.current).route, .lan)
            let statusDict = router.status(for: store.current).bridgeDictionary
            try expectEqual(Set(statusDict.keys), Set(["mode", "route", "hasLan", "hasTailscale"]))

            // 2. Leave home: LAN GET fails -> transparent failover to Tailscale
            transport.healthResults[lan1.origin] = .unreachable
            transport.lanResponses[lan1.origin] = .failure(TransportError(kind: .unreachable, route: .lan, message: "LAN gone"))
            let r2 = try await router.send(method: "GET", path: "/api/familiars", bodyData: nil, pairing: store.current!, generation: store.generation)
            try expectEqual(r2.status, 200)
            try expectEqual(router.status(for: store.current).route, .tailscale)

            // 3. During 5s cooldown on Tailscale: 10 requests perform ZERO LAN probes!
            transport.resetCounts()
            for _ in 0..<10 {
                _ = try await router.send(method: "GET", path: "/api/inbox", bodyData: nil, pairing: store.current!, generation: store.generation)
            }
            try expectEqual(transport.healthCallSnapshot().count, 0, "Cooldown must prevent LAN probe storms")
            try expectEqual(transport.callSnapshot().allSatisfy { $0.route == .tailscale }, true)

            // 4. Advance clock past 5s cooldown (still away): request succeeds immediately on Tailscale and triggers background probe (advancing cooldown to 15s)
            fakeNow += 6
            _ = try await router.send(method: "GET", path: "/api/drafts", bodyData: nil, pairing: store.current!, generation: store.generation)
            try await Task.sleep(nanoseconds: 50_000_000)
            try expectEqual(transport.healthCallSnapshot().count, 1, "Background probe runs once after cooldown expires")

            // Within the new 15s cooldown (advance 10s), still ZERO new LAN probes
            fakeNow += 10
            transport.resetCounts()
            _ = try await router.send(method: "GET", path: "/api/drafts", bodyData: nil, pairing: store.current!, generation: store.generation)
            try await Task.sleep(nanoseconds: 30_000_000)
            try expectEqual(transport.healthCallSnapshot().count, 0, "Backed-off 15s cooldown must hold")

            // 5. Return home: Wi-Fi network change clears cooldown immediately and switches back to LAN!
            transport.healthResults[lan1.origin] = .healthy
            transport.lanResponses[lan1.origin] = .success(HTTPResponse(status: 200, data: Data("{\"via\":\"lan\"}".utf8)))
            // A poll still in flight over the tunnel must not undo a successful local probe.
            transport.tailscaleSendHandler = { _, _, _, _, _ in
                try await Task.sleep(nanoseconds: 150_000_000)
                return HTTPResponse(status: 200, data: Data())
            }
            fakeNow += 10
            _ = try await router.send(method: "GET", path: "/api/events", bodyData: nil, pairing: store.current!, generation: store.generation)
            try expectEqual(router.status(for: store.current).route, .lan, "A late tunnel response must not undo the switch to LAN")
            transport.tailscaleSendHandler = nil

            monitor.emit(NetworkPathSnapshot(
                isSatisfied: true, usesWifi: true, usesWired: false, usesCellular: false, usesOther: false, signature: "wifi-home-returned"
            ))
            try await Task.sleep(nanoseconds: 50_000_000)
            try expectEqual(router.status(for: store.current).route, .lan, "Wi-Fi return must trigger automatic LAN switch-back")

            transport.resetCounts()
            _ = try await router.send(method: "GET", path: "/api/hello", bodyData: nil, pairing: store.current!, generation: store.generation)
            try expectEqual(transport.callSnapshot().map(\.route), [.lan], "Next request after switch-back must use LAN")
        }

        await runTest("Cellular-only fast-path skips LAN probes completely (0ms LAN penalty)") {
            let transport = MockTransport()
            transport.tailscaleTunnelUp = true
            transport.healthResults[lan1.origin] = .unreachable
            let monitor = MockNetworkMonitor(initial: NetworkPathSnapshot(
                isSatisfied: true, usesWifi: false, usesWired: false, usesCellular: true, usesOther: false, signature: "cell"
            ))
            let pairing = Pairing(
                host: tsMac.origin,
                token: "tok_1234567890abcdef",
                deviceId: "d1",
                mac: "Mac",
                lan: LanPairing(origins: [lan1.origin], pin: pinHexA),
                mode: .auto
            )
            let router = ConnectionRouter(transport: transport, discovery: MockDiscovery(), networkMonitor: monitor)
            let reply = try await router.send(method: "GET", path: "/api/hello", bodyData: nil, pairing: pairing, generation: 1)
            try expectEqual(reply.status, 200)
            try expectEqual(router.status(for: pairing).route, .tailscale)
            try expectEqual(transport.healthCallSnapshot().count, 0, "Cellular-only must skip LAN health probe")
        }

        await runTest("Bonjour discovery recovers changing Mac LAN IP and persists it to pairing") {
            let transport = MockTransport()
            transport.tailscaleTunnelUp = false
            transport.healthResults[lan1.origin] = .unreachable
            transport.healthResults[lanDiscovered.origin] = .healthy
            transport.lanResponses[lanDiscovered.origin] = .success(HTTPResponse(status: 200, data: Data("{\"ok\":true}".utf8)))

            let discovery = MockDiscovery()
            discovery.originsToReturn = [lanDiscovered]

            let storage = InMemoryPairingStorage()
            let store = PairingStore(storage: storage, checkFreshInstall: false)
            try store.save(Pairing(
                host: "",
                token: "tok_1234567890abcdef",
                deviceId: "d1",
                mac: "Mac",
                lan: LanPairing(origins: [lan1.origin], pin: pinHexA),
                mode: .lan
            ))

            let router = ConnectionRouter(transport: transport, discovery: discovery, networkMonitor: MockNetworkMonitor())
            router.bind(
                pairingProvider: { [weak store] in
                    guard let store, let current = store.current else { return nil }
                    return (current, store.generation)
                },
                rememberLanOrigin: { [weak store] origin, pin in
                    store?.rememberLanOrigin(origin, matchingPin: pin)
                }
            )

            let reply = try await router.send(method: "GET", path: "/api/hello", bodyData: nil, pairing: store.current!, generation: store.generation)
            try expectEqual(reply.status, 200)
            try expectEqual(discovery.callCount, 1)
            try expectEqual(router.activeLanOrigin, lanDiscovered)
            try expectEqual(store.current?.lan?.origins.first, lanDiscovered.origin)
        }

        await runTest("POST is NEVER retried after dispatch (pair and authenticated POST)") {
            let transport = MockTransport()
            transport.tailscaleTunnelUp = true
            transport.healthResults[lan1.origin] = .healthy
            transport.lanResponses[lan1.origin] = .failure(TransportError(kind: .unreachable, route: .lan, message: "Dropped mid-POST"))

            let pairing = Pairing(
                host: tsMac.origin,
                token: "tok_1234567890abcdef",
                deviceId: "d1",
                mac: "Mac",
                lan: LanPairing(origins: [lan1.origin], pin: pinHexA),
                mode: .auto
            )
            let router = ConnectionRouter(transport: transport, discovery: MockDiscovery(), networkMonitor: MockNetworkMonitor())

            // Pair POST fails after preflight -> MUST NOT retry on Tailscale
            var pairFailed = false
            do {
                _ = try await router.pair(
                    tailscale: tsMac,
                    lan: pairing.lan,
                    mode: .auto,
                    path: "/api/pair",
                    bodyData: Data(#"{"code":"ABCD2345","name":"iPhone"}"#.utf8)
                )
            } catch {
                pairFailed = true
            }
            try expect(pairFailed, "Failed POST /api/pair must throw")
            try expectEqual(transport.postCallCount(), 1, "POST /api/pair must NEVER be retried after dispatch")

            // Authenticated POST fails after preflight -> MUST NOT retry on Tailscale
            transport.resetCounts()
            var postFailed = false
            do {
                _ = try await router.send(
                    method: "POST",
                    path: "/api/familiars/a1/messages",
                    bodyData: Data(#"{"text":"hi"}"#.utf8),
                    pairing: pairing,
                    generation: 1
                )
            } catch {
                postFailed = true
            }
            try expect(postFailed, "Failed authenticated POST must throw")
            try expectEqual(transport.postCallCount(), 1, "Authenticated POST must NEVER be retried after dispatch")
            try expectEqual(transport.healthCallSnapshot().count, 1, "Preflight ran without credentials before POST")
        }

        await runTest("LAN-only and Tailscale-only modes strictly isolate transports") {
            let transport = MockTransport()
            transport.tailscaleTunnelUp = true
            transport.healthResults[lan1.origin] = .unreachable
            let discovery = MockDiscovery()

            let dualPairingLanOnly = Pairing(
                host: tsMac.origin,
                token: "tok_1234567890abcdef",
                deviceId: "d1",
                mac: "Mac",
                lan: LanPairing(origins: [lan1.origin], pin: pinHexA),
                mode: .lan
            )
            let router = ConnectionRouter(transport: transport, discovery: discovery, networkMonitor: MockNetworkMonitor())
            var lanOnlyFailed = false
            do {
                _ = try await router.send(method: "GET", path: "/api/hello", bodyData: nil, pairing: dualPairingLanOnly, generation: 1)
            } catch {
                lanOnlyFailed = true
            }
            try expect(lanOnlyFailed, "LAN-only must fail when LAN is unreachable")
            try expect(transport.callSnapshot().allSatisfy { $0.route != .tailscale }, "LAN-only must never touch Tailscale")

            // Tailscale-only mode
            transport.resetCounts()
            let dualPairingTsOnly = Pairing(
                host: tsMac.origin,
                token: "tok_1234567890abcdef",
                deviceId: "d1",
                mac: "Mac",
                lan: LanPairing(origins: [lan1.origin], pin: pinHexA),
                mode: .tailscale
            )
            let discoveryBefore = discovery.callCount
            let reply = try await router.send(method: "GET", path: "/api/hello", bodyData: nil, pairing: dualPairingTsOnly, generation: 1)
            try expectEqual(reply.status, 200)
            try expectEqual(transport.healthCallSnapshot().count, 0, "Tailscale-only must never probe LAN")
            try expectEqual(discovery.callCount, discoveryBefore, "Tailscale-only must never invoke Bonjour")
            try expectEqual(router.status(for: dualPairingTsOnly).route, .tailscale)
        }

        await runTest("Single-flight preflight coalesces 10 concurrent startup requests into 1 LAN probe") {
            let transport = MockTransport()
            transport.healthResults[lan1.origin] = .healthy
            transport.healthDelaysNs[lan1.origin] = 30_000_000 // 30ms
            let pairing = Pairing(
                host: tsMac.origin,
                token: "tok_1234567890abcdef",
                deviceId: "d1",
                mac: "Mac",
                lan: LanPairing(origins: [lan1.origin], pin: pinHexA),
                mode: .auto
            )
            let router = ConnectionRouter(transport: transport, discovery: MockDiscovery(), networkMonitor: MockNetworkMonitor())

            try await withThrowingTaskGroup(of: HTTPResponse.self) { group in
                for i in 0..<10 {
                    group.addTask { @MainActor in
                        try await router.send(method: "GET", path: "/api/familiars?n=\(i)", bodyData: nil, pairing: pairing, generation: 1)
                    }
                }
                var count = 0
                for try await res in group {
                    try expectEqual(res.status, 200)
                    count += 1
                }
                try expectEqual(count, 10)
            }
            try expectEqual(transport.healthCallSnapshot().count, 1, "10 concurrent cold-start requests must coalesce onto 1 preflight")
        }

        await runTest("GET fails over from Tailscale to LAN and does NOT fail over on HTTP 401/500 or cancellation") {
            let transport = MockTransport()
            transport.tailscaleTunnelUp = true
            transport.healthResults[lan1.origin] = .unreachable
            let pairing = Pairing(
                host: tsMac.origin,
                token: "tok_1234567890abcdef",
                deviceId: "d1",
                mac: "Mac",
                lan: LanPairing(origins: [lan1.origin], pin: pinHexA),
                mode: .auto
            )
            let router = ConnectionRouter(transport: transport, discovery: MockDiscovery(), networkMonitor: MockNetworkMonitor())

            // Start on Tailscale
            _ = try await router.send(method: "GET", path: "/api/hello", bodyData: nil, pairing: pairing, generation: 1)
            try expectEqual(router.status(for: pairing).route, .tailscale)

            // HTTP 401 on Tailscale is authoritative — must NOT fail over to LAN
            transport.healthResults[lan1.origin] = .healthy
            transport.tailscaleResponse = .success(HTTPResponse(status: 401, data: Data("{}".utf8)))
            transport.resetCounts()
            let unauth = try await router.send(method: "GET", path: "/api/hello", bodyData: nil, pairing: pairing, generation: 1)
            try expectEqual(unauth.status, 401)
            try expectEqual(transport.callSnapshot().map(\.route), [.tailscale], "401 must not fail over")

            // Transport error on Tailscale -> fails over ONCE to LAN
            transport.tailscaleResponse = .failure(TransportError(kind: .unreachable, route: .tailscale, message: "Tailscale down"))
            transport.resetCounts()
            let recovered = try await router.send(method: "GET", path: "/api/inbox", bodyData: nil, pairing: pairing, generation: 1)
            try expectEqual(recovered.status, 200)
            try expectEqual(router.status(for: pairing).route, .lan)
            try expectEqual(transport.callSnapshot().map(\.route), [.tailscale, .lan])

            // Explicit cancellation must NOT fail over
            transport.lanResponses[lan1.origin] = .failure(TransportError(kind: .cancelled, route: .lan, message: "Cancelled"))
            transport.tailscaleResponse = .success(HTTPResponse(status: 200, data: Data("{}".utf8)))
            transport.resetCounts()
            var cancelledThrew = false
            do {
                _ = try await router.send(method: "GET", path: "/api/events", bodyData: nil, pairing: pairing, generation: 1)
            } catch {
                cancelledThrew = true
            }
            try expect(cancelledThrew, "Cancelled GET must throw")
            try expectEqual(transport.callSnapshot().map(\.route), [.lan], "Cancelled GET must not fail over")
        }

        await runTest("Foreground return clears cooldown and preflights before POST without credentials") {
            let transport = MockTransport()
            transport.tailscaleTunnelUp = true
            transport.healthResults[lan1.origin] = .healthy
            let pairing = Pairing(
                host: tsMac.origin,
                token: "tok_1234567890abcdef",
                deviceId: "d1",
                mac: "Mac",
                lan: LanPairing(origins: [lan1.origin], pin: pinHexA),
                mode: .auto
            )
            let router = ConnectionRouter(transport: transport, discovery: MockDiscovery(), networkMonitor: MockNetworkMonitor())

            // Establish LAN route
            _ = try await router.send(method: "GET", path: "/api/hello", bodyData: nil, pairing: pairing, generation: 1)
            try expectEqual(router.status(for: pairing).route, .lan)

            // Leave home while in background, then return to foreground
            transport.healthResults[lan1.origin] = .unreachable
            transport.resetCounts()
            router.didEnterForeground()

            // POST must preflight (no credentials), discover LAN is gone, and dispatch POST ONCE to Tailscale!
            let postReply = try await router.send(
                method: "POST",
                path: "/api/familiars/a1/messages",
                bodyData: Data(#"{"text":"hello"}"#.utf8),
                pairing: pairing,
                generation: 1
            )
            try expectEqual(postReply.status, 200)
            try expectEqual(transport.healthCallSnapshot().count, 1, "Preflight checked LAN without credentials")
            try expectEqual(transport.callSnapshot().map(\.route), [.tailscale], "POST dispatched once directly to verified Tailscale route")
            try expectEqual(transport.postCallCount(), 1)
        }

        await runTest("LanPairing.parse validates strict origins, deduplicates, and rejects invalid inputs") {
            let parsed = try LanPairing.parse(from: [
                "origins": ["https://192.168.1.42:47621/", "https://10.0.0.5:47621", "https://192.168.1.42:47621"],
                "pin": pinHexA,
            ])
            try expectEqual(parsed.origins, ["https://192.168.1.42:47621", "https://10.0.0.5:47621"])
            try expectEqual(parsed.pin, pinHexA)

            let badPayloads: [[String: Any]] = [
                ["origins": [], "pin": pinHexA],
                ["origins": ["http://192.168.1.42:47621"], "pin": pinHexA],
                ["origins": ["https://192.168.1.42:47621", "https://8.8.8.8:47621"], "pin": pinHexA],
                ["origins": ["https://192.168.1.42:47621"], "pin": pinHexA.uppercased()],
                ["origins": ["https://192.168.1.42:47621"], "pin": "short"],
            ]
            for bad in badPayloads {
                var threw = false
                do {
                    _ = try LanPairing.parse(from: bad)
                } catch {
                    threw = true
                }
                try expect(threw, "Invalid lan payload must throw: \(bad)")
            }
        }

        await runTest("Tailscale HTTP over Network.framework sends one request and reads a Content-Length reply") {
            let replies = [
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
                "HTTP/1.1 302 Found\r\nLocation: http://example.com/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            ]
            let server = try PlainHTTPServer(replies: replies)
            defer { server.stop() }
            let client = TailscaleHTTP(maxReply: 1024)
            let base = "http://127.0.0.1:\(server.port)"

            let ok = try await client.send(method: "POST", url: URL(string: base + "/api/pair?x=1")!, bodyData: Data("{\"a\":1}".utf8), token: "t0k", timeout: 3)
            try expectEqual(ok.status, 200)
            try expectEqual(String(decoding: ok.data, as: UTF8.self), "{\"ok\":true}")
            let sent = server.requests[0]
            try expect(sent.hasPrefix("POST /api/pair?x=1 HTTP/1.1\r\nHost: 127.0.0.1:\(server.port)\r\n"), "request line and host: \(sent)")
            try expect(sent.contains("Authorization: Bearer t0k\r\n") && sent.contains("Content-Length: 7\r\n"), "headers: \(sent)")
            try expect(sent.hasSuffix("\r\n\r\n{\"a\":1}"), "body: \(sent)")

            let redirect = try await client.send(method: "GET", url: URL(string: base + "/api/hello")!, bodyData: nil, token: nil, timeout: 3)
            try expectEqual(redirect.status, 302, "Redirects come back as their status")
            try expectEqual(server.requests.count, 2, "Redirect must not be followed")

            do {
                _ = try await client.send(method: "GET", url: URL(string: base + "/api/hello")!, bodyData: nil, token: nil, timeout: 3)
                throw TestFailure("Chunked reply must be rejected")
            } catch let error as TransportError {
                try expectEqual(error.kind, .invalidReply)
            }
        }

        // 4. Several paired Macs
        let tsMacB = MacAddress(origin: "http://100.101.102.104:47621")!
        let pairReplies = [
            tsMac.origin: #"{"token":"tok_studio_1234567890","deviceId":"dA","mac":"Studio"}"#,
            tsMacB.origin: #"{"token":"tok_laptop_1234567890","deviceId":"dB","mac":"Laptop"}"#,
        ]
        func multiMacRouter(_ transport: MockTransport) -> @MainActor () -> ConnectionRouter {
            { ConnectionRouter(transport: transport, discovery: MockDiscovery(), networkMonitor: MockNetworkMonitor()) }
        }
        func tailscalePairing(_ address: MacAddress, token: String, name: String) -> Pairing {
            Pairing(host: address.origin, token: token, deviceId: "d-\(name)", mac: name)
        }

        await runTest("PairingStore upgrades a legacy pairing to a stable id and saves other Macs next to it") {
            let storage = InMemoryPairingStorage()
            storage.data = Data(#"{"host":"http://100.101.102.103:47621","token":"tok_1234567890abcdef","deviceId":"dev-1","mac":"Studio Mac"}"#.utf8)
            let store = PairingStore(storage: storage, checkFreshInstall: false)
            let legacyId = try expectNotNil(store.defaultId, "Legacy pairing must load")
            try expectEqual(PairingStore(storage: storage, checkFreshInstall: false).defaultId, legacyId, "Upgraded id must be stable before any write")
            try expect(!legacyId.contains("dev-1"), "Id must not expose pairing details")

            let lanOnly = Pairing(host: "", token: "tok_nearby_1234567890", deviceId: "d2", mac: "Nearby Mac", lan: LanPairing(origins: [lan1.origin], pin: pinHexA))
            let secondId = try store.save(lanOnly)
            try expect(secondId != legacyId, "A different Mac gets its own id")
            try expectEqual(store.macs.map(\.id), [legacyId, secondId])
            try expect(store.defaultId == nil, "Several Macs require an explicit id")

            let reloaded = PairingStore(storage: storage, checkFreshInstall: false)
            try expectEqual(reloaded.macs.map(\.id), [legacyId, secondId])
            try expectEqual(reloaded.macs.map(\.pairing.mac), ["Studio Mac", "Nearby Mac"])
            try expectEqual(reloaded.pairing(legacyId)?.token, "tok_1234567890abcdef")

            let oldGeneration = store.generation(of: legacyId)
            let duplicate = tailscalePairing(tsMac, token: "tok_repaired_1234567890", name: "Studio Mac")
            try expect((try? store.save(duplicate)) == nil, "A duplicate must not replace a pairing")
            try expectEqual(store.generation(of: legacyId), oldGeneration)
            try expectEqual(store.pairing(legacyId)?.token, "tok_1234567890abcdef")

            // A failed Keychain write keeps every saved Mac.
            storage.updateStatus = errSecInteractionNotAllowed
            let before = storage.data
            var threw = false
            do {
                try store.save(tailscalePairing(tsMacB, token: "tok_laptop_1234567890", name: "Laptop"))
            } catch {
                threw = true
            }
            try expect(threw, "A failed save must throw")
            threw = false
            do {
                try store.remove(legacyId)
            } catch {
                threw = true
            }
            try expect(threw, "A failed removal must keep both pairings and report the error")
            try expectEqual(store.macs.map(\.id), [legacyId, secondId])
            try expectEqual(storage.data, before)
        }

        await runTest("Pairing a second Mac keeps the first, and each request goes to the Mac its profileId names") {
            let transport = MockTransport()
            transport.tailscaleSendHandler = { _, address, path, _, _ in
                if path == "/api/pair" { return HTTPResponse(status: 200, data: Data(pairReplies[address.origin]!.utf8)) }
                return HTTPResponse(status: 200, data: Data(#"{"ok":true}"#.utf8))
            }
            let storage = InMemoryPairingStorage()
            let store = PairingStore(storage: storage, checkFreshInstall: false)
            let macs = PairedMacs(store: store, makeRouter: multiMacRouter(transport))

            var ids: [String] = []
            for address in [tsMac, tsMacB] {
                let reply = try await macs.request([
                    "method": "POST", "path": "/api/pair", "origin": address.origin,
                    "body": ["code": "ABCD2345", "name": "iPhone"],
                ]) as? [String: Any]
                let body = try expectNotNil(reply?["body"] as? [String: Any], "Pair reply body")
                try expect(body["token"] == nil, "The token must never reach the page")
                ids.append(try expectNotNil(body["profileId"] as? String, "Pair reply must carry profileId"))
            }
            try expectEqual(macs.profiles, [["id": ids[0], "name": "Studio"], ["id": ids[1], "name": "Laptop"]])

            transport.resetCounts()
            _ = try await macs.request(["method": "GET", "path": "/api/inbox", "profileId": ids[0]])
            _ = try await macs.request(["method": "GET", "path": "/api/inbox", "profileId": ids[1]])
            try expectEqual(transport.callSnapshot().map(\.origin), [tsMac.origin, tsMacB.origin])

            let rejected: [[String: Any]] = [
                ["method": "GET", "path": "/api/inbox"],
                ["method": "POST", "path": "/api/pair", "origin": tsMac.origin, "body": ["code": "ABCD2345"]],
                ["method": "GET", "path": "/api/inbox", "profileId": "not-a-mac"],
                ["method": "GET", "path": "/api/inbox", "profileId": 7],
                ["method": "POST", "path": "/api/pair", "origin": tsMac.origin, "profileId": ids[0], "body": ["code": "ABCD2345"]],
            ]
            for fields in rejected {
                var threw = false
                do {
                    _ = try await macs.request(fields)
                } catch {
                    threw = true
                }
                try expect(threw, "Must fail closed: \(fields)")
            }
            try expectEqual(transport.callSnapshot().count, 2, "A rejected call must not reach any Mac")
            var connectionThrew = false
            do {
                _ = try macs.connection(["profileId": "not-a-mac"])
            } catch {
                connectionThrew = true
            }
            try expect(connectionThrew, "connection must fail closed on an unknown profileId")
            try expectEqual(try macs.connection(["profileId": ids[0]])["hasTailscale"] as? Bool, true)
        }

        await runTest("A removal or forget removes only that Mac, while a slow request to another Mac still finishes") {
            let transport = MockTransport()
            transport.tailscaleSendHandler = { _, address, path, _, _ in
                if address.origin == tsMac.origin {
                    try await Task.sleep(nanoseconds: 100_000_000)
                    return HTTPResponse(status: 200, data: Data(#"{"mac":"studio"}"#.utf8))
                }
                switch path {
                case "/api/unpair": return HTTPResponse(status: 200, data: Data())
                case "/api/hello": return HTTPResponse(status: 401, data: Data(#"{"error":"Not paired."}"#.utf8))
                default: return HTTPResponse(status: 401, data: Data(#"{"error":"Not paired.","removed":true}"#.utf8))
                }
            }
            let storage = InMemoryPairingStorage()
            let store = PairingStore(storage: storage, checkFreshInstall: false)
            let studio = try store.save(tailscalePairing(tsMac, token: "tok_studio_1234567890", name: "Studio"))
            let laptop = try store.save(tailscalePairing(tsMacB, token: "tok_laptop_1234567890", name: "Laptop"))
            let macs = PairedMacs(store: store, makeRouter: multiMacRouter(transport))

            let slow = Task { try await macs.request(["method": "GET", "path": "/api/events", "profileId": studio]) }
            try await Task.sleep(nanoseconds: 20_000_000)
            // A plain 401 may come from another copy of Grimoire on that Mac, so the pairing stays.
            let refused = try await macs.request(["method": "GET", "path": "/api/hello", "profileId": laptop]) as? [String: Any]
            try expectEqual(refused?["status"] as? Int, 401)
            try expectEqual(macs.profiles.map { $0["id"] }, [studio, laptop])
            let unauthorized = try await macs.request(["method": "GET", "path": "/api/inbox", "profileId": laptop]) as? [String: Any]
            try expectEqual(unauthorized?["status"] as? Int, 401)
            try expectEqual(macs.profiles.map { $0["id"] }, [studio])
            let slowReply = try await slow.value as? [String: Any]
            try expectEqual(slowReply?["status"] as? Int, 200, "The other Mac's request must not be invalidated")
            try expectEqual(PairingStore(storage: storage, checkFreshInstall: false).macs.map(\.id), [studio])

            var threw = false
            do {
                _ = try await macs.request(["method": "GET", "path": "/api/inbox", "profileId": laptop])
            } catch {
                threw = true
            }
            try expect(threw, "A removed Mac's id must fail closed")

            // Unpairing forgets the Mac here even when it refuses the phone.
            let refusing = MockTransport()
            refusing.tailscaleResponse = .success(HTTPResponse(status: 401, data: Data("{}".utf8)))
            let refusedStore = PairingStore(storage: InMemoryPairingStorage(), checkFreshInstall: false)
            _ = try refusedStore.save(tailscalePairing(tsMac, token: "tok_studio_1234567890", name: "Studio"))
            let refusedMacs = PairedMacs(store: refusedStore, makeRouter: multiMacRouter(refusing))
            _ = try await refusedMacs.request(["method": "GET", "path": "/api/hello"])
            try expectEqual(refusedMacs.profiles.count, 1)
            _ = try await refusedMacs.request(["method": "POST", "path": "/api/unpair"])
            try expect(refusedMacs.profiles.isEmpty, "Unpairing must clear the phone after a 401")

            // A successful unpair removes only that Mac too.
            let laptopAgain = try store.save(tailscalePairing(tsMacB, token: "tok_laptop_1234567890", name: "Laptop"))
            _ = try await macs.request(["method": "POST", "path": "/api/unpair", "profileId": laptopAgain])
            try expectEqual(macs.profiles.map { $0["id"] }, [studio])

            threw = false
            do {
                try macs.forget(["profileId": "not-a-mac"])
            } catch {
                threw = true
            }
            try expect(threw, "forget must fail closed on an unknown profileId")
            try macs.forget(["profileId": studio])
            try expect(macs.profiles.isEmpty, "Forgetting the last Mac leaves the phone unpaired")
            try expect(storage.data == nil, "Forgetting the last Mac clears the Keychain item")
        }

        // 5. Real TLS Pinning Integration Tests & Keep-Alive Performance Evidence
        if let certDir = ProcessInfo.processInfo.environment["GRIMOIRE_TEST_CERT_DIR"] {
            let p12A = "\(certDir)/certA.p12"
            let derA = try! Data(contentsOf: URL(fileURLWithPath: "\(certDir)/certA.der"))
            let pinRealA = CertPin(hex: CertPin.hexString(for: CertPin.sha256(der: derA)))!

            let p12B = "\(certDir)/certB.p12"
            let derB = try! Data(contentsOf: URL(fileURLWithPath: "\(certDir)/certB.der"))
            let pinRealB = CertPin(hex: CertPin.hexString(for: CertPin.sha256(der: derB)))!
            assert(pinRealA != pinRealB)

            await runTest("Real TLS: exact self-signed leaf pin succeeds without system CA & reuses keep-alive") {
                let server = try LocalTLSServer(p12Path: p12A, password: "test")
                defer { server.stop() }
                let session = PinnedLanSession(pin: pinRealA, expectedPort: Int(server.port), allowLoopbackForTesting: true)
                defer { session.invalidateAndCancel() }

                let healthURL = URL(string: "https://127.0.0.1:\(server.port)/api/health")!

                let t0 = ProcessInfo.processInfo.systemUptime
                let health = await session.healthCheck(url: healthURL, timeout: 3.0)
                let coldMs = (ProcessInfo.processInfo.systemUptime - t0) * 1000
                try expectEqual(health, .healthy, "Exact self-signed pin must pass TLS handshake")

                // 20 consecutive keep-alive requests on the same PinnedLanSession
                var warmLatenciesMs: [Double] = []
                for _ in 0..<20 {
                    let s = ProcessInfo.processInfo.systemUptime
                    let reply = try await session.send(method: "GET", url: healthURL, bodyData: nil, token: nil, timeout: 3.0)
                    warmLatenciesMs.append((ProcessInfo.processInfo.systemUptime - s) * 1000)
                    try expectEqual(reply.status, 200)
                }
                let sorted = warmLatenciesMs.sorted()
                let medianMs = sorted[sorted.count / 2]
                let p95Ms = sorted[Int(Double(sorted.count - 1) * 0.95)]
                try expectEqual(server.totalConnections, 1, "Keep-alive should reuse 1 TLS connection across 21 requests")
                print(String(format: "PERF  Pinned TLS cold handshake+health: %.2f ms | warm keep-alive median: %.2f ms, p95: %.2f ms (1 TCP+TLS conn for %d reqs)", coldMs, medianMs, p95Ms, server.totalRequests))
            }

            await runTest("Real TLS: mismatched leaf cert pin aborts handshake with ZERO HTTP bytes transmitted") {
                let server = try LocalTLSServer(p12Path: p12B, password: "test")
                defer { server.stop() }
                let session = PinnedLanSession(pin: pinRealA, expectedPort: Int(server.port), allowLoopbackForTesting: true)
                defer { session.invalidateAndCancel() }

                let pairURL = URL(string: "https://127.0.0.1:\(server.port)/api/pair")!
                var caughtError: TransportError?
                do {
                    _ = try await session.send(
                        method: "POST",
                        url: pairURL,
                        bodyData: Data(#"{"code":"SECRET99","name":"iPhone"}"#.utf8),
                        token: "Bearer-should-never-leave-device",
                        timeout: 3.0
                    )
                } catch let error as TransportError {
                    caughtError = error
                }
                try expectEqual(caughtError?.kind, .certificatePinMismatch, "Wrong leaf cert must trigger certificatePinMismatch")
                try expectEqual(server.totalReceivedHTTPBytes, 0, "ZERO HTTP bytes (credentials/codes) may be transmitted on pin mismatch")
            }

            await runTest("Real TLS: 302 redirect is never followed") {
                let server = try LocalTLSServer(p12Path: p12A, password: "test", respondRedirect: true)
                defer { server.stop() }
                let session = PinnedLanSession(pin: pinRealA, expectedPort: Int(server.port), allowLoopbackForTesting: true)
                defer { session.invalidateAndCancel() }

                let url = URL(string: "https://127.0.0.1:\(server.port)/api/hello")!
                let reply = try await session.send(method: "GET", url: url, bodyData: nil, token: nil, timeout: 3.0)
                try expectEqual(reply.status, 302, "Redirects must be returned directly as 3xx, never followed")
            }

            await runTest("Production trust verifier enforces RFC 1918 IPv4, HTTPS, port 47621, and exact pin") {
                guard let cert = SecCertificateCreateWithData(nil, derA as CFData) else {
                    throw TestFailure("SecCertificateCreateWithData failed")
                }
                var trust: SecTrust?
                let status = SecTrustCreateWithCertificates([cert] as CFArray, SecPolicyCreateBasicX509(), &trust)
                try expectEqual(status, errSecSuccess)
                let secTrust = try expectNotNil(trust, "SecTrust created")

                try expect(
                    PinnedLanSession.verifyServerTrust(secTrust, host: "192.168.1.42", port: 47621, protocolScheme: NSURLProtectionSpaceHTTPS, expectedPin: pinRealA),
                    "Private IPv4 + 47621 + HTTPS + matching pin must pass"
                )
                try expect(
                    !PinnedLanSession.verifyServerTrust(secTrust, host: "127.0.0.1", port: 47621, protocolScheme: NSURLProtectionSpaceHTTPS, expectedPin: pinRealA),
                    "Loopback must be rejected in production mode"
                )
                try expect(
                    !PinnedLanSession.verifyServerTrust(secTrust, host: "8.8.8.8", port: 47621, protocolScheme: NSURLProtectionSpaceHTTPS, expectedPin: pinRealA),
                    "Public IP must be rejected"
                )
                try expect(
                    !PinnedLanSession.verifyServerTrust(secTrust, host: "192.168.1.42", port: 443, protocolScheme: NSURLProtectionSpaceHTTPS, expectedPin: pinRealA),
                    "Wrong port must be rejected"
                )
                try expect(
                    !PinnedLanSession.verifyServerTrust(secTrust, host: "192.168.1.42", port: 47621, protocolScheme: NSURLProtectionSpaceHTTP, expectedPin: pinRealA),
                    "Plain HTTP must be rejected"
                )
                try expect(
                    !PinnedLanSession.verifyServerTrust(secTrust, host: "192.168.1.42", port: 47621, protocolScheme: NSURLProtectionSpaceHTTPS, expectedPin: pinRealB),
                    "Mismatched pin must be rejected"
                )
            }
        }

        print("\nSummary: \(passedTests) passed, \(failedTests.count) failed")
        if !failedTests.isEmpty {
            for failure in failedTests {
                fputs("  - \(failure)\n", stderr)
            }
            exit(1)
        }
    }
}

private func expectNotNil<T>(_ value: T?, _ message: String, file: StaticString = #file, line: UInt = #line) throws -> T {
    guard let value else {
        throw TestFailure("\(file):\(line): \(message)")
    }
    return value
}
