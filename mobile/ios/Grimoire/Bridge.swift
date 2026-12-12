import UIKit
import WebKit

struct BridgeError: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

/// Answers window.webkit.messageHandlers.grimoire.postMessage(JSON.stringify({ id, action, ... }))
/// with window.grimoireReply(id, resultJSON, errorOrNull).
@MainActor
final class Bridge: NSObject, WKScriptMessageHandler {
    private static let tabs: Set<String> = ["inbox", "drafts", "chat"]

    private weak var webView: WKWebView?
    private weak var presenter: UIViewController?
    private let store = PairingStore()
    private let dictation = Dictation()
    private let voice = Voice()
    private var scanning = false
    /// Changes on every page load, so replies meant for an earlier page are dropped.
    private var page = 0
    /// True once the current page has sent a message, so it is ready for grimoireOpen.
    private var pageReady = false

    func attach(_ webView: WKWebView, presenter: UIViewController) {
        self.webView = webView
        self.presenter = presenter
        Push.shared.onOpen = { [weak self] in self?.deliverOpen() }
    }

    func pageChanged() {
        page += 1
        pageReady = false
        UIApplication.shared.isIdleTimerDisabled = false
        dictation.stop(reason: "Dictation stopped because the page reloaded.")
        voice.stop()
    }

    func enteredBackground() {
        UIApplication.shared.isIdleTimerDisabled = false
        dictation.stop(reason: "Dictation stopped because Grimoire went to the background.")
        voice.stop()
    }

