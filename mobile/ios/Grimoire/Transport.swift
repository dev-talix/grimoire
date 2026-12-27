import Foundation
import Network
import Security

enum TransportFailureKind: Equatable, Sendable {
    case cancelled
    case noTailscaleTunnel
    case certificatePinMismatch
    case timedOut
    case unreachable
    case invalidReply
    case invalidBody
}

struct TransportError: LocalizedError, Equatable, Sendable {
    let kind: TransportFailureKind
    let route: ConnectionRoute
    let message: String

    var errorDescription: String? { message }

    /// True when the request failed before an authoritative HTTP reply and a GET may safely fail over.
    var isFailoverEligibleForGet: Bool {
        switch kind {
        case .noTailscaleTunnel, .certificatePinMismatch, .timedOut, .unreachable:
            return true
        case .cancelled, .invalidReply, .invalidBody:
            return false
        }
    }
}

struct HTTPResponse: Sendable {
    let status: Int
    let data: Data

    func parsedJSON() -> Any {
        guard !data.isEmpty else { return NSNull() }
        return (try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])) ?? NSNull()
    }

    /// The Mac says it removed this phone. Any other 401 may come from another copy of Grimoire on it.
    var saysRemoved: Bool {
        status == 401 && (parsedJSON() as? [String: Any])?["removed"] as? Bool == true
    }
}

enum LanHealthResult: Equatable, Sendable {
    case healthy
    case pinMismatch
    case unreachable
    case cancelled
}

protocol TransportClient: Sendable {
    func hasTailscaleTunnelRoute(to address: MacAddress) -> Bool
    func sendTailscale(
        method: String,
        address: MacAddress,
        path: String,
        bodyData: Data?,
        token: String?,
        timeout: TimeInterval?
    ) async throws -> HTTPResponse
    func sendLan(
        method: String,
        address: LanAddress,
        pin: CertPin,
        path: String,
        bodyData: Data?,
        token: String?,
        timeout: TimeInterval?
    ) async throws -> HTTPResponse
    func healthCheckLan(address: LanAddress, pin: CertPin, timeout: TimeInterval) async -> LanHealthResult
    func retainOnlyLanPin(_ pin: CertPin?)
    func cancelAll()
}

/// Validates and serializes an optional JSON object request body once before routing.
enum RequestBodyEncoder {
    static func encode(_ body: [String: Any]?) throws -> Data? {
        guard let body else { return nil }
        guard JSONSerialization.isValidJSONObject(body) else {
            throw BridgeError("The request body isn't valid JSON.")
        }
        return try JSONSerialization.data(withJSONObject: body, options: .withoutEscapingSlashes)
    }
}

/// Ephemeral, pinned HTTPS URLSession bound to a single Mac's exact DER leaf certificate SHA-256.
/// No cookies, cache, proxies, redirects, or system CA fallback.
final class PinnedLanSession: @unchecked Sendable {
    static let maxReply = 16 * 1024 * 1024

    let pin: CertPin
    private let delegate: PinnedLanDelegate
    private let session: URLSession

    init(
        pin: CertPin,
        expectedPort: Int = LanAddress.port,
        allowLoopbackForTesting: Bool = false
    ) {
        self.pin = pin
        let config = URLSessionConfiguration.ephemeral
        config.httpCookieStorage = nil
        config.httpCookieAcceptPolicy = .never
        config.httpShouldSetCookies = false
        config.urlCache = nil
        config.urlCredentialStorage = nil
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        // Empty dictionary disables system proxies so local traffic never leaves the LAN.
        config.connectionProxyDictionary = [:]
        config.tlsMinimumSupportedProtocolVersion = .TLSv12
        // /api/events holds a request open for up to 25 seconds.
        config.timeoutIntervalForRequest = 40
        config.timeoutIntervalForResource = 60
        config.waitsForConnectivity = false

        let delegate = PinnedLanDelegate(
            pin: pin,
            expectedPort: expectedPort,
            allowLoopbackForTesting: allowLoopbackForTesting
        )
        self.delegate = delegate
        self.session = URLSession(configuration: config, delegate: delegate, delegateQueue: nil)
    }

