#!/usr/bin/env bun
// Grimoire push helper. Reads one JSON line on stdin, sends one notification through APNs or FCM,
// and exits 0. Writes nothing to stdout. Setup and exit codes are in README.md.
import { createPrivateKey, sign, type KeyObject } from "node:crypto";
import { mkdir, readFile, rename, stat, writeFile } from "node:fs/promises";
import http2 from "node:http2";
import { homedir } from "node:os";
import { dirname, isAbsolute, join } from "node:path";

export const BUNDLE_ID = "dev.talix.grimoire.mobile";
export const TITLE = "Grimoire";
export const BODIES = {
  inbox: "Your inbox needs attention.",
  drafts: "A draft is ready.",
  chat: "A reply is ready.",
} as const;

export type Tab = keyof typeof BODIES;
export type Push = { platform: "ios" | "android"; token: string; tab: Tab; deviceId?: string };

export const EXIT = { sent: 0, failed: 1, setup: 2, tokenGone: 3 } as const;

export class PushError extends Error {
  constructor(
    message: string,
    readonly code: number,
  ) {
    super(message);
  }
}

const MAX_INPUT_BYTES = 8192;
const REQUEST_TIMEOUT_MS = 15_000;
// Apple rejects a provider token older than an hour and throttles refreshes more often than every 20 minutes.
const APNS_TOKEN_REUSE_S = 50 * 60;
const FCM_SCOPE = "https://www.googleapis.com/auth/firebase.messaging";
const GOOGLE_TOKEN_URL = "https://oauth2.googleapis.com/token";
const APNS_ORIGINS = {
  sandbox: "https://api.sandbox.push.apple.com",
  production: "https://api.push.apple.com",
};

export function parsePush(line: string): Push {
  let value: unknown;
  try {
    value = JSON.parse(line);
  } catch {
    throw new PushError("input is not JSON", EXIT.setup);
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new PushError("input must be a JSON object", EXIT.setup);
  }
  const extra = Object.keys(value).filter((k) => !["platform", "token", "tab"].includes(k));
  if (extra.length) throw new PushError(`unknown input field: ${extra[0]}`, EXIT.setup);
  const { platform, token, tab } = value as Record<string, unknown>;
  if (platform !== "ios" && platform !== "android") {
    throw new PushError("platform must be ios or android", EXIT.setup);
  }
  if (typeof tab !== "string" || !Object.hasOwn(BODIES, tab)) {
    throw new PushError("tab must be inbox, drafts, or chat", EXIT.setup);
  }
  if (typeof token !== "string") throw new PushError("token must be a string", EXIT.setup);
  // The APNs token goes into the request path, so only hex is allowed.
  const ok =
    platform === "ios"
      ? /^[0-9a-fA-F]{64,200}$/.test(token) && token.length % 2 === 0
      : /^[A-Za-z0-9_:.-]{20,4096}$/.test(token);
  if (!ok) throw new PushError(`token is not a valid ${platform} device token`, EXIT.setup);
  return { platform, token, tab: tab as Tab };
}

export function apnsPayload(tab: Tab, deviceId?: string) {
  return { aps: { alert: { title: TITLE, body: BODIES[tab] }, sound: "default" }, tab, ...(deviceId && { deviceId }) };
}

export function fcmMessage(token: string, tab: Tab, deviceId?: string) {
  return {
    message: {
      token,
      notification: { title: TITLE, body: BODIES[tab] },
      data: { tab, ...(deviceId && { deviceId }) },
      android: { priority: "high", ttl: "86400s", collapse_key: deviceId ? tab + "-" + deviceId : tab },
    },
  };
}

type ApnsConfig = { keyFile: string; keyId: string; teamId: string; environment: "sandbox" | "production" };
type FcmConfig = { serviceAccountFile: string };
export type Config = { apns?: ApnsConfig; fcm?: FcmConfig };

