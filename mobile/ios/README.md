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

The iPhone can pair with a nearby Mac over encrypted LAN (without Tailscale), over Tailscale, or
both. In `auto` mode the app prefers the local network, falls back to Tailscale when away, and
switches back to LAN automatically when Wi-Fi returns or the Mac's local IP changes (via Bonjour).
Debug simulator builds can also reach `http://127.0.0.1:47621` for a local Tailscale mock server.
Release builds can't.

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
| `state` | | `{ paired, platform: "ios", profiles: [{ id, name }] }`, one entry per paired Mac, oldest first |
| `connection` | `profileId?`, `mode?` (`"auto"`, `"lan"`, or `"tailscale"`) | `{ mode, route: "lan" \| "tailscale" \| null, hasLan, hasTailscale }`. Persists `mode` on that Mac's pairing when supplied; never returns credentials. |
| `request` | `method` (GET or POST), `path` (`/api/...`), `body?` (object), `profileId?` (not for `POST /api/pair`), and for `POST /api/pair` only: `origin?` (Tailscale origin or `""`), `lan?` (`{ origins, pin }`), `mode?` | `{ status, body }`. A successful pairing reply's body carries the new Mac's `profileId`. |
| `forget` | `profileId?` | `null`. Forgets that Mac only. |
| `scan` | | The QR code's raw text |
| `listen` | `continuous?`, `mic?` (an id from `sound`) | One final transcript. With `continuous`, for calls, it finishes after a two-second pause, and is empty after 12 seconds without speech. |
| `finish` | | `null`. Ends the recording so `listen` resolves |
| `cancel` | | `null`. Discards the recording, and `listen` fails |
| `speak` | `text`, `voice?` and `mic?` (ids from `sound`) | `null` when the speech ends or `silence` stops it. `window.grimoireStarted(id)` runs once it can be heard. |
| `sound` | | `{ mics: [{ id, name }], voices: [{ id, name }] }`: the connected microphones, and the installed voices for the phone's language |
| `silence` | | `null` |
| `awake` | `on` (boolean) | `null`. Keeps the screen awake for voice, until released or the app leaves the foreground. Releasing it also ends a call's hold on the microphone and speaker. |
| `push` | | `{ platform: "ios", token }` |

The phone can pair with several Macs. Each one has a stable `profileId` that holds no secrets, and
`name` is the Mac's name from its pairing reply. Unpair a saved Mac before scanning its code again.
With several Macs, supply a `profileId` for each call. A `profileId` that isn't saved fails without contacting any Mac.

When a notification is tapped, the app calls `window.grimoireOpen(tab, deviceId)` once the page has sent a
message and defines that function. The optional top-level `deviceId` identifies the pairing.
If several Macs are paired and the alert has no ID, the page asks which Mac to open.

### Rules the app enforces

- Only the bundled `www` folder loads, from `grimoire-app://local`, with a CSP like the one the Mac
  sends. Messages from any other frame or origin are ignored.
- `http`, `https`, `mailto`, `tel`, `sms`, and `slack` links open in other apps. Every other navigation
  and download is refused. Files come in through the page's own `<input type="file">`.
- `origin`, `lan`, and `mode` on `request` are allowed only for `POST /api/pair`.
  - Tailscale `origin` must be `http://` plus a literal Tailscale address (`100.64.0.0/10` or
    `fd7a:115c:a1e0::/48`) on port `47621` (or empty when pairing LAN-only), and every Tailscale
    request checks the `utun` tunnel route before contacting the Mac.
  - Local network `lan.origins` must strictly be `https://<RFC1918_IPv4>:47621`, and `lan.pin` must
    be the lowercase 64-character hex SHA-256 of the paired Mac's DER leaf certificate. Every LAN
    request enforces exact leaf certificate pinning during the TLS handshake before sending
    credentials or pairing codes, with no system CA fallback, proxies, or redirects.
  - When saved LAN IPs fail, the app resolves Bonjour `_grimoire._tcp.` for
    `Grimoire-<first 16 lowercase hex of pin>` to private RFC 1918 IPv4 addresses only and verifies
    the pinned certificate with unauthenticated `GET /api/health` before use.
  - Routes are preflighted without credentials before `POST`; a `POST` is never retried after
    dispatch. `GET` requests may fail over once across verified routes on transport failure.
- Tokens are kept in the Keychain on this device only, sent as a bearer header, and removed from
  the pairing reply before the page sees it. A pairing saved by an earlier version stays paired. A
  fresh install starts unpaired.
- No cookies, cache, proxies, or redirects. A 3xx comes back to the page as its status.
- A 401 with `removed: true`, or `POST /api/unpair`, forgets only the Mac that sent it. Any other 401
  keeps the pairing, since another copy of Grimoire on that Mac may have sent it. Each Mac has its own
  connection routing, so requests to different Macs run side by side. A reply that arrives after its
  Mac's pairing changed fails instead of acting, and replies meant for an earlier page load are dropped.
- Dictation runs only on the device. It fails with a clear message when on-device recognition isn't
  available for the language, and stops when the app goes to the background or another app takes the
  microphone. The page never gets direct microphone or camera access.

## Tests

Run the native Swift connectivity, TLS pinning, and routing test harness from `mobile/ios/`:

```sh
./Tests/run_tests.sh
```