    func send(
        method: String,
        url: URL,
        bodyData: Data?,
        token: String?,
        timeout: TimeInterval? = nil
    ) async throws -> HTTPResponse {
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.httpShouldHandleCookies = false
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        if let timeout {
            request.timeoutInterval = timeout
        }
        if let token {
            request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        }
        if let bodyData {
            request.httpBody = bodyData
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }

        let tokenBefore = delegate.pinMismatchGeneration()
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            if delegate.hadPinMismatch(since: tokenBefore) {
                throw TransportError(
                    kind: .certificatePinMismatch,
                    route: .lan,
                    message: "The device at \(url.host ?? "that local address") did not match your paired Mac's security certificate."
                )
            }
            throw Self.classify(error)
        }
        guard let http = response as? HTTPURLResponse else {
            throw TransportError(kind: .invalidReply, route: .lan, message: "Your Mac sent an unexpected reply.")
        }
        guard data.count <= Self.maxReply else {
            throw TransportError(kind: .invalidReply, route: .lan, message: "Your Mac's reply was too large.")
        }
        return HTTPResponse(status: http.statusCode, data: data)
    }

    func healthCheck(url: URL, timeout: TimeInterval) async -> LanHealthResult {
        do {
            let reply = try await send(method: "GET", url: url, bodyData: nil, token: nil, timeout: timeout)
            return reply.status == 200 ? .healthy : .unreachable
        } catch let error as TransportError {
            switch error.kind {
            case .certificatePinMismatch: return .pinMismatch
            case .cancelled: return .cancelled
            default: return .unreachable
            }
        } catch {
            return .unreachable
        }
    }

    func cancelAllTasks() {
        session.getAllTasks { tasks in tasks.forEach { $0.cancel() } }
    }

    func invalidateAndCancel() {
        session.invalidateAndCancel()
    }

    /// Verifies server trust against exact leaf DER SHA-256 pin without any system CA fallback.
    static func verifyServerTrust(
        _ trust: SecTrust,
        host: String,
        port: Int,
        protocolScheme: String?,
        expectedPin: CertPin,
        expectedPort: Int = LanAddress.port,
        allowLoopbackForTesting: Bool = false
    ) -> Bool {
        guard protocolScheme == NSURLProtectionSpaceHTTPS, port == expectedPort else { return false }
        let hostAllowed = LanAddress.isPrivateIPv4(host) || (allowLoopbackForTesting && host == "127.0.0.1")
        guard hostAllowed else { return false }
        guard let chain = SecTrustCopyCertificateChain(trust) as? [SecCertificate],
              let leaf = chain.first
        else { return false }
        let der = SecCertificateCopyData(leaf) as Data
        return verifyLeafCertificateDER(der, against: expectedPin)
    }

    static func verifyLeafCertificateDER(_ der: Data, against expectedPin: CertPin) -> Bool {
        guard !der.isEmpty else { return false }
        return expectedPin.matches(derCertificate: der)
    }

    private static func classify(_ error: Error) -> TransportError {
        switch (error as? URLError)?.code {
        case .cancelled:
            return TransportError(kind: .cancelled, route: .lan, message: "The request was cancelled.")
        case .timedOut:
            return TransportError(
                kind: .timedOut,
                route: .lan,
                message: "Your Mac didn't answer over the local network in time."
            )
        case .serverCertificateUntrusted, .serverCertificateHasUnknownRoot, .serverCertificateHasBadDate,
             .serverCertificateNotYetValid, .clientCertificateRejected, .secureConnectionFailed:
            return TransportError(
                kind: .unreachable,
                route: .lan,
                message: "Couldn't establish a verified encrypted local connection to your Mac."
            )
        case .cannotConnectToHost, .cannotFindHost, .networkConnectionLost, .notConnectedToInternet:
            return TransportError(
                kind: .unreachable,
                route: .lan,
                message: "Couldn't reach your Mac on the local network. Check that both devices are on the same Wi-Fi and Grimoire is running."
            )
        default:
            return TransportError(kind: .unreachable, route: .lan, message: error.localizedDescription)
        }
    }
}

private final class PinnedLanDelegate: NSObject, URLSessionDelegate, URLSessionTaskDelegate {
    private let pin: CertPin
    private let expectedPort: Int
    private let allowLoopbackForTesting: Bool
    private let lock = NSLock()
    private var mismatchCount: UInt64 = 0

    init(pin: CertPin, expectedPort: Int, allowLoopbackForTesting: Bool) {
        self.pin = pin
        self.expectedPort = expectedPort
        self.allowLoopbackForTesting = allowLoopbackForTesting
    }

