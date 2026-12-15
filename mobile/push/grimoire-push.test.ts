import { afterAll, beforeEach, describe, expect, test } from "bun:test";
import { generateKeyPairSync, verify, type KeyObject } from "node:crypto";
import { chmod, mkdtemp, rm, stat, writeFile } from "node:fs/promises";
import http2 from "node:http2";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { BODIES, BUNDLE_ID, EXIT, PushError, apnsPayload, fcmMessage, parsePush, run } from "./grimoire-push";

const IOS_TOKEN = "a1".repeat(32);
const ANDROID_TOKEN = "fcm-token_abc:DEF.123-xyz_0123456789";
const NOW = 1_800_000_000_000;

const ec = generateKeyPairSync("ec", { namedCurve: "prime256v1" });
const rsa = generateKeyPairSync("rsa", { modulusLength: 2048 });

let dir: string;
let configPath: string;
const tempDirs: string[] = [];

beforeEach(async () => {
  dir = await mkdtemp(join(tmpdir(), "grimoire-push-"));
  tempDirs.push(dir);
  configPath = join(dir, "push.json");
  const keyFile = join(dir, "AuthKey_ABCDE12345.p8");
  await writeFile(keyFile, ec.privateKey.export({ type: "pkcs8", format: "pem" }), { mode: 0o600 });
  const serviceAccountFile = join(dir, "service-account.json");
  await writeFile(
    serviceAccountFile,
    JSON.stringify({
      type: "service_account",
      project_id: "grimoire-test",
      client_email: "push@grimoire-test.iam.gserviceaccount.com",
      private_key: rsa.privateKey.export({ type: "pkcs8", format: "pem" }),
    }),
    { mode: 0o600 },
  );
  await writeConfig({
    apns: { keyFile, keyId: "ABCDE12345", teamId: "TEAM123456", environment: "sandbox" },
    fcm: { serviceAccountFile },
  });
});

afterAll(async () => {
  for (const d of tempDirs) await rm(d, { recursive: true, force: true });
});

async function writeConfig(config: unknown) {
  await writeFile(configPath, JSON.stringify(config));
}

function decodeJwt(jwt: string) {
  const [h, c, s] = jwt.split(".");
  return {
    header: JSON.parse(Buffer.from(h, "base64url").toString()),
    claims: JSON.parse(Buffer.from(c, "base64url").toString()),
    input: Buffer.from(`${h}.${c}`),
    sig: Buffer.from(s, "base64url"),
  };
}

async function expectPushError(p: Promise<unknown>, code: number, match: RegExp) {
  const err = await p.then(
    () => null,
    (e) => e,
  );
  expect(err).toBeInstanceOf(PushError);
  expect(err.code).toBe(code);
  expect(err.message).toMatch(match);
  expect(err.message).not.toContain(IOS_TOKEN);
  expect(err.message).not.toContain(ANDROID_TOKEN);
}

