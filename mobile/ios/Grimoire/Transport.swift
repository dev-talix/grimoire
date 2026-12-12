import Foundation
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
    func discardLanPin(_ pin: CertPin)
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

    private let tailscaleSession: URLSession
    private let lock = NSLock()
    private var lanSessions: [CertPin: PinnedLanSession] = [:]

    init() {
        let config = URLSessionConfiguration.ephemeral
        config.httpCookieStorage = nil
        config.httpCookieAcceptPolicy = .never
        config.httpShouldSetCookies = false
        config.urlCache = nil
        config.urlCredentialStorage = nil
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        // An empty dictionary turns off the system proxy, so requests go straight over Tailscale.
        config.connectionProxyDictionary = [:]
        // /api/events holds a request open for up to 25 seconds.
        config.timeoutIntervalForRequest = 40
        config.timeoutIntervalForResource = 60
        config.waitsForConnectivity = false
        self.tailscaleSession = URLSession(configuration: config, delegate: NoRedirects(), delegateQueue: nil)
    }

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
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await tailscaleSession.data(for: request)
        } catch {
            throw Self.classifyTailscale(error)
        }
        guard let http = response as? HTTPURLResponse else {
            throw TransportError(kind: .invalidReply, route: .tailscale, message: "Your Mac sent an unexpected reply.")
        }
        guard data.count <= Self.maxReply else {
            throw TransportError(kind: .invalidReply, route: .tailscale, message: "Your Mac's reply was too large.")
        }
        return HTTPResponse(status: http.statusCode, data: data)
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

    func discardLanPin(_ pin: CertPin) {
        lock.lock()
        let removed = lanSessions.removeValue(forKey: pin)
        lock.unlock()
        removed?.invalidateAndCancel()
    }

    func cancelAll() {
        tailscaleSession.getAllTasks { tasks in tasks.forEach { $0.cancel() } }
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
        // Keep at most 2 concurrent pinned sessions (active pairing + candidate re-pair).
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

    private static func classifyTailscale(_ error: Error) -> TransportError {
        switch (error as? URLError)?.code {
        case .cancelled:
            return TransportError(kind: .cancelled, route: .tailscale, message: "The request was cancelled.")
        case .timedOut:
            return TransportError(
                kind: .timedOut,
                route: .tailscale,
                message: "Your Mac didn't answer in time. Check that Tailscale is connected on both devices."
            )
        case .cannotConnectToHost, .cannotFindHost, .networkConnectionLost, .notConnectedToInternet:
            return TransportError(
                kind: .unreachable,
                route: .tailscale,
                message: "Couldn't reach your Mac. Check that Tailscale is connected on both devices and Grimoire is running on the Mac."
            )
        default:
            return TransportError(kind: .unreachable, route: .tailscale, message: error.localizedDescription)
        }
    }
}

private final class NoRedirects: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        completionHandler(nil)
    }
}
