# Push helper

`grimoire-push` sends one push notification to a phone through Apple Push Notification service
(APNs) or Firebase Cloud Messaging (FCM). Grimoire on your Mac needs the helper installed
and a paired phone that has opted in to alerts.

You bring your own Apple and Firebase credentials. Nothing goes through a Grimoire server.

## What a phone sees

The title is always "Grimoire". The body depends on the destination tab.

| Tab | Body |
|---|---|
| `chat` | A reply is ready. |
| `drafts` | A draft is ready. |
| `inbox` | Your inbox needs attention. |

The payload includes the tab name and, when available, a random ID for the pairing. The app
matches it to the Mac that sent the alert. It contains no chat text, draft text or names.
Rebuild the helper on each Mac to enable this. With an older helper, a phone paired to several
Macs asks which one to open.

## Contract

Grimoire writes one JSON line to the helper's stdin.

```json
{"platform":"ios","token":"<hex APNs device token>","tab":"chat"}
```

`platform` is `ios` or `android`. `tab` is `inbox`, `drafts`, or `chat`. Any other field is refused.
The Mac passes the pairing UUID separately in `GRIMOIRE_PUSH_DEVICE_ID`. Older helpers ignore it.

The helper writes nothing to stdout. On failure it writes one line to stderr. That line never holds
the device token, keys, or access tokens. The Mac uses the exit code to handle errors.

| Exit | Meaning | What Grimoire does |
|---|---|---|
| 0 | Sent. | Nothing. |
| 1 | Delivery failed: network, timeout, or an APNs or FCM server error. | Logs a generic warning. |
| 2 | Bad input or setup. The stderr line says what to fix. | Logs a generic warning. |
| 3 | APNs or FCM says the device token is no longer valid. | Removes that registration. Turn on alerts again to register. |

The helper gives up after about 35 seconds.

## Setup

### 1. Install the helper

From the repository root, build a standalone binary with [Bun](https://bun.sh). The default
location works when you start Grimoire from Finder or at login.

```sh
mkdir -p ~/.config/grimoire && chmod 700 ~/.config/grimoire
bun build --compile mobile/push/grimoire-push.ts --outfile ~/.config/grimoire/grimoire-push
chmod 700 ~/.config/grimoire/grimoire-push
```

### 2. Choose a configuration file

For a custom binary location, launch Grimoire with `GRIMOIRE_PUSH_HELPER` set to its absolute path.
The owner must be able to execute the file. Group and world writes must be off.

The helper reads `~/.config/grimoire/push.json`. Set `GRIMOIRE_PUSH_CONFIG` to an absolute path to
use another file. It caches short-lived tokens in `push-tokens.json` next to the config, with mode
600.

### 3. Apple (iPhone)

1. In [Certificates, Identifiers & Profiles](https://developer.apple.com/account/resources/authkeys/list),
   create a key with Apple Push Notifications service enabled. Download the `.p8` file. Apple lets
   you download it once.
2. Note the 10-character Key ID shown with the key, and your 10-character Team ID from the
   Membership page.
3. Move the key into the private folder and restrict access to your user account.

   ```sh
   mv ~/Downloads/AuthKey_ABCDE12345.p8 ~/.config/grimoire/
   chmod 600 ~/.config/grimoire/AuthKey_ABCDE12345.p8
   ```

4. The app's bundle ID is `dev.talix.grimoire.mobile`. The key must belong to the team that signs
   the app.

Match `environment` to how you installed the app.

- `sandbox` for builds run from Xcode.
- `production` for TestFlight and the App Store.

A token from one environment fails in the other with `BadDeviceToken`. The helper exits 2 and says
to check `apns.environment`.

### 4. Firebase (Android)

1. In the [Firebase console](https://console.firebase.google.com/), open Project settings, then
   Service accounts, then click Generate new private key.
2. Restrict the downloaded JSON file to your user account.

   ```sh
   mv ~/Downloads/your-project-firebase-adminsdk-*.json ~/.config/grimoire/firebase-service-account.json
   chmod 600 ~/.config/grimoire/firebase-service-account.json
   ```

If FCM refuses the service account with a 401 or 403, give it the Firebase Cloud Messaging API Admin
role in Google Cloud IAM, and check that the Firebase Cloud Messaging API is enabled for the project.
The Android app must use the same Firebase project, or FCM answers `SENDER_ID_MISMATCH`.

### 5. Write the config

Use absolute paths in `~/.config/grimoire/push.json`. Leave out the platform you don’t use.

```json
{
  "apns": {
    "keyFile": "/Users/you/.config/grimoire/AuthKey_ABCDE12345.p8",
    "keyId": "ABCDE12345",
    "teamId": "TEAM123456",
    "environment": "production"
  },
  "fcm": {
    "serviceAccountFile": "/Users/you/.config/grimoire/firebase-service-account.json"
  }
}
```

The helper refuses a key file or service account file that other users can read, and prints the
`chmod 600` command to fix it.

### 6. Turn on alerts

Build the [iPhone](../ios/README.md) or [Android](../android/README.md) app with push enabled.
Pair it, open Settings on the phone and turn on alerts. If the device token changes, turn alerts
off and back on. Removing the phone on the Mac clears its registration.

## Tests

```sh
bun test mobile/push
bunx tsc -p mobile/push
```

The tests use generated keys and local mock servers. They don't contact Apple or Google.
