import Darwin
import dnssd
import Foundation

/// Resolves the paired Mac's Bonjour LAN advertisement to strict RFC 1918 IPv4 origins.
protocol LanDiscovering: Sendable {
    func discoverOrigins(pin: CertPin, timeout: TimeInterval) async -> [LanAddress]
}

/// Discovers `_grimoire._tcp.` instance `Grimoire-<first 16 lowercase hex of pin>` on `local.`
/// using DNS-SD and resolves only private RFC 1918 IPv4 addresses on port 47621.
struct BonjourLanDiscovery: LanDiscovering {
    static let serviceType = "_grimoire._tcp."
    static let domain = "local."

    func discoverOrigins(pin: CertPin, timeout: TimeInterval) async -> [LanAddress] {
        let instanceName = pin.bonjourInstanceName
        let clampedTimeout = max(0.2, min(timeout, 5.0))
        let session = ResolveSession(instanceName: instanceName, timeout: clampedTimeout)
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                session.start(continuation: continuation)
            }
        } onCancel: {
            session.cancel()
        }
    }

    /// Pure filter used by both live DNS-SD resolution and unit tests.
    static func filterResolvedIPv4(addresses: [String], port: UInt16) -> [LanAddress] {
        guard Int(port) == LanAddress.port else { return [] }
        var result: [LanAddress] = []
        var seen: Set<String> = []
        for ip in addresses {
            guard let address = LanAddress(privateIPv4: ip) else { continue }
            if seen.insert(address.origin).inserted {
                result.append(address)
            }
        }
        return result
    }

    static func ipv4String(from sockaddrPtr: UnsafePointer<sockaddr>) -> String? {
        guard sockaddrPtr.pointee.sa_family == sa_family_t(AF_INET) else { return nil }
        return sockaddrPtr.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { sinPtr in
            var addr = sinPtr.pointee.sin_addr
            var buffer = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
            guard inet_ntop(AF_INET, &addr, &buffer, socklen_t(buffer.count)) != nil else { return nil }
            return String(cString: buffer)
        }
    }
}

private final class ResolveSession: @unchecked Sendable {
    private let queue = DispatchQueue(label: "dev.talix.grimoire.lan-discovery")
    private let instanceName: String
    private let timeout: TimeInterval

    private var continuation: CheckedContinuation<[LanAddress], Never>?
    private var finished = false
    private var resolveRef: DNSServiceRef?
    private var addrRefs: [DNSServiceRef] = []
    private var startedTargets: Set<String> = []
    private var collected: [LanAddress] = []
    private var seenOrigins: Set<String> = []
    private var timer: DispatchSourceTimer?
    private var selfRetain: ResolveSession?

    init(instanceName: String, timeout: TimeInterval) {
        self.instanceName = instanceName
        self.timeout = timeout
    }

    func start(continuation: CheckedContinuation<[LanAddress], Never>) {
        queue.async { [self] in
            if finished {
                continuation.resume(returning: [])
                return
            }
            self.continuation = continuation
            self.selfRetain = self

            let timer = DispatchSource.makeTimerSource(queue: queue)
            timer.schedule(deadline: .now() + timeout)
            timer.setEventHandler { [weak self] in
                self?.finish()
            }
            self.timer = timer
            timer.resume()

            var sdRef: DNSServiceRef?
            let context = Unmanaged.passUnretained(self).toOpaque()
            let err = DNSServiceResolve(
                &sdRef,
                0,
                UInt32(kDNSServiceInterfaceIndexAny),
                instanceName,
                BonjourLanDiscovery.serviceType,
                BonjourLanDiscovery.domain,
                resolveCallback,
                context
            )
            guard err == kDNSServiceErr_NoError, let sdRef else {
                finish()
                return
            }
            if DNSServiceSetDispatchQueue(sdRef, queue) != kDNSServiceErr_NoError {
                DNSServiceRefDeallocate(sdRef)
                finish()
                return
            }
            self.resolveRef = sdRef
        }
    }