export function defaultConfigPath(env: Record<string, string | undefined> = process.env) {
  const path = env.GRIMOIRE_PUSH_CONFIG || join(homedir(), ".config", "grimoire", "push.json");
  if (!isAbsolute(path)) throw new PushError("GRIMOIRE_PUSH_CONFIG must be an absolute path", EXIT.setup);
  return path;
}

async function readPrivateFile(path: string, what: string): Promise<string> {
  if (!isAbsolute(path)) throw new PushError(`${what} must be an absolute path`, EXIT.setup);
  let mode: number;
  try {
    mode = (await stat(path)).mode;
  } catch {
    throw new PushError(`${what} not found at ${path}`, EXIT.setup);
  }
  if (mode & 0o077) throw new PushError(`${what} is readable by other users. Run: chmod 600 ${path}`, EXIT.setup);
  return readFile(path, "utf8");
}

function field(obj: Record<string, unknown>, key: string, where: string): string {
  const v = obj[key];
  if (typeof v !== "string" || !v.trim()) throw new PushError(`${where}.${key} is missing`, EXIT.setup);
  return v.trim();
}

export async function loadConfig(path: string): Promise<Config> {
  let raw: string;
  try {
    raw = await readFile(path, "utf8");
  } catch {
    throw new PushError(`no config at ${path}. See mobile/push/README.md`, EXIT.setup);
  }
  let json: Record<string, unknown>;
  try {
    json = JSON.parse(raw);
  } catch {
    throw new PushError(`config at ${path} is not valid JSON`, EXIT.setup);
  }
  const config: Config = {};
  if (json.apns && typeof json.apns === "object") {
    const a = json.apns as Record<string, unknown>;
    const environment = a.environment;
    if (environment !== "sandbox" && environment !== "production") {
      throw new PushError('apns.environment must be "sandbox" or "production"', EXIT.setup);
    }
    config.apns = {
      keyFile: field(a, "keyFile", "apns"),
      keyId: field(a, "keyId", "apns"),
      teamId: field(a, "teamId", "apns"),
      environment,
    };
    if (!/^[A-Z0-9]{10}$/.test(config.apns.keyId)) throw new PushError("apns.keyId must be 10 characters", EXIT.setup);
    if (!/^[A-Z0-9]{10}$/.test(config.apns.teamId)) throw new PushError("apns.teamId must be 10 characters", EXIT.setup);
  }
  if (json.fcm && typeof json.fcm === "object") {
    config.fcm = { serviceAccountFile: field(json.fcm as Record<string, unknown>, "serviceAccountFile", "fcm") };
  }
  return config;
}

const b64url = (data: string | Buffer) => Buffer.from(data).toString("base64url");

export function signJwt(header: object, claims: object, key: KeyObject, alg: "ES256" | "RS256"): string {
  const input = `${b64url(JSON.stringify(header))}.${b64url(JSON.stringify(claims))}`;
  // ES256 JWTs need the raw r||s signature, not DER.
  const sig =
    alg === "ES256" ? sign("sha256", Buffer.from(input), { key, dsaEncoding: "ieee-p1363" }) : sign("sha256", Buffer.from(input), key);
  return `${input}.${b64url(sig)}`;
}

type Cache = {
  apns?: { id: string; token: string; iat: number };
  fcm?: { id: string; token: string; expiresAt: number };
};

async function readCache(path: string): Promise<Cache> {
  try {
    return JSON.parse(await readFile(path, "utf8"));
  } catch {
    return {};
  }
}

async function writeCache(path: string, cache: Cache) {
  await mkdir(dirname(path), { recursive: true, mode: 0o700 });
  const tmp = `${path}.${process.pid}.tmp`;
  await writeFile(tmp, JSON.stringify(cache), { mode: 0o600 });
  await rename(tmp, path);
}

type Response = { status: number; body: string };

