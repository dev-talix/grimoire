import UIKit
import WebKit

/// Answers window.webkit.messageHandlers.grimoire.postMessage(JSON.stringify({ id, action, ... }))
/// with window.grimoireReply(id, resultJSON, errorOrNull).
@MainActor
final class Bridge: NSObject, WKScriptMessageHandler {
    private static let tabs: Set<String> = ["inbox", "drafts", "chat"]

    private weak var webView: WKWebView?
    private weak var presenter: UIViewController?
    var onCanGoBackChange: ((Bool) -> Void)?
    private let macs: PairedMacs
    private let dictation = Dictation()
    private let voice = Voice()
    private let lightImpact = UIImpactFeedbackGenerator(style: .light)
    private let mediumImpact = UIImpactFeedbackGenerator(style: .medium)
    private let notificationHaptic = UINotificationFeedbackGenerator()
    private var scanning = false
    /// Changes on every page load, so replies meant for an earlier page are dropped.
    private var page = 0
    /// True once the current page has sent a message, so it is ready for grimoireOpen.
    private var pageReady = false
    /// A grimoire://pair link waiting for the page, until the page takes it.
    private var pendingPairingLink: String?

    convenience override init() {
        self.init(macs: PairedMacs())
    }

    init(macs: PairedMacs) {
        self.macs = macs
        super.init()
    }

    func attach(_ webView: WKWebView, presenter: UIViewController) {
        self.webView = webView
        self.presenter = presenter
        lightImpact.prepare()
        mediumImpact.prepare()
        notificationHaptic.prepare()
        Push.shared.onOpen = { [weak self] in self?.deliverOpen() }
    }

    func pageChanged() {
        page += 1
        pageReady = false
        onCanGoBackChange?(false)
        UIApplication.shared.isIdleTimerDisabled = false
        dictation.stop(reason: "Dictation stopped because the page reloaded.")
        voice.stop()
        endCall()
    }

    func willEnterForeground() {
        macs.willEnterForeground()
    }

    func enteredBackground() {
        UIApplication.shared.isIdleTimerDisabled = false
        dictation.stop(reason: "Dictation stopped because Grimoire went to the background.")
        voice.stop()
        endCall()
        macs.didEnterBackground()
    }

    private func endCall() {
        guard Microphone.onCall else { return }
        Microphone.onCall = false
        if !dictation.isActive && !voice.isActive { Microphone.release() }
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
        deliverPairingLink()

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

    func perform(_ action: String, _ fields: [String: Any]) async throws -> Any? {
        switch action {
        case "state":
            let profiles = macs.profiles
            return ["paired": !profiles.isEmpty, "platform": "ios", "profiles": profiles]
        case "connection":
            return try macs.connection(fields)
        case "request":
            return try await macs.request(fields)
        case "forget":
            try macs.forget(fields)
            return nil
        case "scan":
            return try await scan()
        case "awake":
            guard let on = fields["on"] as? Bool else { throw BridgeError("awake needs a boolean.") }
            // The page lets the screen sleep once a call ends.
            if !on { endCall() }
            let scene = presenter?.view.window?.windowScene
            UIApplication.shared.isIdleTimerDisabled = on && (scene?.activationState == .foregroundActive || scene?.activationState == .foregroundInactive)
            return nil
        case "listen":
            voice.stop()
            guard presenter?.view.window?.windowScene?.activationState == .foregroundActive else {
                throw BridgeError("Return to Grimoire to start dictation.")
            }
            return try await dictation.listen(continuous: fields["continuous"] as? Bool == true, mic: fields["mic"] as? String)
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
            let page = self.page
            await voice.speak(text, voice: fields["voice"] as? String, mic: fields["mic"] as? String) { [weak self] in
                self?.started(Self.messageId(fields["id"]), page: page)
            }
            return nil
        case "sound":
            if !dictation.isActive && !voice.isActive { Microphone.refresh() }
            return ["mics": Microphone.inputs.map { ["id": $0.uid, "name": $0.portName] }, "voices": Voice.installed()]
        case "silence":
            voice.stop()
            return nil
        case "push":
            return try await Push.shared.register()
        case "haptic":
            triggerHaptic(fields["style"] as? String ?? "light")
            return nil
        case "nav":
            onCanGoBackChange?(fields["canGoBack"] as? Bool == true)
            return nil
        default:
            throw BridgeError("Unknown action \"\(action)\".")
        }
    }

    private func triggerHaptic(_ style: String) {
        switch style {
        case "medium":
            mediumImpact.impactOccurred()
            mediumImpact.prepare()
        case "success":
            notificationHaptic.notificationOccurred(.success)
            notificationHaptic.prepare()
        case "warning":
            notificationHaptic.notificationOccurred(.warning)
            notificationHaptic.prepare()
        case "error":
            notificationHaptic.notificationOccurred(.error)
            notificationHaptic.prepare()
        default:
            lightImpact.impactOccurred()
            lightImpact.prepare()
        }
    }

    /// Tells the page that speech it asked for can be heard.
    private func started(_ id: Int64?, page: Int) {
        guard let id, page == self.page, let webView else { return }
        webView.callAsyncJavaScript(
            "if (typeof window.grimoireStarted === 'function') window.grimoireStarted(id);",
            arguments: ["id": NSNumber(value: id)],
            in: nil,
            in: .page
        )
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
        guard pageReady, let webView, let target = Push.shared.pending, Self.tabs.contains(target.tab) else { return }
        let page = self.page
        webView.callAsyncJavaScript(
            "if (typeof window.grimoireOpen !== 'function') return false; window.grimoireOpen(tab, deviceId); return true;",
            arguments: ["tab": target.tab, "deviceId": target.deviceId ?? ""],
            in: nil,
            in: .page
        ) { [weak self] result in
            // Keep the tab until the page actually took it.
            guard let self, page == self.page, case .success(let opened) = result, opened as? Bool == true,
                  Push.shared.pending == target else { return }
            Push.shared.pending = nil
        }
    }

    // MARK: Pairing links

    /// Takes a grimoire://pair link from Messages, Notes or the Mac. The page checks it again before it pairs.
    func openURL(_ url: URL) {
        guard url.scheme == "grimoire", url.host == "pair", url.absoluteString.utf8.count <= 4096 else { return }
        pendingPairingLink = url.absoluteString
        deliverPairingLink()
    }

    private func deliverPairingLink() {
        guard pageReady, let webView, let link = pendingPairingLink else { return }
        let page = self.page
        webView.callAsyncJavaScript(
            "if (typeof window.grimoirePairing !== 'function') return false; window.grimoirePairing(link); return true;",
            arguments: ["link": link],
            in: nil,
            in: .page
        ) { [weak self] result in
            guard let self, page == self.page, case .success(let taken) = result, taken as? Bool == true,
                  self.pendingPairingLink == link else { return }
            self.pendingPairingLink = nil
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