    func pinMismatchGeneration() -> UInt64 {
        lock.lock()
        defer { lock.unlock() }
        return mismatchCount
    }

    func hadPinMismatch(since generation: UInt64) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return mismatchCount != generation
    }

    private func recordPinMismatch() {
        lock.lock()
        mismatchCount &+= 1
        lock.unlock()
    }

    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        completionHandler(nil)
    }

    func urlSession(
        _ session: URLSession,
        didReceive challenge: URLAuthenticationChallenge,
        completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void
    ) {
        handleChallenge(challenge, completionHandler: completionHandler)
    }

    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        didReceive challenge: URLAuthenticationChallenge,
        completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void
    ) {
        handleChallenge(challenge, completionHandler: completionHandler)
    }

    private func handleChallenge(
        _ challenge: URLAuthenticationChallenge,
        completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void
    ) {
        let space = challenge.protectionSpace
        guard space.authenticationMethod == NSURLAuthenticationMethodServerTrust,
              let trust = space.serverTrust
        else {
            // Never fall back to system trust or default auth handling.
            completionHandler(.cancelAuthenticationChallenge, nil)
            return
        }

        if PinnedLanSession.verifyServerTrust(
            trust,
            host: space.host,
            port: space.port,
            protocolScheme: space.protocol,
            expectedPin: pin,
            expectedPort: expectedPort,
            allowLoopbackForTesting: allowLoopbackForTesting
        ) {
            completionHandler(.useCredential, URLCredential(trust: trust))
        } else {
            recordPinMismatch()
            completionHandler(.cancelAuthenticationChallenge, nil)
        }
    }
}

/// Live HTTP/HTTPS transport to the paired Mac: no cookies, cache, proxies, stored credentials,
/// or redirects. Keeps separate Tailscale and pinned-LAN sessions.
final class LiveTransport: TransportClient, @unchecked Sendable {
    private static let maxReply = 16 * 1024 * 1024

    private let tailscale = TailscaleHTTP(maxReply: LiveTransport.maxReply)
    private let lock = NSLock()
    private var lanSessions: [CertPin: PinnedLanSession] = [:]

    func hasTailscaleTunnelRoute(to address: MacAddress) -> Bool {
        guard let url = address.url(path: "/api/health") else { return false }
        return MacAddress.hasTunnelRoute(to: url)
    }

    func sendTailscale(
        method: String,
        address: MacAddress,
        path: String,
        bodyData: Data?,
        token: String?,
        timeout: TimeInterval? = nil
    ) async throws -> HTTPResponse {
        guard let url = address.url(path: path) else {
            throw BridgeError("That isn't a Grimoire API path.")
        }
        guard MacAddress.hasTunnelRoute(to: url) else {
            throw TransportError(
                kind: .noTailscaleTunnel,
                route: .tailscale,
                message: "Connect Tailscale on this iPhone before reaching your Mac."
            )
        }
        // /api/events holds a request open for up to 25 seconds.
        return try await tailscale.send(method: method, url: url, bodyData: bodyData, token: token, timeout: timeout ?? 40)
    }

    func sendLan(
        method: String,
        address: LanAddress,
        pin: CertPin,
        path: String,
        bodyData: Data?,
        token: String?,
        timeout: TimeInterval? = nil
    ) async throws -> HTTPResponse {
        guard let url = address.url(path: path) else {
            throw BridgeError("That isn't a Grimoire API path.")
        }
        let session = lanSession(for: pin)
        return try await session.send(method: method, url: url, bodyData: bodyData, token: token, timeout: timeout)
    }

    func healthCheckLan(address: LanAddress, pin: CertPin, timeout: TimeInterval) async -> LanHealthResult {
        guard let url = address.url(path: "/api/health") else { return .unreachable }
        let session = lanSession(for: pin)
        return await session.healthCheck(url: url, timeout: timeout)
    }

    func retainOnlyLanPin(_ pin: CertPin?) {
        var toInvalidate: [PinnedLanSession] = []
        lock.lock()
        for (key, session) in lanSessions where key != pin {
            toInvalidate.append(session)
            lanSessions.removeValue(forKey: key)
        }
        lock.unlock()
        toInvalidate.forEach { $0.invalidateAndCancel() }
    }