    func cancel() {
        queue.async { [self] in
            finish()
        }
    }

    fileprivate func handleResolve(
        flags: DNSServiceFlags,
        interfaceIndex: UInt32,
        errorCode: DNSServiceErrorType,
        hosttarget: UnsafePointer<CChar>?,
        portNetworkOrder: UInt16
    ) {
        guard !finished else { return }
        guard errorCode == kDNSServiceErr_NoError, let hosttarget else { return }
        let port = UInt16(bigEndian: portNetworkOrder)
        guard Int(port) == LanAddress.port else { return }
        let target = String(cString: hosttarget)
        guard !target.isEmpty else { return }

        let targetKey = "\(interfaceIndex):\(target.lowercased())"
        guard startedTargets.insert(targetKey).inserted else { return }

        var addrRef: DNSServiceRef?
        let context = Unmanaged.passUnretained(self).toOpaque()
        let err = DNSServiceGetAddrInfo(
            &addrRef,
            0,
            interfaceIndex,
            DNSServiceProtocol(kDNSServiceProtocol_IPv4),
            target,
            addrInfoCallback,
            context
        )
        guard err == kDNSServiceErr_NoError, let addrRef else { return }
        if DNSServiceSetDispatchQueue(addrRef, queue) != kDNSServiceErr_NoError {
            DNSServiceRefDeallocate(addrRef)
            return
        }
        addrRefs.append(addrRef)

        if (flags & DNSServiceFlags(kDNSServiceFlagsMoreComing)) == 0, let resolveRef {
            DNSServiceRefDeallocate(resolveRef)
            self.resolveRef = nil
        }
    }

    fileprivate func handleAddrInfo(
        flags: DNSServiceFlags,
        errorCode: DNSServiceErrorType,
        address: UnsafePointer<sockaddr>?
    ) {
        guard !finished else { return }
        guard errorCode == kDNSServiceErr_NoError,
              (flags & DNSServiceFlags(kDNSServiceFlagsAdd)) != 0,
              let address,
              let ip = BonjourLanDiscovery.ipv4String(from: address),
              let lanAddress = LanAddress(privateIPv4: ip)
        else { return }

        if seenOrigins.insert(lanAddress.origin).inserted {
            collected.append(lanAddress)
        }

        if (flags & DNSServiceFlags(kDNSServiceFlagsMoreComing)) == 0, !collected.isEmpty {
            finish()
        }
    }

    private func finish() {
        guard !finished else { return }
        finished = true
        timer?.cancel()
        timer = nil
        if let resolveRef {
            DNSServiceRefDeallocate(resolveRef)
            self.resolveRef = nil
        }
        for ref in addrRefs {
            DNSServiceRefDeallocate(ref)
        }
        addrRefs.removeAll()

        let result = collected
        let cont = continuation
        continuation = nil
        cont?.resume(returning: result)

        // Release self on the next turn of the serial queue after all DNSServiceRefs are deallocated.
        let retained = selfRetain
        selfRetain = nil
        queue.async {
            _ = retained
        }
    }
}

private let resolveCallback: DNSServiceResolveReply = {
    _, flags, interfaceIndex, errorCode, _, hosttarget, port, _, _, context in
    guard let context else { return }
    let session = Unmanaged<ResolveSession>.fromOpaque(context).takeUnretainedValue()
    session.handleResolve(
        flags: flags,
        interfaceIndex: interfaceIndex,
        errorCode: errorCode,
        hosttarget: hosttarget,
        portNetworkOrder: port
    )
}

private let addrInfoCallback: DNSServiceGetAddrInfoReply = {
    _, flags, _, errorCode, _, address, _, context in
    guard let context else { return }
    let session = Unmanaged<ResolveSession>.fromOpaque(context).takeUnretainedValue()
    session.handleAddrInfo(flags: flags, errorCode: errorCode, address: address)
}