export function http2Post(origin: string, path: string, headers: Record<string, string>, body: string, timeoutMs: number) {
  return new Promise<Response>((resolve, reject) => {
    const client = http2.connect(origin);
    const fail = (err: Error) => {
      client.destroy();
      reject(new PushError(`APNs connection failed: ${err.message}`, EXIT.failed));
    };
    client.on("error", fail);
    const req = client.request({ ":method": "POST", ":path": path, ...headers });
    req.setTimeout(timeoutMs, () => fail(new Error("timed out")));
    let status = 0;
    const chunks: Buffer[] = [];
    req.on("response", (h) => (status = Number(h[":status"])));
    req.on("data", (c: Buffer) => chunks.push(c));
    req.on("end", () => {
      client.close();
      resolve({ status, body: Buffer.concat(chunks).toString("utf8") });
    });
    req.on("error", fail);
    req.end(body);
  });
}

export type Options = {
  configPath: string;
  cachePath?: string;
  now?: () => number;
  timeoutMs?: number;
  // Tests point these at local mock servers.
  endpoints?: { apns?: string; fcm?: string; oauth?: string };
};

async function apnsProviderToken(apns: ApnsConfig, cachePath: string, now: number, fresh: boolean) {
  const id = `${apns.teamId}.${apns.keyId}`;
  const cache = await readCache(cachePath);
  if (!fresh && cache.apns?.id === id && now - cache.apns.iat < APNS_TOKEN_REUSE_S && cache.apns.iat <= now) {
    return cache.apns.token;
  }
  const pem = await readPrivateFile(apns.keyFile, "apns.keyFile");
  let key: KeyObject;
  try {
    key = createPrivateKey(pem);
  } catch {
    throw new PushError("apns.keyFile is not a PEM private key. Use the .p8 file from Apple", EXIT.setup);
  }
  if (key.asymmetricKeyType !== "ec" || key.asymmetricKeyDetails?.namedCurve !== "prime256v1") {
    throw new PushError("apns.keyFile must be an APNs auth key (.p8, P-256)", EXIT.setup);
  }
  const token = signJwt({ alg: "ES256", kid: apns.keyId }, { iss: apns.teamId, iat: now }, key, "ES256");
  await writeCache(cachePath, { ...cache, apns: { id, token, iat: now } });
  return token;
}

function apnsReason(body: string): string {
  try {
    const reason = JSON.parse(body).reason;
    if (typeof reason === "string" && /^[A-Za-z]{1,64}$/.test(reason)) return reason;
  } catch {}
  return "no reason given";
}

async function sendApns(push: Push, config: Config, opts: Required<Omit<Options, "endpoints">> & Options) {
  const apns = config.apns;
  if (!apns) throw new PushError(`APNs isn't set up. Add an "apns" section to ${opts.configPath}`, EXIT.setup);
  const origin = opts.endpoints?.apns ?? APNS_ORIGINS[apns.environment];
  const now = Math.floor(opts.now() / 1000);
  const body = JSON.stringify(apnsPayload(push.tab, push.deviceId));
  for (let attempt = 0; ; attempt++) {
    const jwt = await apnsProviderToken(apns, opts.cachePath, now, attempt > 0);
    const res = await http2Post(
      origin,
      `/3/device/${push.token}`,
      {
        authorization: `bearer ${jwt}`,
        "apns-topic": BUNDLE_ID,
        "apns-push-type": "alert",
        "apns-priority": "10",
        "apns-expiration": String(now + 86400),
        "apns-collapse-id": `grimoire-${push.tab}${push.deviceId ? "-" + push.deviceId : ""}`,
        "content-type": "application/json",
      },
      body,
      opts.timeoutMs,
    );
    if (res.status === 200) return;
    const reason = apnsReason(res.body);
    if (res.status === 403 && reason === "ExpiredProviderToken" && attempt === 0) continue;
    if (res.status === 410) throw new PushError(`APNs says the device token is gone (${reason})`, EXIT.tokenGone);
    if (reason === "BadDeviceToken" || reason === "DeviceTokenNotForTopic") {
      throw new PushError(
        `APNs rejected the device token (${reason}). Check apns.environment matches the app build: sandbox for Xcode builds, production for TestFlight and the App Store`,
        EXIT.setup,
      );
    }
    if (res.status === 403) throw new PushError(`APNs rejected the credentials (${reason}). Check apns.keyId, apns.teamId, and apns.keyFile`, EXIT.setup);
    throw new PushError(`APNs returned ${res.status} (${reason})`, EXIT.failed);
  }
}

