import Foundation
import Network

struct NetworkPathSnapshot: Equatable, Sendable {
    let isSatisfied: Bool
    let usesWifi: Bool
    let usesWired: Bool
    let usesCellular: Bool
    let usesOther: Bool
    let signature: String

    /// True only when the OS positively reports cellular without any Wi-Fi, wired, or other local interface.
    var isCellularOnly: Bool {
        isSatisfied && usesCellular && !usesWifi && !usesWired && !usesOther
    }

    var canTryLan: Bool {
        !isCellularOnly
    }

    static let unknown = NetworkPathSnapshot(
        isSatisfied: true,
        usesWifi: false,
        usesWired: false,
        usesCellular: false,
        usesOther: false,
        signature: "unknown"
    )
}

protocol NetworkMonitoring: AnyObject {
    var current: NetworkPathSnapshot { get }
    func start(onChange: @escaping @Sendable (NetworkPathSnapshot) -> Void)
    func stop()
}

final class LiveNetworkMonitor: NetworkMonitoring, @unchecked Sendable {
    private let monitor = NWPathMonitor()
    private let queue = DispatchQueue(label: "dev.talix.grimoire.network-monitor")
    private let lock = NSLock()
    private var snapshot: NetworkPathSnapshot = .unknown
    private var started = false

    var current: NetworkPathSnapshot {
        lock.lock()
        defer { lock.unlock() }
        return snapshot
    }

    func start(onChange: @escaping @Sendable (NetworkPathSnapshot) -> Void) {
        lock.lock()
        guard !started else {
            lock.unlock()
            return
        }
        started = true
        lock.unlock()

        monitor.pathUpdateHandler = { [weak self] path in
            guard let self else { return }
            let next = Self.snapshot(from: path)
            var changed = false
            self.lock.lock()
            if self.snapshot != next {
                self.snapshot = next
                changed = true
            }
            self.lock.unlock()
            if changed {
                onChange(next)
            }
        }
        monitor.start(queue: queue)
    }

    func stop() {
        lock.lock()
        let wasStarted = started
        started = false
        lock.unlock()
        if wasStarted {
            monitor.cancel()
        }
    }

    private static func snapshot(from path: NWPath) -> NetworkPathSnapshot {
        let interfaces = path.availableInterfaces
            .map { "\($0.name):\($0.type)" }
            .sorted()
            .joined(separator: ",")
        let gateways = path.gateways
            .map { String(describing: $0) }
            .sorted()
            .joined(separator: ",")
        let sig = "\(path.status)|\(interfaces)|\(gateways)"
        return NetworkPathSnapshot(
            isSatisfied: path.status == .satisfied,
            usesWifi: path.usesInterfaceType(.wifi),
            usesWired: path.usesInterfaceType(.wiredEthernet),
            usesCellular: path.usesInterfaceType(.cellular),
            usesOther: path.usesInterfaceType(.other),
            signature: sig
        )
    }
}

struct RouterTiming: Sendable {
    var healthTimeout: TimeInterval = 1.2
    var bonjourTimeout: TimeInterval = 1.2
    var lanCooldownSteps: [TimeInterval] = [5, 15, 30, 60]
    var bonjourMinInterval: TimeInterval = 10
    var postPreflightStaleAge: TimeInterval = 15

    static let `default` = RouterTiming()
}

struct ConnectionStatus: Equatable, Sendable {
    let mode: ConnectionMode
    let route: ConnectionRoute?
    let hasLan: Bool
    let hasTailscale: Bool

    var bridgeDictionary: [String: Any] {
        [
            "mode": mode.rawValue,
            "route": route?.rawValue ?? NSNull(),
            "hasLan": hasLan,
            "hasTailscale": hasTailscale,
        ]
    }
}

enum ResolvedTarget: Equatable, Sendable {
    case lan(LanAddress, CertPin)
    case tailscale(MacAddress)

    var route: ConnectionRoute {
        switch self {
        case .lan: return .lan
        case .tailscale: return .tailscale
        }
    }
}

struct PairDispatchResult: Sendable {
    let response: HTTPResponse
    let target: ResolvedTarget
}

/// Coordinates LAN-first routing, Tailscale fallback, automatic switch-back on return,
/// bounded reconnect cooldowns, Bonjour IP discovery, and strict no-POST-retry safety.
@MainActor
final class ConnectionRouter {
    private struct PreflightKey: Equatable {
        let generation: Int
        let mode: ConnectionMode
        let networkEpoch: UInt64
    }