    func cancelAll() {
        tailscale.cancelAll()
        var toInvalidate: [PinnedLanSession] = []
        lock.lock()
        toInvalidate = Array(lanSessions.values)
        lanSessions.removeAll()
        lock.unlock()
        toInvalidate.forEach { $0.invalidateAndCancel() }
    }

    private func lanSession(for pin: CertPin) -> PinnedLanSession {
        var evicted: [PinnedLanSession] = []
        lock.lock()
        if let existing = lanSessions[pin] {
            lock.unlock()
            return existing
        }
        // Each Mac has its own transport, so this keeps at most 2 pinned sessions for one Mac.
        if lanSessions.count >= 2 {
            for (key, session) in lanSessions {
                evicted.append(session)
                lanSessions.removeValue(forKey: key)
            }
        }
        let created = PinnedLanSession(pin: pin)
        lanSessions[pin] = created
        lock.unlock()
        evicted.forEach { $0.invalidateAndCancel() }
        return created
    }

}

/// One HTTP/1.1 request per connection over Network.framework, for the Tailscale route.
/// App Transport Security blocks cleartext URLSession loads to Tailscale's 100.64.0.0/10 addresses;
/// the WireGuard tunnel encrypts this traffic, and ATS doesn't apply to Network.framework.
/// The Mac answers with a Content-Length body and closes, so no chunking or keep-alive is needed.
final class TailscaleHTTP: @unchecked Sendable {
    private let maxReply: Int
    private let queue = DispatchQueue(label: "dev.talix.grimoire.tailscale-http")
    private let lock = NSLock()
    private var live: [ObjectIdentifier: NWConnection] = [:]

    init(maxReply: Int) {
        self.maxReply = maxReply
    }

