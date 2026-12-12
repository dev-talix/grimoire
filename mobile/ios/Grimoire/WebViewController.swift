import UIKit
import WebKit

/// Hosts the bundled phone frontend. Only grimoire-app://local loads in the web view. A few link
/// schemes open in other apps, and everything else is refused.
final class WebViewController: UIViewController, WKNavigationDelegate, WKUIDelegate {
    let bridge = Bridge()
    private var webView: WKWebView!

    private static let externalSchemes: Set<String> = ["http", "https", "mailto", "tel", "sms", "slack"]
    // phone.html's theme colors.
    private static let background = UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0x1b / 255, green: 0x19 / 255, blue: 0x22 / 255, alpha: 1)
            : UIColor(red: 0xf7 / 255, green: 0xf5 / 255, blue: 0xfa / 255, alpha: 1)
    }

    override func loadView() {
        let config = WKWebViewConfiguration()
        config.setURLSchemeHandler(AppContent(), forURLScheme: AppContent.scheme)
        config.userContentController.add(WeakScriptHandler(bridge), contentWorld: .page, name: "grimoire")
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        config.allowsInlineMediaPlayback = true
        config.dataDetectorTypes = []

        let webView = WKWebView(frame: .zero, configuration: config)
        webView.navigationDelegate = self
        webView.uiDelegate = self
        webView.allowsLinkPreview = false
        webView.allowsBackForwardNavigationGestures = false
        // The page uses viewport-fit=cover and handles the safe area itself.
        webView.scrollView.contentInsetAdjustmentBehavior = .never
        webView.isOpaque = false
        webView.backgroundColor = Self.background
        webView.scrollView.backgroundColor = Self.background
        #if DEBUG
        webView.isInspectable = true
        #endif
        self.webView = webView
        view = webView
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        bridge.attach(webView, presenter: self)
        webView.load(URLRequest(url: AppContent.start))
    }

    // MARK: Navigation

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard let url = action.request.url else { return decisionHandler(.cancel) }
        if AppContent.isAppURL(url) { return decisionHandler(.allow) }
        if url.absoluteString == "about:blank", action.targetFrame?.isMainFrame == false { return decisionHandler(.allow) }
        if action.targetFrame?.isMainFrame != false { openOutside(url, action: action) }
        decisionHandler(.cancel)
    }

    func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse, decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
        // No downloads.
        decisionHandler(response.canShowMIMEType ? .allow : .cancel)
    }

    func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
        bridge.pageChanged()
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        bridge.pageChanged()
        webView.load(URLRequest(url: AppContent.start))
    }

    private func openOutside(_ url: URL, action: WKNavigationAction) {
        guard let scheme = url.scheme?.lowercased(), Self.externalSchemes.contains(scheme) else { return }
        if scheme == "http" || scheme == "https", url.host?.isEmpty ?? true { return }
        if scheme == "tel" {
            guard action.navigationType == .linkActivated,
                  url.absoluteString.range(of: #"^tel:\+[1-9][0-9]{6,14}$"#, options: .regularExpression) != nil else { return }
        }
        UIApplication.shared.open(url)
    }

    // MARK: UI

    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration, for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        // target=_blank and window.open go to the system instead of a new web view.
        if let url = action.request.url { openOutside(url, action: action) }
        return nil
    }

    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin, initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType, decisionHandler: @escaping (WKPermissionDecision) -> Void) {
        // Dictation goes through the bridge, so the page never gets the microphone or camera directly.
        decisionHandler(.deny)
    }

    func webView(_ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping () -> Void) {
        let alert = UIAlertController(title: nil, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default) { _ in completionHandler() })
        present(alert) { completionHandler() }
    }

    func webView(_ webView: WKWebView, runJavaScriptConfirmPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping (Bool) -> Void) {
        let alert = UIAlertController(title: nil, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel) { _ in completionHandler(false) })
        alert.addAction(UIAlertAction(title: "OK", style: .default) { _ in completionHandler(true) })
        present(alert) { completionHandler(false) }
    }

    /// Shows an alert, or answers at once when something else is already on screen.
    private func present(_ alert: UIAlertController, otherwise: () -> Void) {
        guard presentedViewController == nil, view.window != nil else { return otherwise() }
        present(alert, animated: true)
    }
}
