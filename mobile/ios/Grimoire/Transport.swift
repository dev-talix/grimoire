import Foundation

/// HTTP to the paired Mac: no cookies, cache, proxies, stored credentials, or redirects.
enum Transport {
    private static let maxReply = 16 * 1024 * 1024

    private static let session: URLSession = {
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
        return URLSession(configuration: config, delegate: NoRedirects(), delegateQueue: nil)
    }()

    static func send(method: String, url: URL, body: [String: Any]?, token: String?) async throws -> (status: Int, body: Any) {
        guard MacAddress.hasTunnelRoute(to: url) else {
            throw BridgeError("Connect Tailscale on this iPhone before reaching your Mac.")
        }
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.httpShouldHandleCookies = false
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        if let body {
            guard JSONSerialization.isValidJSONObject(body) else { throw BridgeError("The request body isn't valid JSON.") }
            request.httpBody = try JSONSerialization.data(withJSONObject: body, options: .withoutEscapingSlashes)
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw BridgeError(describe(error))
        }
        guard let http = response as? HTTPURLResponse else { throw BridgeError("Your Mac sent an unexpected reply.") }
        guard data.count <= maxReply else { throw BridgeError("Your Mac's reply was too large.") }
        let parsed = data.isEmpty ? nil : try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
        return (http.statusCode, parsed ?? NSNull())
    }

    static func cancelAll() {
        session.getAllTasks { tasks in tasks.forEach { $0.cancel() } }
    }

    private static func describe(_ error: Error) -> String {
        switch (error as? URLError)?.code {
        case .cancelled: "The request was cancelled."
        case .timedOut: "Your Mac didn't answer in time. Check that Tailscale is connected on both devices."
        case .cannotConnectToHost, .cannotFindHost, .networkConnectionLost, .notConnectedToInternet:
            "Couldn't reach your Mac. Check that Tailscale is connected on both devices and Grimoire is running on the Mac."
        default: error.localizedDescription
        }
    }
}

private final class NoRedirects: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}
