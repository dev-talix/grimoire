import Foundation
import UniformTypeIdentifiers
import WebKit

/// Serves the bundled phone frontend (Grimoire.app/www) at grimoire-app://local. Nothing else loads
/// in the web view, and only files inside www are served.
final class AppContent: NSObject, WKURLSchemeHandler {
    static let scheme = "grimoire-app"
    static let host = "local"
    static let start = URL(string: "grimoire-app://local/phone.html")!

    // Mirrors the CSP the Mac sends with the page. The scheme source backs up 'self' for a custom scheme.
    private static let csp = [
        "default-src 'self' grimoire-app:",
        "script-src 'self' grimoire-app:",
        "style-src 'self' grimoire-app: 'unsafe-inline'",
        "img-src 'self' grimoire-app: data: blob:",
        "font-src 'self' grimoire-app: data:",
        "media-src 'self' grimoire-app: blob:",
        "connect-src 'self' grimoire-app:",
        "object-src 'none'",
        "frame-src 'none'",
        "base-uri 'none'",
        "form-action 'none'",
    ].joined(separator: "; ")

    private static let root: URL? = Bundle.main.resourceURL?
        .appendingPathComponent("www", isDirectory: true)
        .resolvingSymlinksInPath()

    static func isAppURL(_ url: URL) -> Bool {
        url.scheme == scheme && url.host == host && url.port == nil && url.user == nil && url.password == nil
    }

    static func isTrusted(_ origin: WKSecurityOrigin) -> Bool {
        origin.protocol == scheme && origin.host == host && origin.port == 0
    }

    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        guard let url = task.request.url else {
            task.didFailWithError(URLError(.badURL))
            return
        }
        let method = task.request.httpMethod ?? "GET"
        guard Self.isAppURL(url), method == "GET", let file = Self.file(for: url), let data = try? Data(contentsOf: file) else {
            let response = HTTPURLResponse(url: url, statusCode: 404, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "text/plain"])!
            task.didReceive(response)
            task.didReceive(Data("Not found.".utf8))
            task.didFinish()
            return
        }
        let mime = Self.mime(for: file.pathExtension)
        var headers = [
            "Content-Type": mime,
            "Content-Length": String(data.count),
            "Cache-Control": "no-cache",
            "X-Content-Type-Options": "nosniff",
        ]
        if mime.hasPrefix("text/html") { headers["Content-Security-Policy"] = Self.csp }
        task.didReceive(HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: headers)!)
        task.didReceive(data)
        task.didFinish()
    }

    // Every task finishes inside start, so there is nothing to stop.
    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}

    private static func file(for url: URL) -> URL? {
        guard let root else { return nil }
        let path = url.path.isEmpty || url.path == "/" ? "phone.html" : String(url.path.dropFirst())
        let file = root.appendingPathComponent(path).standardizedFileURL.resolvingSymlinksInPath()
        guard file.path.hasPrefix(root.path + "/") else { return nil }
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: file.path, isDirectory: &isDirectory), !isDirectory.boolValue else { return nil }
        return file
    }

    private static func mime(for ext: String) -> String {
        switch ext.lowercased() {
        case "html": "text/html; charset=utf-8"
        case "js", "mjs": "text/javascript; charset=utf-8"
        case "css": "text/css; charset=utf-8"
        case "json", "webmanifest": "application/json"
        case "svg": "image/svg+xml"
        case "woff2": "font/woff2"
        case "wasm": "application/wasm"
        default: UTType(filenameExtension: ext)?.preferredMIMEType ?? "application/octet-stream"
        }
    }
}
