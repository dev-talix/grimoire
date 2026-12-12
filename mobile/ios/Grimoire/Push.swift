import UIKit
import UserNotifications

/// Opt-in APNs registration and notification taps. Nothing here runs until the page asks for push.
@MainActor
final class Push: NSObject, UNUserNotificationCenterDelegate {
    static let shared = Push()

    /// The tab a tapped notification asked for, kept until the page takes it.
    var pendingTab: String? {
        didSet { if pendingTab != nil { onOpen?() } }
    }
    var onOpen: (() -> Void)?

    private var waiting: [CheckedContinuation<String, Error>] = []
    private var attempt = 0

    func register() async throws -> [String: Any] {
        let center = UNUserNotificationCenter.current()
        let off = "Notifications are off for Grimoire. Turn them on in Settings, then Notifications, then Grimoire."
        switch await center.notificationSettings().authorizationStatus {
        case .denied: throw BridgeError(off)
        case .notDetermined:
            let granted: Bool
            do {
                granted = try await center.requestAuthorization(options: [.alert, .sound, .badge])
            } catch {
                throw BridgeError("Couldn't ask for notifications: \(error.localizedDescription)")
            }
            guard granted else { throw BridgeError(off) }
        default: break
        }
        let token = try await withCheckedThrowingContinuation { continuation in
            waiting.append(continuation)
            guard waiting.count == 1 else { return }
            attempt += 1
            let current = attempt
            UIApplication.shared.registerForRemoteNotifications()
            Task {
                try? await Task.sleep(for: .seconds(30))
                guard current == attempt else { return }
                finish(.failure(BridgeError("Apple's push service didn't answer. Check the network and try again.")))
            }
        }
        return ["platform": "ios", "token": token]
    }

    func registered(_ deviceToken: Data) {
        finish(.success(deviceToken.map { String(format: "%02x", $0) }.joined()))
    }

    func failed(_ error: Error) {
        let message = (error as NSError).code == 3000
            ? "Push isn't set up in this build. Add the push entitlement as described in mobile/ios/README.md."
            : "Couldn't register for push: \(error.localizedDescription)"
        finish(.failure(BridgeError(message)))
    }

    private func finish(_ result: Result<String, Error>) {
        attempt += 1
        let continuations = waiting
        waiting.removeAll()
        continuations.forEach { $0.resume(with: result) }
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification, withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .list, .sound])
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse, withCompletionHandler completionHandler: @escaping () -> Void) {
        let tab = response.actionIdentifier == UNNotificationDefaultActionIdentifier
            ? response.notification.request.content.userInfo["tab"] as? String
            : nil
        if let tab, ["inbox", "drafts", "chat"].contains(tab) {
            DispatchQueue.main.async { MainActor.assumeIsolated { Push.shared.pendingTab = tab } }
        }
        completionHandler()
    }
}
