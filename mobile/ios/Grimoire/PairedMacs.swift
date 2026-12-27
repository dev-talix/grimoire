import Foundation

/// The bridge's Mac actions. Each paired Mac has its own router, so requests to different Macs run
/// side by side and a removal, unpair, or forget only touches the Mac it came from. Calls without a
/// `profileId` work only with a single pairing. An unknown `profileId` fails.
@MainActor
final class PairedMacs {
    private let store: PairingStore
    private let makeRouter: @MainActor () -> ConnectionRouter
    private var routers: [String: ConnectionRouter] = [:]

    convenience init() {
        self.init(store: PairingStore(), makeRouter: { ConnectionRouter() })
    }

    init(store: PairingStore, makeRouter: @escaping @MainActor () -> ConnectionRouter) {
        self.store = store
        self.makeRouter = makeRouter
    }

    /// `[{ id, name }]`, oldest first. No addresses or tokens.
    var profiles: [[String: String]] {
        store.macs.map { ["id": $0.id, "name": $0.pairing.mac] }
    }

    func willEnterForeground() {
        routers.values.forEach { $0.didEnterForeground() }
    }

    func didEnterBackground() {
        routers.values.forEach { $0.didEnterBackground() }
    }

    func forget(_ fields: [String: Any]) throws {
        guard let id = try profileId(fields) else { return }
        try remove(id)
    }

    // MARK: Connection status & mode

    func connection(_ fields: [String: Any]) throws -> [String: Any] {
        let id = try profileId(fields)
        let rawMode = fields["mode"]
        if !(rawMode == nil || rawMode is NSNull) {
            guard let text = rawMode as? String, let newMode = ConnectionMode(rawValue: text) else {
                throw BridgeError("mode must be auto, lan, or tailscale.")
            }
            guard let id, let generation = store.generation(of: id) else { throw BridgeError("This phone isn't paired.") }
            let updated = try store.updateMode(newMode, for: id)
            let router = router(for: id)
            router.modeChanged(to: newMode, for: updated, generation: generation)
            return router.status(for: updated).bridgeDictionary
        }
        guard let id, let pairing = store.pairing(id) else {
            return ConnectionStatus(mode: .auto, route: nil, hasLan: false, hasTailscale: false).bridgeDictionary
        }
        return router(for: id).status(for: pairing).bridgeDictionary
    }

    // MARK: Requests

    func request(_ fields: [String: Any]) async throws -> Any {
        guard let method = fields["method"] as? String, method == "GET" || method == "POST" else {
            throw BridgeError("method must be GET or POST.")
        }
        guard let path = fields["path"] as? String else { throw BridgeError("path is missing.") }
        var body: [String: Any]?
        switch fields["body"] {
        case nil, is NSNull: break
        case let object as [String: Any]: body = object
        default: throw BridgeError("body must be an object.")
        }
        if method == "GET", body != nil { throw BridgeError("A GET request can't have a body.") }
        let route = path.split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? path
        let origin = fields["origin"]
        let hasOrigin = !(origin == nil || origin is NSNull)
        let lanField = fields["lan"]
        let hasLan = !(lanField == nil || lanField is NSNull)
        let modeField = fields["mode"]
        let hasMode = !(modeField == nil || modeField is NSNull)

        if method == "POST", route == "/api/pair" {
            guard fields["profileId"] == nil || fields["profileId"] is NSNull else {
                throw BridgeError("profileId isn't allowed when pairing.")
            }
            let tailscale: MacAddress?
            if !hasOrigin {
                tailscale = nil
            } else if let raw = origin as? String {
                if raw.isEmpty {
                    tailscale = nil
                } else if let parsed = MacAddress(origin: raw) {
                    tailscale = parsed
                } else {
                    throw BridgeError("Pair with your Mac's Tailscale address, like http://100.101.102.103:47621.")
                }
            } else {
                throw BridgeError("Pair with your Mac's Tailscale address, like http://100.101.102.103:47621.")
            }

            let lan: LanPairing?
            if !hasLan {
                lan = nil
            } else if let dict = lanField as? [String: Any] {
                lan = try LanPairing.parse(from: dict)
            } else {
                throw BridgeError("Invalid local network pairing details.")
            }

            let mode: ConnectionMode
            if !hasMode {
                mode = .auto
            } else if let rawMode = modeField as? String, let parsed = ConnectionMode(rawValue: rawMode) {
                mode = parsed
            } else {
                throw BridgeError("mode must be auto, lan, or tailscale.")
            }

            guard tailscale != nil || lan != nil else {
                throw BridgeError("Pair with your Mac's local network QR code or Tailscale address.")
            }
            if mode == .lan, lan == nil {
                throw BridgeError("LAN-only mode requires local network pairing details.")
            }
            if mode == .tailscale, tailscale == nil {
                throw BridgeError("Tailscale-only mode requires a Tailscale address.")
            }

            if store.macs.contains(where: {
                (lan != nil && $0.pairing.lan?.pin == lan?.pin) || (tailscale != nil && $0.pairing.host == tailscale?.origin)
            }) {
                throw BridgeError("This Mac is already paired. Forget or unpair it in Settings, then pair again.")
            }
            return try await pair(tailscale: tailscale, lan: lan, mode: mode, path: path, body: body)
        }

        guard !hasOrigin else { throw BridgeError("origin is only allowed when pairing.") }
        guard !hasLan else { throw BridgeError("lan is only allowed when pairing.") }
        guard !hasMode else { throw BridgeError("mode is only allowed when pairing.") }
        guard let id = try profileId(fields), let pairing = store.pairing(id), let generation = store.generation(of: id) else {
            throw BridgeError("This phone isn't paired.")
        }

        let bodyData = try RequestBodyEncoder.encode(body)
        let reply = try await router(for: id).send(
            method: method,
            path: path,
            bodyData: bodyData,
            pairing: pairing,
            generation: generation
        )
        // Forgotten, unpaired, or paired again while this was in flight: the answer belongs to an old pairing.
        guard store.generation(of: id) == generation else {
            throw BridgeError("This Mac's pairing changed while the request was in flight.")
        }
        let unpaired = route == "/api/unpair" && ((200..<300).contains(reply.status) || reply.status == 401)
        if reply.saysRemoved || unpaired {
            try remove(id)
        }
        return ["status": reply.status, "body": reply.parsedJSON()]
    }

