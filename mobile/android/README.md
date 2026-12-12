# Grimoire for Android

Grimoire bundles the phone page and talks to your Mac over Tailscale. It supports QR pairing,
on-device speech and optional notifications. The Android package is `dev.talix.grimoire.mobile`.
It targets SDK 36 and runs on SDK 26 and newer.

## Build

Use Android Studio with JDK 17 or newer and Android SDK 36. From the repository root, run
`bun install --frozen-lockfile` and `bun run build:mobile`. Open `mobile/android` in Android Studio.
For a command-line build with Gradle 9.9 or newer, generate the wrapper once and run the tasks below.

```sh
cd mobile/android
# once, to create ./gradlew with any Gradle 9.9 or newer on PATH
gradle wrapper --gradle-version 9.9.2 \
  --gradle-distribution-sha256-sum 971fcd7150ca4ba04852c0b2ca0d2d0ab9468e14b03473eab19528809914c76b
./gradlew assembleDebug
./gradlew testDebugUnitTest
```

Only the wrapper properties are checked in. They pin Gradle 9.9.2 and its checksum.

Gradle copies `mobile/www/` into the app's assets under `www/` and uses the repository's
`app-icon.png` as the launcher icon. Source maps and dotfiles are left out.

A release build needs your own signing config. None is included.

## Optional push notifications

1. Add `dev.talix.grimoire.mobile` as an Android app in your Firebase project.
2. Put your downloaded `google-services.json` in `mobile/android/app/` and rebuild. Git ignores this
   file. Gradle loads the Google services plugin only when it exists.
3. Configure the [Mac push helper](../push/README.md) for the same Firebase project.
   The service account belongs on the Mac. Turn on alerts in Grimoire on your phone.

The app requests a registration token only when you enable alerts. A notification can open the
Inbox, Drafts or Chat tab. The app works without Firebase configuration.

## How the page talks to the app

The page loads from `https://appassets.androidplatform.net/www/phone.html`. That host is reserved
for app content and never reaches the network. Requests for any other URL get a 403.

The bundled page sends a JSON message through the bridge.

```js
window.Grimoire.postMessage(JSON.stringify({ id, action, ...fields }))
```

The app answers once with the same numeric `id`.

```js
window.grimoireReply(id, resultJSON, error)
```

On success `resultJSON` is the decoded value or `null` for actions with no result.
Then `error` is `null`. On failure `resultJSON` is `null` and `error` is a message to show. Replies meant for a
page that has since reloaded are dropped.

| Action | Fields | Result |
|---|---|---|
| `state` | | `{ paired, platform: "android" }` |
| `request` | `method`, `path`, `body?`, `origin?` | `{ status, body }` |
| `forget` | | `null`. Clears the pairing on this phone only. |
| `scan` | | The QR code's raw text |
| `listen` | | The final transcript, once |
| `finish` | | `null`. Stops recording so `listen` resolves. |
| `cancel` | | `null`. Discards the recording and rejects `listen`. |
| `speak` | `text` | `null` when speech finishes or is silenced |
| `silence` | | `null` |
| `awake` | `on` (boolean) | `null`. Keeps the screen awake for voice, until released or the app leaves the foreground. |
| `push` | | `{ platform: "android", token }` |

When a notification is tapped, the app calls `window.grimoireOpen("inbox" | "drafts" | "chat")`
after the page has sent its first bridge message and defined that function.

Only the bundled page's main frame gets `window.Grimoire`, through `WebViewCompat.addWebMessageListener`
with an origin allowlist. There is no `addJavascriptInterface`.

## Requests to the Mac

- `method` is `GET` or `POST`. `path` starts with `/api/`, uses URL characters only, and has no
  empty, `.`, or `..` segments. `body`, when present, is a JSON object, and a GET can't have one.
- `origin` is allowed only for `POST /api/pair`. It must be `http://` plus a literal Tailscale
  address and port 47621. Use IPv4 in `100.64.0.0/10`, or IPv6 in `fd7a:115c:a1e0::/48` in brackets.
  Names are refused, so nothing is looked up in DNS.
- A successful pairing answer `{ token, deviceId, mac }` comes back to the page without `token`. The
  app binds that origin and token together, and later requests go only to that origin.
- Requests skip any proxy, don't follow redirects, and send or keep no cookies.
- `body` in the result is the parsed JSON answer, or `null` when the answer is empty or not JSON. A
  top-level `token` field is always removed.
- The app forgets the pairing when the Mac answers 401, or when `POST /api/unpair` succeeds. A reply
  to a request that started before the pairing changed fails instead of returning, so an old Mac's
  answer or 401 can't touch a newer pairing.

The origin and token are sealed with AES-256-GCM under a Keystore key that never leaves the phone,
and stored in the app's private preferences. Backups and device transfer exclude them.

The Mac serves HTTP inside the encrypted Tailscale tunnel. `MacClient` requires an active VPN
with a Tailscale address and a route to the Mac. It binds the connection to that network.

## Speech, scanning, files

- Dictation needs Android 12 or newer and a working on-device recognizer. When unavailable,
  use the keyboard. Recording stops when the app leaves the screen.
- Playback needs an offline voice for your language. Long text is split into shorter pieces.
- `scan` uses Google's code scanner from Play services. The app has no camera permission and never
  sees the camera frames.
- `<input type="file">` opens the system picker.
- Links to `http`, `https`, `mailto` and `slack://open` open in other apps. Other schemes are blocked.

## Tests

`app/src/test` covers the address, path, token, tab, and id checks, string quoting for
`evaluateJavascript`, and text splitting for speech.