    // MARK: Messages

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.name == "grimoire", message.frameInfo.isMainFrame, AppContent.isTrusted(message.frameInfo.securityOrigin),
              let text = message.body as? String, text.utf8.count <= 6 * 1024 * 1024,
              let fields = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any],
              let id = Self.messageId(fields["id"])
        else { return }

        pageReady = true
        deliverOpen()

        let page = self.page
        guard let action = fields["action"] as? String else {
            reply(id, page: page, result: nil, error: "The message has no action.")
            return
        }
        Task {
            do {
                let result = try await perform(action, fields)
                reply(id, page: page, result: result, error: nil)
            } catch {
                reply(id, page: page, result: nil, error: (error as? LocalizedError)?.errorDescription ?? error.localizedDescription)
            }
        }
    }

    private func perform(_ action: String, _ fields: [String: Any]) async throws -> Any? {
        switch action {
        case "state":
            return ["paired": store.current != nil, "platform": "ios"]
        case "request":
            return try await request(fields)
        case "forget":
            store.clear()
            Transport.cancelAll()
            return nil
        case "scan":
            return try await scan()
        case "awake":
            guard let on = fields["on"] as? Bool else { throw BridgeError("awake needs a boolean.") }
            let scene = presenter?.view.window?.windowScene
            UIApplication.shared.isIdleTimerDisabled = on && (scene?.activationState == .foregroundActive || scene?.activationState == .foregroundInactive)
            return nil
        case "listen":
            voice.stop()
            guard presenter?.view.window?.windowScene?.activationState == .foregroundActive else {
                throw BridgeError("Return to Grimoire to start dictation.")
            }
            return try await dictation.listen(continuous: fields["continuous"] as? Bool == true)
        case "finish":
            try dictation.finish()
            return nil
        case "cancel":
            dictation.cancel()
            return nil
        case "speak":
            guard presenter?.view.window?.windowScene?.activationState == .foregroundActive else {
                throw BridgeError("Return to Grimoire to hear the reply.")
            }
            guard let text = fields["text"] as? String, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw BridgeError("speak needs some text.")
            }
            guard text.count <= 100_000 else { throw BridgeError("That text is too long to read aloud.") }
            guard !dictation.isActive else { throw BridgeError("Grimoire can't read aloud while you dictate.") }
            await voice.speak(text)
            return nil
        case "silence":
            voice.stop()
            return nil
        case "push":
            return try await Push.shared.register()
        default:
            throw BridgeError("Unknown action \"\(action)\".")
        }
    }

    private func reply(_ id: Int64, page: Int, result: Any?, error: String?) {
        guard page == self.page, let webView else { return }
        var error = error
        var json = "null"
        if error == nil, let result {
            // Results are parsed JSON or values built here, but check before JSONSerialization can throw an ObjC exception.
            if JSONSerialization.isValidJSONObject([result]),
               let data = try? JSONSerialization.data(withJSONObject: result, options: [.fragmentsAllowed]) {
                json = String(decoding: data, as: UTF8.self)
            } else {
                error = "Grimoire couldn't encode the result."
            }
        }
        // Arguments pass through WebKit's own serialization, never string building.
        webView.callAsyncJavaScript(
            "if (typeof window.grimoireReply === 'function') window.grimoireReply(id, JSON.parse(result), error);",
            arguments: ["id": NSNumber(value: id), "result": json, "error": error.map { $0 as Any } ?? NSNull()],
            in: nil,
            in: .page
        )
    }

    /// A JS number that is a safe integer. Booleans, which JSONSerialization also returns as NSNumber, don't count.
    private static func messageId(_ value: Any?) -> Int64? {
        guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() else { return nil }
        let double = number.doubleValue
        guard double.rounded() == double, abs(double) <= 9_007_199_254_740_991 else { return nil }
        return Int64(double)
    }

    // MARK: Requests

    private func request(_ fields: [String: Any]) async throws -> Any {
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

        if method == "POST", route == "/api/pair" {
            guard let raw = origin as? String, let mac = MacAddress(origin: raw) else {
                throw BridgeError("Pair with your Mac's Tailscale address, like http://100.101.102.103:47621.")
            }
            return try await pair(mac: mac, path: path, body: body)
        }
        guard !hasOrigin else { throw BridgeError("origin is only allowed when pairing.") }
        guard let pairing = store.current, let mac = MacAddress(origin: pairing.host) else {
            throw BridgeError("This phone isn't paired.")
        }
        guard let url = mac.url(path: path) else { throw BridgeError("That isn't a Grimoire API path.") }

        let generation = store.generation
        let reply = try await Transport.send(method: method, url: url, body: body, token: pairing.token)
        // Forgotten, unpaired, or paired again while this was in flight: the answer belongs to an old pairing.
        guard generation == store.generation else { throw BridgeError("This phone's pairing changed while the request was in flight.") }
        if reply.status == 401 || (route == "/api/unpair" && (200..<300).contains(reply.status)) {
            store.clear()
            Transport.cancelAll()
        }
        return ["status": reply.status, "body": reply.body]
    }

    private func pair(mac: MacAddress, path: String, body: [String: Any]?) async throws -> Any {
        guard let url = mac.url(path: path) else { throw BridgeError("That isn't a Grimoire API path.") }
        let generation = store.generation
        let reply = try await Transport.send(method: "POST", url: url, body: body, token: nil)
        guard (200..<300).contains(reply.status) else { return ["status": reply.status, "body": reply.body] }
        guard var answer = reply.body as? [String: Any],
              let token = answer["token"] as? String, (16...512).contains(token.utf8.count),
              token.utf8.allSatisfy({ (33...126).contains($0) }),
              let deviceId = answer["deviceId"] as? String, let name = answer["mac"] as? String
        else { throw BridgeError("Your Mac sent an unexpected pairing reply.") }
        do {
            guard generation == store.generation else { throw BridgeError("This phone's pairing changed while pairing was in flight.") }
            try store.save(Pairing(host: mac.origin, token: token, deviceId: deviceId, mac: name))
        } catch {
            // A pairing the phone can't keep would still take up a slot on the Mac.
            if let revoke = mac.url(path: "/api/unpair") {
                _ = try? await Transport.send(method: "POST", url: revoke, body: nil, token: token)
            }
            throw error
        }
        answer["token"] = nil
        return ["status": reply.status, "body": answer]
    }

    // MARK: Scanning

    private func scan() async throws -> String {
        guard !scanning else { throw BridgeError("The scanner is already open.") }
        guard let presenter, presenter.presentedViewController == nil else { throw BridgeError("Grimoire can't open the scanner right now.") }
        scanning = true
        defer { scanning = false }
        try await ScannerViewController.authorize()
        return try await withCheckedThrowingContinuation { continuation in
            let scanner = ScannerViewController { continuation.resume(with: $0) }
            presenter.present(scanner, animated: true)
        }
    }

    // MARK: Notification taps

    private func deliverOpen() {
        guard pageReady, let webView, let tab = Push.shared.pendingTab, Self.tabs.contains(tab) else { return }
        let page = self.page
        webView.callAsyncJavaScript(
            "if (typeof window.grimoireOpen !== 'function') return false; window.grimoireOpen(tab); return true;",
            arguments: ["tab": tab],
            in: nil,
            in: .page
        ) { [weak self] result in
            // Keep the tab until the page actually took it.
            guard let self, page == self.page, case .success(let opened) = result, opened as? Bool == true,
                  Push.shared.pendingTab == tab else { return }
            Push.shared.pendingTab = nil
        }
    }
}

/// WKUserContentController keeps its handlers alive, so it holds the bridge weakly.
final class WeakScriptHandler: NSObject, WKScriptMessageHandler {
    private weak var target: WKScriptMessageHandler?
    init(_ target: WKScriptMessageHandler) { self.target = target }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        target?.userContentController(controller, didReceive: message)
    }
}