    /// Pairs on a router of its own, which becomes the new Mac's router when the pairing is saved.
    private func pair(
        tailscale: MacAddress?,
        lan: LanPairing?,
        mode: ConnectionMode,
        path: String,
        body: [String: Any]?
    ) async throws -> Any {
        let bodyData = try RequestBodyEncoder.encode(body)
        let candidate = makeRouter()
        let dispatch: PairDispatchResult
        do {
            dispatch = try await candidate.pair(
                tailscale: tailscale,
                lan: lan,
                mode: mode,
                path: path,
                bodyData: bodyData
            )
        } catch {
            candidate.shutdown()
            throw error
        }

        let reply = dispatch.response
        let parsedBody = reply.parsedJSON()
        guard (200..<300).contains(reply.status) else {
            candidate.shutdown()
            return ["status": reply.status, "body": parsedBody]
        }

        guard var answer = parsedBody as? [String: Any],
              let token = answer["token"] as? String, (16...512).contains(token.utf8.count),
              token.utf8.allSatisfy({ (33...126).contains($0) }),
              let deviceId = answer["deviceId"] as? String, let name = answer["mac"] as? String
        else {
            candidate.shutdown()
            throw BridgeError("Your Mac sent an unexpected pairing reply.")
        }

        var persistedLan = lan
        if case .lan(let workingOrigin, _) = dispatch.target, let existingLan = persistedLan {
            persistedLan = existingLan.promoting(workingOrigin)
        }
        let newPairing = Pairing(
            host: tailscale?.origin ?? "",
            token: token,
            deviceId: deviceId,
            mac: name,
            lan: persistedLan,
            mode: mode
        )

        let id: String
        do {
            id = try store.save(newPairing)
        } catch {
            // A pairing the phone can't keep would still take up a slot on the Mac.
            await candidate.revokePairing(target: dispatch.target, token: token)
            candidate.shutdown()
            throw error
        }

        bind(candidate, to: id)
        routers[id] = candidate
        candidate.recordPairingSucceeded(pairing: newPairing, target: dispatch.target)
        answer["token"] = nil
        answer["profileId"] = id
        return ["status": reply.status, "body": answer]
    }

    // MARK: Helpers

    /// The Mac a call is for: its `profileId`, or the default Mac when it has none. Nil only when unpaired.
    private func profileId(_ fields: [String: Any]) throws -> String? {
        switch fields["profileId"] {
        case nil, is NSNull:
            guard store.macs.count <= 1 else { throw BridgeError("Choose which Mac to use.") }
            return store.defaultId
        case let id as String:
            guard store.pairing(id) != nil else { throw BridgeError("That Mac isn't paired with this phone.") }
            return id
        default:
            throw BridgeError("profileId must be a string.")
        }
    }

    private func router(for id: String) -> ConnectionRouter {
        if let existing = routers[id] { return existing }
        let router = makeRouter()
        bind(router, to: id)
        routers[id] = router
        return router
    }

    private func bind(_ router: ConnectionRouter, to id: String) {
        router.bind(
            pairingProvider: { [weak store] in
                guard let store, let pairing = store.pairing(id), let generation = store.generation(of: id) else { return nil }
                return (pairing, generation)
            },
            rememberLanOrigin: { [weak store] origin, pin in
                store?.rememberLanOrigin(origin, matchingPin: pin, for: id)
            }
        )
    }

    private func remove(_ id: String) throws {
        try store.remove(id)
        routers.removeValue(forKey: id)?.shutdown()
    }
}