type ServiceAccount = { email: string; projectId: string; key: KeyObject };

async function loadServiceAccount(path: string): Promise<ServiceAccount> {
  const raw = await readPrivateFile(path, "fcm.serviceAccountFile");
  let json: Record<string, unknown>;
  try {
    json = JSON.parse(raw);
  } catch {
    throw new PushError("fcm.serviceAccountFile is not valid JSON", EXIT.setup);
  }
  if (json.type !== "service_account") {
    throw new PushError("fcm.serviceAccountFile must be a service account key from Firebase", EXIT.setup);
  }
  const email = field(json, "client_email", "service account");
  const projectId = field(json, "project_id", "service account");
  if (!/^[a-z0-9-]{4,40}$/.test(projectId)) throw new PushError("service account project_id is not valid", EXIT.setup);
  let key: KeyObject;
  try {
    key = createPrivateKey(field(json, "private_key", "service account"));
  } catch {
    throw new PushError("service account private_key is not a valid key", EXIT.setup);
  }
  if (key.asymmetricKeyType !== "rsa") throw new PushError("service account private_key must be an RSA key", EXIT.setup);
  return { email, projectId, key };
}

async function fcmAccessToken(sa: ServiceAccount, opts: Required<Omit<Options, "endpoints">> & Options, fresh: boolean) {
  const now = Math.floor(opts.now() / 1000);
  const cache = await readCache(opts.cachePath);
  if (!fresh && cache.fcm?.id === sa.email && cache.fcm.expiresAt - now > 300) return cache.fcm.token;
  const assertion = signJwt(
    { alg: "RS256", typ: "JWT" },
    { iss: sa.email, scope: FCM_SCOPE, aud: GOOGLE_TOKEN_URL, iat: now, exp: now + 3600 },
    sa.key,
    "RS256",
  );
  const res = await post(opts.endpoints?.oauth ?? GOOGLE_TOKEN_URL, opts.timeoutMs, {
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ grant_type: "urn:ietf:params:oauth:grant-type:jwt-bearer", assertion }).toString(),
  });
  let json: Record<string, unknown> = {};
  try {
    json = JSON.parse(res.body);
  } catch {}
  if (res.status !== 200 || typeof json.access_token !== "string") {
    const err = typeof json.error === "string" && /^[a-z_]{1,64}$/.test(json.error) ? json.error : "no reason given";
    throw new PushError(`Google sign-in for the service account failed: ${res.status} (${err})`, res.status >= 500 ? EXIT.failed : EXIT.setup);
  }
  const expiresIn = typeof json.expires_in === "number" ? json.expires_in : 3600;
  await writeCache(opts.cachePath, { ...cache, fcm: { id: sa.email, token: json.access_token, expiresAt: now + expiresIn } });
  return json.access_token;
}

async function post(url: string, timeoutMs: number, init: { headers: Record<string, string>; body: string }): Promise<Response> {
  try {
    const res = await fetch(url, { method: "POST", redirect: "error", ...init, signal: AbortSignal.timeout(timeoutMs) });
    return { status: res.status, body: await res.text() };
  } catch (err) {
    throw new PushError(`request to ${new URL(url).host} failed: ${(err as Error).name}`, EXIT.failed);
  }
}