    func send(method: String, url: URL, bodyData: Data?, token: String?, timeout: TimeInterval) async throws -> HTTPResponse {
        guard let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              url.scheme == "http",
              let host = parts.host?.trimmingCharacters(in: CharacterSet(charactersIn: "[]")),
              let portNumber = parts.port, let port = NWEndpoint.Port(rawValue: UInt16(portNumber))
        else {
            throw BridgeError("That isn't a Grimoire API path.")
        }
        let target = parts.percentEncodedPath + (parts.percentEncodedQuery.map { "?" + $0 } ?? "")
        let authority = host.contains(":") ? "[\(host)]:\(portNumber)" : "\(host):\(portNumber)"
        var head = "\(method) \(target) HTTP/1.1\r\nHost: \(authority)\r\nAccept: application/json\r\nConnection: close\r\n"
        if let token {
            head += "Authorization: Bearer \(token)\r\n"
        }
        if let bodyData {
            head += "Content-Type: application/json\r\nContent-Length: \(bodyData.count)\r\n"
        } else if method != "GET" {
            head += "Content-Length: 0\r\n"
        }
        var request = Data((head + "\r\n").utf8)
        if let bodyData { request.append(bodyData) }

        let params = NWParameters.tcp
        params.preferNoProxies = true
        let connection = NWConnection(host: NWEndpoint.Host(host), port: port, using: params)
        let exchange = Exchange(connection: connection, maxReply: maxReply)
        register(connection)
        defer { unregister(connection) }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                exchange.start(request: request, timeout: timeout, queue: queue, continuation: continuation)
            }
        } onCancel: {
            exchange.finish(.failure(Self.error(.cancelled)))
        }
    }

    func cancelAll() {
        lock.lock()
        let connections = Array(live.values)
        lock.unlock()
        connections.forEach { $0.cancel() }
    }

    private func register(_ connection: NWConnection) {
        lock.lock()
        live[ObjectIdentifier(connection)] = connection
        lock.unlock()
    }

    private func unregister(_ connection: NWConnection) {
        lock.lock()
        live.removeValue(forKey: ObjectIdentifier(connection))
        lock.unlock()
    }

    static func error(_ kind: TransportFailureKind) -> TransportError {
        let message: String
        switch kind {
        case .cancelled:
            message = "The request was cancelled."
        case .timedOut:
            message = "Your Mac didn't answer in time. Check that Tailscale is connected on both devices."
        case .invalidReply, .invalidBody:
            message = "Your Mac sent an unexpected reply."
        case .unreachable, .noTailscaleTunnel, .certificatePinMismatch:
            message = "Couldn't reach your Mac. Check that Tailscale is connected on both devices and Grimoire is running on the Mac."
        }
        return TransportError(kind: kind, route: .tailscale, message: message)
    }

    static func error(_ nwError: NWError) -> TransportError {
        if case .posix(let code) = nwError {
            if code == .ECANCELED { return error(.cancelled) }
            if code == .ETIMEDOUT { return error(.timedOut) }
        }
        return error(.unreachable)
    }

    /// Parses a complete reply. Returns nil until the head and the full Content-Length body arrived.
    static func parse(_ buffer: Data, closed: Bool) throws -> HTTPResponse? {
        guard let split = buffer.range(of: Data("\r\n\r\n".utf8)) else {
            if closed { throw error(.invalidReply) }
            return nil
        }
        let lines = String(decoding: buffer[..<split.lowerBound], as: UTF8.self).components(separatedBy: "\r\n")
        let status = lines[0].split(separator: " ", maxSplits: 2)
        guard status.count >= 2, status[0].hasPrefix("HTTP/1."), let code = Int(status[1]), (100...599).contains(code) else {
            throw error(.invalidReply)
        }
        var length: Int?
        for line in lines.dropFirst() {
            guard let colon = line.firstIndex(of: ":") else { continue }
            let name = line[..<colon].trimmingCharacters(in: .whitespaces).lowercased()
            let value = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
            if name == "transfer-encoding" { throw error(.invalidReply) }
            if name == "content-length" {
                guard let parsed = Int(value), parsed >= 0 else { throw error(.invalidReply) }
                length = parsed
            }
        }
        let body = buffer[split.upperBound...]
        if let length {
            if body.count >= length { return HTTPResponse(status: code, data: Data(body.prefix(length))) }
            if closed { throw error(.invalidReply) }
            return nil
        }
        return closed ? HTTPResponse(status: code, data: Data(body)) : nil
    }

    /// One request's connection state. Every path ends in finish, which resumes exactly once.
    private final class Exchange: @unchecked Sendable {
        private let connection: NWConnection
        private let maxReply: Int
        private let lock = NSLock()
        private var continuation: CheckedContinuation<HTTPResponse, Error>?
        private var done = false
        private var buffer = Data()

        init(connection: NWConnection, maxReply: Int) {
            self.connection = connection
            self.maxReply = maxReply
        }

        func start(request: Data, timeout: TimeInterval, queue: DispatchQueue, continuation: CheckedContinuation<HTTPResponse, Error>) {
            lock.lock()
            if done {
                lock.unlock()
                continuation.resume(throwing: TailscaleHTTP.error(.cancelled))
                return
            }
            self.continuation = continuation
            lock.unlock()
            connection.stateUpdateHandler = { [weak self] state in
                guard let self else { return }
                switch state {
                case .ready:
                    self.connection.send(content: request, completion: .contentProcessed { error in
                        if let error { self.finish(.failure(TailscaleHTTP.error(error))) } else { self.receive() }
                    })
                case .waiting(let error), .failed(let error):
                    self.finish(.failure(TailscaleHTTP.error(error)))
                case .cancelled:
                    self.finish(.failure(TailscaleHTTP.error(.cancelled)))
                default:
                    break
                }
            }
            queue.asyncAfter(deadline: .now() + timeout) { [weak self] in
                self?.finish(.failure(TailscaleHTTP.error(.timedOut)))
            }
            connection.start(queue: queue)
        }

        private func receive() {
            connection.receive(minimumIncompleteLength: 1, maximumLength: 64 * 1024) { [weak self] data, _, isComplete, error in
                guard let self else { return }
                if let data { self.buffer.append(data) }
                if self.buffer.count > self.maxReply + 64 * 1024 {
                    return self.finish(.failure(TransportError(kind: .invalidReply, route: .tailscale, message: "Your Mac's reply was too large.")))
                }
                do {
                    if let reply = try TailscaleHTTP.parse(self.buffer, closed: isComplete || error != nil) {
                        return self.finish(.success(reply))
                    }
                } catch {
                    return self.finish(.failure(error))
                }
                if let error { return self.finish(.failure(TailscaleHTTP.error(error))) }
                self.receive()
            }
        }

        func finish(_ result: Result<HTTPResponse, Error>) {
            lock.lock()
            guard !done else {
                lock.unlock()
                return
            }
            done = true
            let continuation = self.continuation
            self.continuation = nil
            lock.unlock()
            connection.stateUpdateHandler = nil
            connection.cancel()
            continuation?.resume(with: result)
        }
    }
}