type ApnsSeen = { headers: http2.IncomingHttpHeaders; body: string };
async function apnsServer(reply: (seen: ApnsSeen, n: number) => [number, object?]) {
  const seen: ApnsSeen[] = [];
  const server = http2.createServer();
  server.on("stream", (stream: http2.ServerHttp2Stream, headers: http2.IncomingHttpHeaders) => {
    let body = "";
    stream.on("data", (c) => (body += c));
    stream.on("end", () => {
      seen.push({ headers, body });
      const [status, json] = reply(seen.at(-1)!, seen.length);
      stream.respond({ ":status": status });
      stream.end(json ? JSON.stringify(json) : "");
    });
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const origin = `http://127.0.0.1:${(server.address() as { port: number }).port}`;
  return { origin, seen, close: () => server.close() };
}

const iosLine = (tab = "chat") => JSON.stringify({ platform: "ios", token: IOS_TOKEN, tab });
const androidLine = (tab = "drafts") => JSON.stringify({ platform: "android", token: ANDROID_TOKEN, tab });

describe("input", () => {
  test("accepts a valid push for each platform", () => {
    expect(parsePush(iosLine())).toEqual({ platform: "ios", token: IOS_TOKEN, tab: "chat" });
    expect(parsePush(androidLine("inbox"))).toEqual({ platform: "android", token: ANDROID_TOKEN, tab: "inbox" });
  });

  test.each([
    ["not json", "input is not JSON"],
    ["[]", "JSON object"],
    [JSON.stringify({ platform: "ios", token: IOS_TOKEN, tab: "chat", text: "hi" }), "unknown input field: text"],
    [JSON.stringify({ platform: "web", token: IOS_TOKEN, tab: "chat" }), "platform"],
    [JSON.stringify({ platform: "ios", token: IOS_TOKEN, tab: "settings" }), "tab"],
    [JSON.stringify({ platform: "ios", token: IOS_TOKEN, tab: "__proto__" }), "tab"],
    [JSON.stringify({ platform: "ios", token: 42, tab: "chat" }), "token must be a string"],
    [JSON.stringify({ platform: "ios", token: "../../x".padEnd(64, "a"), tab: "chat" }), "valid ios"],
    [JSON.stringify({ platform: "ios", token: "abc", tab: "chat" }), "valid ios"],
    [JSON.stringify({ platform: "ios", token: "a".repeat(65), tab: "chat" }), "valid ios"],
    [JSON.stringify({ platform: "android", token: "short", tab: "chat" }), "valid android"],
    [JSON.stringify({ platform: "android", token: `${"a".repeat(30)}/x`, tab: "chat" }), "valid android"],
  ])("rejects %s", (line, message) => {
    expect(() => parsePush(line)).toThrow(message);
    try {
      parsePush(line);
    } catch (e) {
      expect((e as PushError).code).toBe(EXIT.setup);
    }
  });
});

describe("payload", () => {
  test("routes generic notifications to one pairing without merging two Macs' alerts", async () => {
    const deviceId = "07d7abdf-187a-422a-b01f-fac8331b41cd";
    const apns = await apnsServer(() => [200]);
    try {
      const opts = { configPath, endpoints: { apns: apns.origin } };
      await expectPushError(run(iosLine(), opts, "private text"), EXIT.setup, /device ID/);
      await run(iosLine(), opts, deviceId);
      expect(JSON.parse(apns.seen[0].body)).toEqual({ ...apnsPayload("chat"), deviceId });
      expect(apns.seen[0].headers["apns-collapse-id"]).toBe("grimoire-chat-" + deviceId);
      const message = fcmMessage(ANDROID_TOKEN, "chat", deviceId).message;
      expect(message.data).toEqual({ tab: "chat", deviceId });
      expect(message.android.collapse_key).toBe("chat-" + deviceId);
    } finally {
      apns.close();
    }
  });

  test("carries only the generic text and the tab", () => {
    expect(apnsPayload("drafts")).toEqual({
      aps: { alert: { title: "Grimoire", body: "A draft is ready." }, sound: "default" },
      tab: "drafts",
    });
    expect(fcmMessage(ANDROID_TOKEN, "inbox").message).toEqual({
      token: ANDROID_TOKEN,
      notification: { title: "Grimoire", body: "Your inbox needs attention." },
      data: { tab: "inbox" },
      android: { priority: "high", ttl: "86400s", collapse_key: "inbox" },
    });
    expect(BODIES.chat).toBe("A reply is ready.");
  });
});

describe("APNs", () => {
  test("sends a signed alert and reuses the provider token", async () => {
    const apns = await apnsServer(() => [200]);
    try {
      await run(iosLine(), { configPath, now: () => NOW, endpoints: { apns: apns.origin } });
      await run(iosLine("inbox"), { configPath, now: () => NOW + 60_000, endpoints: { apns: apns.origin } });
    } finally {
      apns.close();
    }
    const [first, second] = apns.seen;
    expect(first.headers[":path"]).toBe(`/3/device/${IOS_TOKEN}`);
    expect(first.headers["apns-topic"]).toBe(BUNDLE_ID);
    expect(first.headers["apns-push-type"]).toBe("alert");
    expect(first.headers["apns-priority"]).toBe("10");
    expect(JSON.parse(first.body)).toEqual(apnsPayload("chat"));
    expect(JSON.parse(second.body).tab).toBe("inbox");

    const jwt = String(first.headers.authorization).replace(/^bearer /, "");
    const { header, claims, input, sig } = decodeJwt(jwt);
    expect(header).toEqual({ alg: "ES256", kid: "ABCDE12345" });
    expect(claims).toEqual({ iss: "TEAM123456", iat: NOW / 1000 });
    expect(verify("sha256", input, { key: ec.publicKey, dsaEncoding: "ieee-p1363" }, sig)).toBe(true);
    expect(second.headers.authorization).toBe(first.headers.authorization);
    expect((await stat(join(dir, "push-tokens.json"))).mode & 0o777).toBe(0o600);
  });

  test("signs a new provider token after 50 minutes", async () => {
    const apns = await apnsServer(() => [200]);
    try {
      await run(iosLine(), { configPath, now: () => NOW, endpoints: { apns: apns.origin } });
      await run(iosLine(), { configPath, now: () => NOW + 51 * 60_000, endpoints: { apns: apns.origin } });
    } finally {
      apns.close();
    }
    expect(apns.seen[1].headers.authorization).not.toBe(apns.seen[0].headers.authorization);
  });

  test("retries once with a fresh token when APNs says it expired", async () => {
    const apns = await apnsServer((_, n) => (n === 1 ? [403, { reason: "ExpiredProviderToken" }] : [200]));
    try {
      await run(iosLine(), { configPath, now: () => NOW, endpoints: { apns: apns.origin } });
    } finally {
      apns.close();
    }
    expect(apns.seen).toHaveLength(2);
  });

  test.each([
    [410, "Unregistered", EXIT.tokenGone, /device token is gone/],
    [400, "BadDeviceToken", EXIT.setup, /apns.environment/],
    [403, "InvalidProviderToken", EXIT.setup, /keyId/],
    [429, "TooManyRequests", EXIT.failed, /429/],
    [503, "ServiceUnavailable", EXIT.failed, /503/],
  ])("maps %i %s to an exit code", async (status, reason, code, message) => {
    const apns = await apnsServer(() => [status, { reason }]);
    try {
      await expectPushError(run(iosLine(), { configPath, now: () => NOW, endpoints: { apns: apns.origin } }), code, message);
    } finally {
      apns.close();
    }
  });

  test("reports a connection failure", async () => {
    await expectPushError(
      run(iosLine(), { configPath, now: () => NOW, endpoints: { apns: "http://127.0.0.1:1" } }),
      EXIT.failed,
      /APNs connection failed/,
    );
  });

  test("refuses a key file other users can read", async () => {
    await chmod(join(dir, "AuthKey_ABCDE12345.p8"), 0o644);
    await expectPushError(run(iosLine(), { configPath }), EXIT.setup, /chmod 600/);
  });

  test("refuses a key that isn't a P-256 key", async () => {
    await writeFile(join(dir, "AuthKey_ABCDE12345.p8"), rsa.privateKey.export({ type: "pkcs8", format: "pem" }));
    await expectPushError(run(iosLine(), { configPath }), EXIT.setup, /P-256/);
  });
});

describe("config", () => {
  test("explains a missing config", async () => {
    await expectPushError(run(iosLine(), { configPath: join(dir, "nope.json") }), EXIT.setup, /README/);
  });

  test("requires an explicit APNs environment", async () => {
    await writeConfig({ apns: { keyFile: "/x", keyId: "ABCDE12345", teamId: "TEAM123456" } });
    await expectPushError(run(iosLine(), { configPath }), EXIT.setup, /sandbox.*production/);
  });

  test("says which platform isn't set up", async () => {
    await writeConfig({});
    await expectPushError(run(iosLine(), { configPath }), EXIT.setup, /APNs isn't set up/);
    await expectPushError(run(androidLine(), { configPath }), EXIT.setup, /FCM isn't set up/);
  });
});

describe("FCM", () => {
  type Seen = { path: string; auth: string | null; body: string };
  function fcmServer(reply: (seen: Seen, sends: number) => [number, object]) {
    const seen: Seen[] = [];
    let sends = 0;
    const server = Bun.serve({
      port: 0,
      hostname: "127.0.0.1",
      async fetch(req) {
        const entry = { path: new URL(req.url).pathname, auth: req.headers.get("authorization"), body: await req.text() };
        seen.push(entry);
        if (entry.path === "/token") {
          const n = seen.filter((s) => s.path === "/token").length;
          return Response.json({ access_token: `access-${n}`, expires_in: 3600, token_type: "Bearer" });
        }
        const [status, json] = reply(entry, ++sends);
        return Response.json(json, { status });
      },
    });
    const origin = `http://127.0.0.1:${server.port}`;
    return { endpoints: { fcm: origin, oauth: `${origin}/token` }, seen, close: () => server.stop(true) };
  }

  test("signs in with the service account, sends, and reuses the access token", async () => {
    const fcm = fcmServer(() => [200, { name: "projects/grimoire-test/messages/1" }]);
    try {
      await run(androidLine(), { configPath, now: () => NOW, endpoints: fcm.endpoints });
      await run(androidLine("chat"), { configPath, now: () => NOW + 60_000, endpoints: fcm.endpoints });
    } finally {
      fcm.close();
    }
    const [token, send, send2] = fcm.seen;
    expect(fcm.seen.map((s) => s.path)).toEqual([
      "/token",
      "/v1/projects/grimoire-test/messages:send",
      "/v1/projects/grimoire-test/messages:send",
    ]);
    const form = new URLSearchParams(token.body);
    expect(form.get("grant_type")).toBe("urn:ietf:params:oauth:grant-type:jwt-bearer");
    const { header, claims, input, sig } = decodeJwt(form.get("assertion")!);
    expect(header).toEqual({ alg: "RS256", typ: "JWT" });
    expect(claims).toEqual({
      iss: "push@grimoire-test.iam.gserviceaccount.com",
      scope: "https://www.googleapis.com/auth/firebase.messaging",
      aud: "https://oauth2.googleapis.com/token",
      iat: NOW / 1000,
      exp: NOW / 1000 + 3600,
    });
    expect(verify("sha256", input, rsa.publicKey as KeyObject, sig)).toBe(true);
    expect(send.auth).toBe("Bearer access-1");
    expect(send2.auth).toBe("Bearer access-1");
    expect(JSON.parse(send.body)).toEqual(fcmMessage(ANDROID_TOKEN, "drafts"));
  });

  test("gets a new access token once when FCM returns 401", async () => {
    const fcm = fcmServer((_, n) => (n === 1 ? [401, { error: { status: "UNAUTHENTICATED" } }] : [200, {}]));
    try {
      await run(androidLine(), { configPath, now: () => NOW, endpoints: fcm.endpoints });
    } finally {
      fcm.close();
    }
    expect(fcm.seen.filter((s) => s.path === "/token")).toHaveLength(2);
    expect(fcm.seen.at(-1)!.auth).toBe("Bearer access-2");
  });

  const fcmError = (status: number, errorCode: string) => ({
    error: { status: "X", details: [{ "@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", errorCode }] },
    code: status,
  });

  test.each([
    [404, "UNREGISTERED", EXIT.tokenGone, /token is gone/],
    [403, "SENDER_ID_MISMATCH", EXIT.setup, /another Firebase project/],
    [403, "THIRD_PARTY_PERMISSION_DENIED", EXIT.setup, /Cloud Messaging API Admin/],
    [400, "INVALID_ARGUMENT", EXIT.setup, /400/],
    [503, "UNAVAILABLE", EXIT.failed, /503/],
  ])("maps %i %s to an exit code", async (status, errorCode, code, message) => {
    const fcm = fcmServer(() => [status, fcmError(status, errorCode)]);
    try {
      await expectPushError(run(androidLine(), { configPath, now: () => NOW, endpoints: fcm.endpoints }), code, message);
    } finally {
      fcm.close();
    }
  });

  test("reports a failed service account sign-in without the response body", async () => {
    const server = Bun.serve({
      port: 0,
      hostname: "127.0.0.1",
      fetch: () => Response.json({ error: "invalid_grant", error_description: "secret-ish detail" }, { status: 400 }),
    });
    try {
      const origin = `http://127.0.0.1:${server.port}`;
      const p = run(androidLine(), { configPath, now: () => NOW, endpoints: { fcm: origin, oauth: `${origin}/token` } });
      await expectPushError(p, EXIT.setup, /^Google sign-in for the service account failed: 400 \(invalid_grant\)$/);
    } finally {
      server.stop(true);
    }
  });

  test("refuses a service account file other users can read", async () => {
    await chmod(join(dir, "service-account.json"), 0o640);
    await expectPushError(run(androidLine(), { configPath }), EXIT.setup, /chmod 600/);
  });
});

describe("executable", () => {
  const script = join(import.meta.dir, "grimoire-push.ts");

  async function spawn(input: string, env: Record<string, string>, closeStdin = true) {
    const proc = Bun.spawn([script], { stdin: "pipe", stdout: "pipe", stderr: "pipe", env: { ...process.env, ...env } });
    proc.stdin.write(input);
    if (closeStdin) proc.stdin.end();
    else proc.stdin.flush();
    const code = await proc.exited;
    return { code, stdout: await new Response(proc.stdout).text(), stderr: await new Response(proc.stderr).text() };
  }

  test("exits 2 on bad input with nothing on stdout", async () => {
    const r = await spawn(`${JSON.stringify({ platform: "ios", token: IOS_TOKEN, tab: "nope" })}\n`, { GRIMOIRE_PUSH_CONFIG: configPath });
    expect(r).toEqual({ code: 2, stdout: "", stderr: "grimoire-push: tab must be inbox, drafts, or chat\n" });
  });

  test("reads one line without waiting for stdin to close", async () => {
    const r = await spawn(`${iosLine()}\n`, { GRIMOIRE_PUSH_CONFIG: join(dir, "missing.json") }, false);
    expect(r.code).toBe(2);
    expect(r.stdout).toBe("");
    expect(r.stderr).toContain("no config at");
    expect(r.stderr).not.toContain(IOS_TOKEN);
  });

  test("refuses a relative config path", async () => {
    const r = await spawn(`${iosLine()}\n`, { GRIMOIRE_PUSH_CONFIG: "push.json" });
    expect(r).toEqual({ code: 2, stdout: "", stderr: "grimoire-push: GRIMOIRE_PUSH_CONFIG must be an absolute path\n" });
  });
});
