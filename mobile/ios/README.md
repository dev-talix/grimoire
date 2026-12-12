# Grimoire for iPhone

A native iOS 17+ shell for the phone companion. It bundles the phone frontend, shows it in a
`WKWebView`, and gives it a small native bridge for the Mac connection, dictation, reading aloud,
QR pairing, and push. Bundle id `dev.talix.grimoire.mobile`, scheme `Grimoire`.

## Setup

1. Run `bun install --frozen-lockfile` and `bun run build:mobile` at the repository root. This
   creates `mobile/www/phone.html` with relative asset paths.
2. Generate the Xcode project. XcodeGen writes `Grimoire.xcodeproj`, which git ignores.

   ```sh
   cd mobile/ios
   xcodegen generate
   ```

3. Use local simulator signing so Keychain access works.

   ```sh
   xcodebuild -project Grimoire.xcodeproj -scheme Grimoire \
     -destination 'generic/platform=iOS Simulator' CODE_SIGN_IDENTITY=- build
   ```

4. To run on an iPhone, copy `Config/Local.xcconfig.example` to `Config/Local.xcconfig` (git ignores
   it) and set `DEVELOPMENT_TEAM`.

The iPhone needs the Tailscale app on the same tailnet as the Mac. Debug simulator builds can reach
`http://127.0.0.1:47621`, for a mock server while testing in the simulator. Release builds can't.

## Push notifications (opt in)

For alerts, set up the [Mac push helper](../push/README.md) with your own Apple credentials.
Turn on alerts in the phone’s settings after installing the build.

1. In your Apple developer account, turn on Push Notifications for the App ID
   `dev.talix.grimoire.mobile`.
2. In `Config/Local.xcconfig`, uncomment
   `CODE_SIGN_ENTITLEMENTS = Grimoire/GrimoirePush.entitlements`, then run `xcodegen generate` again.
3. The entitlement says `aps-environment = development`. Xcode switches it to production when you
   export for TestFlight or the App Store, so the Mac must send to APNs sandbox for development builds
   and to production for exported ones.
4. A tapped notification opens a tab when its payload has a top-level `tab` of `inbox`, `drafts`, or
   `chat`, for example `{ "aps": { "alert": "A familiar asked something" }, "tab": "inbox" }`.

## Bridge

The page calls
`window.webkit.messageHandlers.grimoire.postMessage(JSON.stringify({ id, action, ...fields }))`.
The app answers with `window.grimoireReply(id, resultJSON, errorOrNull)`, where `resultJSON` is the
decoded result or `null` for actions with no result and on errors. Arguments go through WebKit's
argument serialization, never string building.

| Action | Fields | Result |
|---|---|---|
| `state` | | `{ paired, platform: "ios" }` |
| `request` | `method` (GET or POST), `path` (`/api/...`), `body?` (object), `origin?` | `{ status, body }` |
| `forget` | | `null` |
| `scan` | | The QR code's raw text |
| `listen` | `continuous?` | One final transcript. Voice chat waits up to 12 seconds for speech, then finishes each utterance after a two-second pause. |
| `finish` | | `null`. Ends the recording so `listen` resolves |
| `cancel` | | `null`. Discards the recording, and `listen` fails |
| `speak` | `text` | `null` when the speech ends or `silence` stops it |
| `silence` | | `null` |
| `awake` | `on` (boolean) | `null`. Keeps the screen awake for voice, until released or the app leaves the foreground. |
| `push` | | `{ platform: "ios", token }` |

When a notification is tapped, the app calls `window.grimoireOpen(tab)` once the page has sent a
message and defines that function.

### Rules the app enforces

- Only the bundled `www` folder loads, from `grimoire-app://local`, with a CSP like the one the Mac
  sends. Messages from any other frame or origin are ignored.
- `http`, `https`, `mailto`, `tel`, `sms`, and `slack` links open in other apps. Every other navigation
  and download is refused. Files come in through the page's own `<input type="file">`.
- `origin` is allowed only for `POST /api/pair`. It must be `http://` plus a literal Tailscale address
  (100.64.0.0/10 or fd7a:115c:a1e0::/48) and port 47621. A successful pairing binds that address, and
  every later request checks the tunnel route before contacting the Mac.
- The token is kept in the Keychain on this device only, sent as a bearer header, and removed from
  the pairing reply before the page sees it. A fresh install starts unpaired.
- No cookies, cache, proxies, or redirects. A 3xx comes back to the page as its status.
- A 401, or a successful `POST /api/unpair`, clears the local pairing. A reply that arrives after the
  pairing changed fails instead of acting, and replies meant for an earlier page load are dropped.
- Dictation runs only on the device. It fails with a clear message when on-device recognition isn't
  available for the language, and stops when the app goes to the background or another app takes the
  microphone. The page never gets direct microphone or camera access.