    private struct LanProbeOutcome: Sendable {
        let origin: LanAddress?
        let sawPinMismatch: Bool
        let cancelled: Bool
    }

    private let transport: TransportClient
    private let discovery: LanDiscovering
    private let networkMonitor: NetworkMonitoring
    private let timing: RouterTiming
    private let now: () -> TimeInterval

    private(set) var activeRoute: ConnectionRoute?
    private(set) var activeLanOrigin: LanAddress?
    private var lastLanSuccessAt: TimeInterval = -.infinity
    private var consecutiveLanFailures = 0
    private var lanCooldownUntil: TimeInterval = -.infinity
    private var lastBonjourAt: TimeInterval = -.infinity
    private var needsPreflight = true
    private var networkEpoch: UInt64 = 0

    private var inFlightPreflight: (key: PreflightKey, task: Task<ResolvedTarget, Error>)?
    private var switchBackTask: Task<Void, Never>?

    /// Context used by background switch-back probes when Wi-Fi returns or foreground resumes.
    private var pairingProvider: (() -> (pairing: Pairing, generation: Int)?)?
    private var rememberLanOriginHandler: ((LanAddress, String) -> Void)?

    init(
        transport: TransportClient = LiveTransport(),
        discovery: LanDiscovering = BonjourLanDiscovery(),
        networkMonitor: NetworkMonitoring = LiveNetworkMonitor(),
        timing: RouterTiming = .default,
        now: @escaping () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }
    ) {
        self.transport = transport
        self.discovery = discovery
        self.networkMonitor = networkMonitor
        self.timing = timing
        self.now = now

        networkMonitor.start { [weak self] snapshot in
            Task { @MainActor [weak self] in
                self?.handleNetworkChange(snapshot)
            }
        }
    }

    func bind(
        pairingProvider: @escaping () -> (pairing: Pairing, generation: Int)?,
        rememberLanOrigin: @escaping (LanAddress, String) -> Void
    ) {
        self.pairingProvider = pairingProvider
        self.rememberLanOriginHandler = rememberLanOrigin
    }

    // MARK: Status & Lifecycle

    func status(for pairing: Pairing?) -> ConnectionStatus {
        guard let pairing else {
            return ConnectionStatus(mode: .auto, route: nil, hasLan: false, hasTailscale: false)
        }
        let route: ConnectionRoute?
        switch pairing.effectiveMode {
        case .auto:
            route = activeRoute
        case .lan:
            route = activeRoute == .lan ? .lan : nil
        case .tailscale:
            route = activeRoute == .tailscale ? .tailscale : nil
        }
        return ConnectionStatus(
            mode: pairing.effectiveMode,
            route: route,
            hasLan: pairing.hasLan,
            hasTailscale: pairing.hasTailscale
        )
    }

    func modeChanged(to mode: ConnectionMode, for pairing: Pairing, generation: Int) {
        inFlightPreflight = nil
        switch mode {
        case .tailscale:
            switchBackTask?.cancel()
            switchBackTask = nil
            if activeRoute == .lan {
                activeRoute = nil
                activeLanOrigin = nil
            }
            needsPreflight = false
        case .lan:
            clearLanCooldown()
            if activeRoute == .tailscale {
                activeRoute = nil
            }
            needsPreflight = activeRoute != .lan
            if activeRoute != .lan {
                triggerBackgroundLanProbe(pairing: pairing, generation: generation)
            }
        case .auto:
            clearLanCooldown()
            if activeRoute == .tailscale, pairing.hasLan, networkMonitor.current.canTryLan {
                triggerBackgroundLanProbe(pairing: pairing, generation: generation)
            } else if activeRoute == nil {
                needsPreflight = true
            }
        }
    }

    func didEnterForeground() {
        clearLanCooldown()
        needsPreflight = true
        guard let context = pairingProvider?() else { return }
        let pairing = context.pairing
        if pairing.hasLan, pairing.effectiveMode != .tailscale, networkMonitor.current.canTryLan {
            triggerBackgroundLanProbe(pairing: pairing, generation: context.generation)
        }
    }

    func didEnterBackground() {
        switchBackTask?.cancel()
        switchBackTask = nil
    }

    func reset(cancelInFlight: Bool = true) {
        inFlightPreflight?.task.cancel()
        inFlightPreflight = nil
        switchBackTask?.cancel()
        switchBackTask = nil
        activeRoute = nil
        activeLanOrigin = nil
        lastLanSuccessAt = -.infinity
        consecutiveLanFailures = 0
        lanCooldownUntil = -.infinity
        lastBonjourAt = -.infinity
        needsPreflight = true
        if cancelInFlight {
            transport.cancelAll()
        }
    }

    func recordPairingSucceeded(pairing: Pairing, target: ResolvedTarget) {
        inFlightPreflight?.task.cancel()
        inFlightPreflight = nil
        switchBackTask?.cancel()
        switchBackTask = nil
        consecutiveLanFailures = 0
        lanCooldownUntil = -.infinity
        lastBonjourAt = -.infinity
        needsPreflight = false
        switch target {
        case .lan(let origin, _):
            activeRoute = .lan
            activeLanOrigin = origin
            lastLanSuccessAt = now()
        case .tailscale:
            activeRoute = .tailscale
            activeLanOrigin = nil
        }
        transport.retainOnlyLanPin(pairing.lan?.certPin)
    }

    func discardUnusedCandidatePin(_ pin: CertPin, activePairingPin: CertPin?) {
        guard pin != activePairingPin else { return }
        transport.discardLanPin(pin)
    }

    // MARK: Pairing (POST /api/pair)

    /// Preflights route reachability without sending credentials or the pairing code,
    /// then dispatches POST /api/pair at most once on the chosen route.
    func pair(
        tailscale: MacAddress?,
        lan: LanPairing?,
        mode: ConnectionMode,
        path: String,
        bodyData: Data?
    ) async throws -> PairDispatchResult {
        guard APIPath.url(origin: "https://192.168.0.1:\(LanAddress.port)", path: path) != nil else {
            throw BridgeError("That isn't a Grimoire API path.")
        }

        let target = try await preflightForPair(tailscale: tailscale, lan: lan, mode: mode)
        // Dispatch POST /api/pair ONCE. Never retry a POST after dispatch.
        let response = try await dispatch(method: "POST", path: path, bodyData: bodyData, token: nil, target: target)
        return PairDispatchResult(response: response, target: target)
    }

    func revokePairing(target: ResolvedTarget, token: String) async {
        _ = try? await dispatch(method: "POST", path: "/api/unpair", bodyData: nil, token: token, target: target)
    }

    private func preflightForPair(
        tailscale: MacAddress?,
        lan: LanPairing?,
        mode: ConnectionMode
    ) async throws -> ResolvedTarget {
        switch mode {
        case .tailscale:
            guard let tailscale else {
                throw BridgeError("Tailscale-only mode requires a Tailscale address.")
            }
            guard transport.hasTailscaleTunnelRoute(to: tailscale) else {
                throw BridgeError("Connect Tailscale on this iPhone before pairing over Tailscale.")
            }
            return .tailscale(tailscale)

        case .lan:
            guard let lan, let pin = lan.certPin else {
                throw BridgeError("LAN-only mode requires local network pairing details.")
            }
            let outcome = await probeLan(
                savedOrigins: lan.addresses,
                pin: pin,
                allowBonjour: true,
                respectBonjourCooldown: false
            )
            if let working = outcome.origin {
                return .lan(working, pin)
            }
            throw lanFailureError(outcome: outcome, hasTailscaleFallback: false)

        case .auto:
            var lanOutcome: LanProbeOutcome?
            if let lan, let pin = lan.certPin, networkMonitor.current.canTryLan {
                // Probe QR-supplied LAN origins first in parallel (no credentials sent).
                let direct = await probeLan(
                    savedOrigins: lan.addresses,
                    pin: pin,
                    allowBonjour: false,
                    respectBonjourCooldown: false
                )
                if let working = direct.origin {
                    return .lan(working, pin)
                }
                lanOutcome = direct
            }

            if let tailscale, transport.hasTailscaleTunnelRoute(to: tailscale) {
                return .tailscale(tailscale)
            }

            // If Tailscale isn't available and direct QR LAN IPs didn't answer, try Bonjour once before failing.
            if let lan, let pin = lan.certPin, networkMonitor.current.canTryLan {
                let bonjourOutcome = await probeLanViaBonjourOnly(
                    excluding: Set(lan.addresses.map(\.origin)),
                    pin: pin,
                    respectCooldown: false
                )
                if let working = bonjourOutcome.origin {
                    return .lan(working, pin)
                }
                if bonjourOutcome.sawPinMismatch {
                    lanOutcome = bonjourOutcome
                }
            }

            if let lanOutcome {
                throw lanFailureError(outcome: lanOutcome, hasTailscaleFallback: tailscale != nil)
            }
            if tailscale != nil {
                throw BridgeError("Connect Tailscale on this iPhone or join your Mac's Wi-Fi network to pair.")
            }
            throw BridgeError("Pair with your Mac's local network QR code or Tailscale address.")
        }
    }

    // MARK: Authenticated Requests

    func send(
        method: String,
        path: String,
        bodyData: Data?,
        pairing: Pairing,
        generation: Int
    ) async throws -> HTTPResponse {
        guard APIPath.url(origin: "https://192.168.0.1:\(LanAddress.port)", path: path) != nil else {
            throw BridgeError("That isn't a Grimoire API path.")
        }
        if method == "POST" {
            return try await sendPost(path: path, bodyData: bodyData, pairing: pairing, generation: generation)
        }
        return try await sendGet(path: path, pairing: pairing, generation: generation)
    }

    /// Preflights route without credentials when needed, then dispatches POST exactly once.
    /// NEVER retries a POST after dispatch.
    private func sendPost(
        path: String,
        bodyData: Data?,
        pairing: Pairing,
        generation: Int
    ) async throws -> HTTPResponse {
        let target = try await resolveTarget(for: pairing, generation: generation, isPost: true)
        do {
            let response = try await dispatch(
                method: "POST",
                path: path,
                bodyData: bodyData,
                token: pairing.token,
                target: target
            )
            recordSuccess(on: target, pairing: pairing, generation: generation)
            return response
        } catch let error as TransportError {
            recordTransportFailure(error, target: target, pairing: pairing, generation: generation)
            throw BridgeError(error.message)
        }
    }

    /// Routes GET requests with preflight when route is unknown, and allows at most one
    /// failover retry on transport failure (never on HTTP status or explicit cancellation).
    private func sendGet(
        path: String,
        pairing: Pairing,
        generation: Int
    ) async throws -> HTTPResponse {
        let initialTarget = try await resolveTarget(for: pairing, generation: generation, isPost: false)
        do {
            let response = try await dispatch(
                method: "GET",
                path: path,
                bodyData: nil,
                token: pairing.token,
                target: initialTarget
            )
            recordSuccess(on: initialTarget, pairing: pairing, generation: generation)
            return response
        } catch let error as TransportError {
            guard error.isFailoverEligibleForGet else {
                if error.kind != .cancelled {
                    recordTransportFailure(error, target: initialTarget, pairing: pairing, generation: generation)
                }
                throw BridgeError(error.message)
            }

            guard let fallbackTarget = await resolveGetFailoverTarget(
                afterFailureOn: initialTarget,
                pairing: pairing,
                generation: generation
            ) else {
                recordTransportFailure(error, target: initialTarget, pairing: pairing, generation: generation)
                throw BridgeError(error.message)
            }

            do {
                let response = try await dispatch(
                    method: "GET",
                    path: path,
                    bodyData: nil,
                    token: pairing.token,
                    target: fallbackTarget
                )
                recordSuccess(on: fallbackTarget, pairing: pairing, generation: generation)
                return response
            } catch let fallbackError as TransportError {
                recordTransportFailure(fallbackError, target: fallbackTarget, pairing: pairing, generation: generation)
                throw BridgeError(fallbackError.message)
            }
        }
    }

    // MARK: Route Resolution & Single-Flight Preflight

    private func resolveTarget(
        for pairing: Pairing,
        generation: Int,
        isPost: Bool
    ) async throws -> ResolvedTarget {
        switch pairing.effectiveMode {
        case .tailscale:
            guard let ts = pairing.tailscaleAddress else {
                throw BridgeError("This pairing doesn't have a Tailscale address.")
            }
            guard transport.hasTailscaleTunnelRoute(to: ts) else {
                throw BridgeError("Connect Tailscale on this iPhone before reaching your Mac.")
            }
            return .tailscale(ts)

        case .lan:
            guard let lan = pairing.lan, let pin = lan.certPin else {
                throw BridgeError("This pairing doesn't have a local network address.")
            }
            if activeRoute == .lan, let activeOrigin = activeLanOrigin, !needsPreflight {
                if !isPost || (now() - lastLanSuccessAt) <= timing.postPreflightStaleAge {
                    return .lan(activeOrigin, pin)
                }
            }
            return try await singleFlightPreflight(pairing: pairing, generation: generation)

        case .auto:
            if !pairing.hasLan {
                guard let ts = pairing.tailscaleAddress else {
                    throw BridgeError("This phone isn't paired.")
                }
                guard transport.hasTailscaleTunnelRoute(to: ts) else {
                    throw BridgeError("Connect Tailscale on this iPhone before reaching your Mac.")
                }
                return .tailscale(ts)
            }

            if !pairing.hasTailscale {
                guard let lan = pairing.lan, let pin = lan.certPin else {
                    throw BridgeError("This phone isn't paired.")
                }
                if activeRoute == .lan, let activeOrigin = activeLanOrigin, !needsPreflight {
                    if !isPost || (now() - lastLanSuccessAt) <= timing.postPreflightStaleAge {
                        return .lan(activeOrigin, pin)
                    }
                }
                return try await singleFlightPreflight(pairing: pairing, generation: generation)
            }

            // Both LAN and Tailscale are available in auto mode.
            if activeRoute == .lan, let activeOrigin = activeLanOrigin, let pin = pairing.lan?.certPin, !needsPreflight {
                if !isPost || (now() - lastLanSuccessAt) <= timing.postPreflightStaleAge {
                    return .lan(activeOrigin, pin)
                }
            }

            if activeRoute == .tailscale, !needsPreflight, let ts = pairing.tailscaleAddress {
                if networkMonitor.current.canTryLan && !isLanInCooldown {
                    // Non-blocking background switch-back probe so Tailscale requests stay fast.
                    triggerBackgroundLanProbe(pairing: pairing, generation: generation)
                }
                if transport.hasTailscaleTunnelRoute(to: ts) {
                    return .tailscale(ts)
                }
            }

            return try await singleFlightPreflight(pairing: pairing, generation: generation)
        }
    }

    private func singleFlightPreflight(
        pairing: Pairing,
        generation: Int
    ) async throws -> ResolvedTarget {
        let key = PreflightKey(generation: generation, mode: pairing.effectiveMode, networkEpoch: networkEpoch)
        if let existing = inFlightPreflight, existing.key == key {
            return try await existing.task.value
        }

        let task = Task<ResolvedTarget, Error> { @MainActor [weak self] in
            guard let self else { throw BridgeError("The request was cancelled.") }
            return try await self.runPreflight(pairing: pairing, generation: generation)
        }
        inFlightPreflight = (key, task)
        defer {
            if inFlightPreflight?.key == key {
                inFlightPreflight = nil
            }
        }
        return try await task.value
    }

    private func runPreflight(pairing: Pairing, generation: Int) async throws -> ResolvedTarget {
        let mode = pairing.effectiveMode
        switch mode {
        case .tailscale:
            guard let ts = pairing.tailscaleAddress else {
                throw BridgeError("This pairing doesn't have a Tailscale address.")
            }
            guard transport.hasTailscaleTunnelRoute(to: ts) else {
                throw BridgeError("Connect Tailscale on this iPhone before reaching your Mac.")
            }
            return .tailscale(ts)

        case .lan:
            guard let lan = pairing.lan, let pin = lan.certPin else {
                throw BridgeError("This pairing doesn't have a local network address.")
            }
            let outcome = await probeLan(
                savedOrigins: prioritizedLanOrigins(for: lan),
                pin: pin,
                allowBonjour: true,
                respectBonjourCooldown: true
            )
            if let working = outcome.origin {
                applyVerifiedLanOrigin(working, pin: pin, generation: generation)
                return .lan(working, pin)
            }
            recordLanFailure()
            throw lanFailureError(outcome: outcome, hasTailscaleFallback: false)

        case .auto:
            let tailscale = pairing.tailscaleAddress
            let canUseTailscale = tailscale.map { transport.hasTailscaleTunnelRoute(to: $0) } ?? false

            if let lan = pairing.lan, let pin = lan.certPin {
                let tryLanNow = networkMonitor.current.canTryLan && (!isLanInCooldown || !canUseTailscale)
                if tryLanNow {
                    // Always probe saved LAN IPs first; allow Bonjour when saved IPs fail.
                    let outcome = await probeLan(
                        savedOrigins: prioritizedLanOrigins(for: lan),
                        pin: pin,
                        allowBonjour: true,
                        respectBonjourCooldown: true
                    )
                    if let working = outcome.origin {
                        applyVerifiedLanOrigin(working, pin: pin, generation: generation)
                        return .lan(working, pin)
                    }
                    recordLanFailure()
                    if let tailscale, canUseTailscale {
                        activeRoute = .tailscale
                        activeLanOrigin = nil
                        needsPreflight = false
                        return .tailscale(tailscale)
                    }
                    throw lanFailureError(outcome: outcome, hasTailscaleFallback: tailscale != nil)
                }
            }

            if let tailscale, canUseTailscale {
                activeRoute = .tailscale
                activeLanOrigin = nil
                needsPreflight = false
                return .tailscale(tailscale)
            }

            if let lan = pairing.lan, let pin = lan.certPin, networkMonitor.current.canTryLan {
                let outcome = await probeLan(
                    savedOrigins: prioritizedLanOrigins(for: lan),
                    pin: pin,
                    allowBonjour: true,
                    respectBonjourCooldown: true
                )
                if let working = outcome.origin {
                    applyVerifiedLanOrigin(working, pin: pin, generation: generation)
                    return .lan(working, pin)
                }
                recordLanFailure()
                throw lanFailureError(outcome: outcome, hasTailscaleFallback: tailscale != nil)
            }

            throw BridgeError("Couldn't reach your Mac over your local network or Tailscale.")
        }
    }

    private func resolveGetFailoverTarget(
        afterFailureOn failedTarget: ResolvedTarget,
        pairing: Pairing,
        generation: Int
    ) async -> ResolvedTarget? {
        switch failedTarget {
        case .lan(let failedOrigin, let pin):
            if activeLanOrigin == failedOrigin {
                activeLanOrigin = nil
            }
            if activeRoute == .lan {
                activeRoute = nil
            }

            // First try alternate saved LAN origins or Bonjour discovery (handles Mac DHCP IP change).
            if let lan = pairing.lan, networkMonitor.current.canTryLan {
                let alternates = prioritizedLanOrigins(for: lan).filter { $0 != failedOrigin }
                let outcome = await probeLan(
                    savedOrigins: alternates,
                    pin: pin,
                    allowBonjour: true,
                    respectBonjourCooldown: true,
                    excludingFromBonjour: Set([failedOrigin.origin] + alternates.map(\.origin))
                )
                if let working = outcome.origin {
                    applyVerifiedLanOrigin(working, pin: pin, generation: generation)
                    return .lan(working, pin)
                }
            }

            // Otherwise, in auto mode, fail over to Tailscale if connected.
            if pairing.effectiveMode == .auto,
               let ts = pairing.tailscaleAddress,
               transport.hasTailscaleTunnelRoute(to: ts) {
                recordLanFailure()
                activeRoute = .tailscale
                activeLanOrigin = nil
                needsPreflight = false
                return .tailscale(ts)
            }
            return nil

        case .tailscale:
            if activeRoute == .tailscale {
                activeRoute = nil
            }
            guard pairing.effectiveMode == .auto,
                  let lan = pairing.lan,
                  let pin = lan.certPin,
                  networkMonitor.current.canTryLan
            else { return nil }

            let outcome = await probeLan(
                savedOrigins: prioritizedLanOrigins(for: lan),
                pin: pin,
                allowBonjour: true,
                respectBonjourCooldown: true
            )
            if let working = outcome.origin {
                applyVerifiedLanOrigin(working, pin: pin, generation: generation)
                return .lan(working, pin)
            }
            return nil
        }
    }

    // MARK: LAN Probing & Bonjour Discovery

    private func prioritizedLanOrigins(for lan: LanPairing) -> [LanAddress] {
        var ordered: [LanAddress] = []
        var seen: Set<String> = []
        if let active = activeLanOrigin {
            ordered.append(active)
            seen.insert(active.origin)
        }
        for addr in lan.addresses where seen.insert(addr.origin).inserted {
            ordered.append(addr)
        }
        return ordered
    }

    private func probeLan(
        savedOrigins: [LanAddress],
        pin: CertPin,
        allowBonjour: Bool,
        respectBonjourCooldown: Bool,
        excludingFromBonjour: Set<String>? = nil
    ) async -> LanProbeOutcome {
        var sawPinMismatch = false
        if !savedOrigins.isEmpty {
            let direct = await raceHealthChecks(origins: savedOrigins, pin: pin)
            if direct.origin != nil || direct.cancelled {
                return direct
            }
            sawPinMismatch = direct.sawPinMismatch
        }

        guard allowBonjour else {
            return LanProbeOutcome(origin: nil, sawPinMismatch: sawPinMismatch, cancelled: false)
        }

        let excluded = excludingFromBonjour ?? Set(savedOrigins.map(\.origin))
        let bonjour = await probeLanViaBonjourOnly(
            excluding: excluded,
            pin: pin,
            respectCooldown: respectBonjourCooldown
        )
        return LanProbeOutcome(
            origin: bonjour.origin,
            sawPinMismatch: sawPinMismatch || bonjour.sawPinMismatch,
            cancelled: bonjour.cancelled
        )
    }

    private func probeLanViaBonjourOnly(
        excluding: Set<String>,
        pin: CertPin,
        respectCooldown: Bool
    ) async -> LanProbeOutcome {
        if respectCooldown && (now() - lastBonjourAt) < timing.bonjourMinInterval {
            return LanProbeOutcome(origin: nil, sawPinMismatch: false, cancelled: false)
        }
        lastBonjourAt = now()
        let discovered = await discovery.discoverOrigins(pin: pin, timeout: timing.bonjourTimeout)
        if Task.isCancelled {
            return LanProbeOutcome(origin: nil, sawPinMismatch: false, cancelled: true)
        }
        let fresh = discovered.filter { !excluding.contains($0.origin) }
        guard !fresh.isEmpty else {
            return LanProbeOutcome(origin: nil, sawPinMismatch: false, cancelled: false)
        }
        return await raceHealthChecks(origins: fresh, pin: pin)
    }

    /// Races unauthenticated pinned GET /api/health across candidate LAN origins.
    /// First healthy (200) origin wins immediately and cancels remaining probes.
    private func raceHealthChecks(origins: [LanAddress], pin: CertPin) async -> LanProbeOutcome {
        guard !origins.isEmpty else {
            return LanProbeOutcome(origin: nil, sawPinMismatch: false, cancelled: false)
        }
        let transport = self.transport
        let timeout = self.timing.healthTimeout

        return await withTaskGroup(of: (LanAddress, LanHealthResult).self) { group in
            for origin in origins {
                group.addTask {
                    let result = await transport.healthCheckLan(address: origin, pin: pin, timeout: timeout)
                    return (origin, result)
                }
            }

            var sawPinMismatch = false
            var sawCancelled = false
            while let (origin, result) = await group.next() {
                switch result {
                case .healthy:
                    group.cancelAll()
                    return LanProbeOutcome(origin: origin, sawPinMismatch: false, cancelled: false)
                case .pinMismatch:
                    sawPinMismatch = true
                case .cancelled:
                    sawCancelled = true
                case .unreachable:
                    break
                }
            }
            return LanProbeOutcome(origin: nil, sawPinMismatch: sawPinMismatch, cancelled: sawCancelled && !sawPinMismatch)
        }
    }

    // MARK: Background Switch-Back & Network Monitoring

    private func triggerBackgroundLanProbe(pairing: Pairing, generation: Int) {
        guard switchBackTask == nil,
              let lan = pairing.lan,
              let pin = lan.certPin,
              networkMonitor.current.canTryLan
        else { return }

        let origins = prioritizedLanOrigins(for: lan)
        switchBackTask = Task { @MainActor [weak self] in
            guard let self else { return }
            defer { self.switchBackTask = nil }

            let outcome = await self.probeLan(
                savedOrigins: origins,
                pin: pin,
                allowBonjour: true,
                respectBonjourCooldown: true
            )
            guard !Task.isCancelled else { return }
            guard let current = self.pairingProvider?(),
                  current.generation == generation,
                  current.pairing.effectiveMode != .tailscale,
                  current.pairing.lan?.pin == pin.hex
            else { return }

            if let working = outcome.origin {
                self.applyVerifiedLanOrigin(working, pin: pin, generation: generation)
            } else if !outcome.cancelled {
                self.recordLanFailure()
            }
        }
    }

    private func handleNetworkChange(_ snapshot: NetworkPathSnapshot) {
        networkEpoch &+= 1
        inFlightPreflight = nil
        clearLanCooldown()

        if !snapshot.canTryLan || !snapshot.isSatisfied {
            if activeRoute == .lan {
                activeRoute = nil
                activeLanOrigin = nil
            }
            needsPreflight = true
            return
        }

        // Local interface is available or changed (e.g. arrived home or switched Wi-Fi):
        // require preflight if currently on LAN (SSID may have changed), or probe LAN switch-back if on Tailscale.
        if activeRoute == .lan {
            needsPreflight = true
        }
        guard let context = pairingProvider?() else { return }
        let pairing = context.pairing
        if pairing.hasLan, pairing.effectiveMode != .tailscale, activeRoute != .lan {
            triggerBackgroundLanProbe(pairing: pairing, generation: context.generation)
        }
    }

    // MARK: State Helpers

    private func dispatch(
        method: String,
        path: String,
        bodyData: Data?,
        token: String?,
        target: ResolvedTarget
    ) async throws -> HTTPResponse {
        switch target {
        case .lan(let origin, let pin):
            return try await transport.sendLan(
                method: method,
                address: origin,
                pin: pin,
                path: path,
                bodyData: bodyData,
                token: token,
                timeout: nil
            )
        case .tailscale(let address):
            return try await transport.sendTailscale(
                method: method,
                address: address,
                path: path,
                bodyData: bodyData,
                token: token,
                timeout: nil
            )
        }
    }

    private func applyVerifiedLanOrigin(_ origin: LanAddress, pin: CertPin, generation: Int) {
        if let current = pairingProvider?(), current.generation != generation {
            return
        }
        consecutiveLanFailures = 0
        lanCooldownUntil = -.infinity
        activeRoute = .lan
        activeLanOrigin = origin
        lastLanSuccessAt = now()
        needsPreflight = false
        rememberLanOriginHandler?(origin, pin.hex)
    }

    private func recordSuccess(on target: ResolvedTarget, pairing: Pairing, generation: Int) {
        if let current = pairingProvider?(),
           current.generation != generation || current.pairing.effectiveMode != pairing.effectiveMode {
            return
        }
        // A long poll can finish after a newer probe has already verified the LAN.
        if target.route == .tailscale, activeRoute == .lan, pairing.effectiveMode == .auto { return }
        needsPreflight = false
        switch target {
        case .lan(let origin, let pin):
            consecutiveLanFailures = 0
            lanCooldownUntil = -.infinity
            activeRoute = .lan
            activeLanOrigin = origin
            lastLanSuccessAt = now()
            rememberLanOriginHandler?(origin, pin.hex)
        case .tailscale:
            activeRoute = .tailscale
            activeLanOrigin = nil
        }
    }

    private func recordTransportFailure(
        _ error: TransportError,
        target: ResolvedTarget,
        pairing: Pairing,
        generation: Int
    ) {
        if let current = pairingProvider?(), current.generation != generation {
            return
        }
        guard error.kind != .cancelled else { return }
        switch target {
        case .lan(let origin, _):
            if activeLanOrigin == origin {
                activeLanOrigin = nil
            }
            if activeRoute == .lan {
                activeRoute = nil
            }
            needsPreflight = true
            recordLanFailure()
        case .tailscale:
            if activeRoute == .tailscale {
                activeRoute = nil
            }
            needsPreflight = true
        }
    }

    private var isLanInCooldown: Bool {
        now() < lanCooldownUntil
    }

    private func recordLanFailure() {
        consecutiveLanFailures += 1
        let steps = timing.lanCooldownSteps
        guard !steps.isEmpty else { return }
        let idx = min(consecutiveLanFailures - 1, steps.count - 1)
        lanCooldownUntil = now() + steps[idx]
    }

    private func clearLanCooldown() {
        consecutiveLanFailures = 0
        lanCooldownUntil = -.infinity
        lastBonjourAt = -.infinity
    }

    private func lanFailureError(outcome: LanProbeOutcome, hasTailscaleFallback: Bool) -> BridgeError {
        if outcome.sawPinMismatch {
            return BridgeError("The Mac on your local network didn't match the expected security certificate. Scan a fresh pairing code if you reinstalled Grimoire on your Mac.")
        }
        if hasTailscaleFallback {
            return BridgeError("Couldn't reach your Mac on your local network or over Tailscale. Check that Grimoire is running on your Mac.")
        }
        return BridgeError("Couldn't reach your Mac on the local network. Check that both devices are on the same Wi-Fi and Grimoire is running.")
    }
}