function fcmErrorCode(body: string): string {
  try {
    const error = JSON.parse(body).error;
    const detail = (error?.details ?? []).find((d: { errorCode?: unknown }) => typeof d?.errorCode === "string");
    const code = detail?.errorCode ?? error?.status;
    if (typeof code === "string" && /^[A-Z_]{1,64}$/.test(code)) return code;
  } catch {}
  return "no reason given";
}

async function sendFcm(push: Push, config: Config, opts: Required<Omit<Options, "endpoints">> & Options) {
  if (!config.fcm) throw new PushError(`FCM isn't set up. Add an "fcm" section to ${opts.configPath}`, EXIT.setup);
  const sa = await loadServiceAccount(config.fcm.serviceAccountFile);
  const origin = opts.endpoints?.fcm ?? "https://fcm.googleapis.com";
  const url = `${origin}/v1/projects/${sa.projectId}/messages:send`;
  for (let attempt = 0; ; attempt++) {
    const accessToken = await fcmAccessToken(sa, opts, attempt > 0);
    const res = await post(url, opts.timeoutMs, {
      headers: { authorization: `Bearer ${accessToken}`, "content-type": "application/json" },
      body: JSON.stringify(fcmMessage(push.token, push.tab, push.deviceId)),
    });
    if (res.status === 200) return;
    const code = fcmErrorCode(res.body);
    if (res.status === 401 && attempt === 0) continue;
    if (code === "UNREGISTERED") throw new PushError("FCM says the device token is gone (UNREGISTERED)", EXIT.tokenGone);
    if (code === "SENDER_ID_MISMATCH") {
      throw new PushError("FCM says the token belongs to another Firebase project (SENDER_ID_MISMATCH)", EXIT.setup);
    }
    if (res.status === 401 || res.status === 403) {
      throw new PushError(`FCM rejected the service account (${code}). It needs the Firebase Cloud Messaging API Admin role`, EXIT.setup);
    }
    throw new PushError(`FCM returned ${res.status} (${code})`, res.status === 400 ? EXIT.setup : EXIT.failed);
  }
}

export async function run(line: string, options: Options, deviceId?: string): Promise<void> {
  const push = parsePush(line);
  if (deviceId !== undefined) {
    if (!/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(deviceId)) throw new PushError("Invalid device ID", EXIT.setup);
    push.deviceId = deviceId;
  }
  const config = await loadConfig(options.configPath);
  const opts = {
    cachePath: join(dirname(options.configPath), "push-tokens.json"),
    now: Date.now,
    timeoutMs: REQUEST_TIMEOUT_MS,
    ...options,
  };
  if (push.platform === "ios") await sendApns(push, config, opts);
  else await sendFcm(push, config, opts);
}

// Reads up to the first newline so a parent that leaves stdin open doesn't hang the helper.
async function readLine(stream: ReadableStream<Uint8Array>): Promise<string> {
  const reader = stream.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    const nl = value.indexOf(10);
    chunks.push(nl >= 0 ? value.subarray(0, nl) : value);
    size += value.length;
    if (size > MAX_INPUT_BYTES) throw new PushError("input is too long", EXIT.setup);
    if (nl >= 0) break;
  }
  reader.releaseLock();
  return Buffer.concat(chunks).toString("utf8");
}

if (import.meta.main) {
  const fail = (err: unknown) => {
    const code = err instanceof PushError ? err.code : EXIT.failed;
    const message = err instanceof PushError ? err.message : `unexpected ${(err as Error)?.name ?? "error"}`;
    process.stderr.write(`grimoire-push: ${message}\n`);
    process.exit(code);
  };
  setTimeout(() => fail(new PushError("timed out", EXIT.failed)), 2 * REQUEST_TIMEOUT_MS + 5_000).unref();
  try {
    const line = await readLine(Bun.stdin.stream());
    await run(line, { configPath: defaultConfigPath() }, process.env.GRIMOIRE_PUSH_DEVICE_ID);
    process.exit(EXIT.sent);
  } catch (err) {
    fail(err);
  }
}
