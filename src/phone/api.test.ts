import { afterEach, beforeEach, expect, test } from "bun:test";

// The native bridge registers window callbacks when the API module loads.
const realWindow = globalThis.window;
Object.assign(globalThis, { window: {} });
const { companion, Refused, saveToken, token, Unauthorized } = await import("./api");

const realFetch = globalThis.fetch;
let answer: { status: number; body: unknown };

beforeEach(() => {
  const saved = new Map<string, string>();
  const localStorage = { getItem: (k: string) => saved.get(k) ?? null, setItem: (k: string, v: string) => void saved.set(k, v), removeItem: (k: string) => void saved.delete(k) };
  Object.assign(globalThis, { window: { localStorage }, fetch: async () => Response.json(answer.body, { status: answer.status }) });
  saveToken("secret");
});
afterEach(() => {
  globalThis.fetch = realFetch;
  if (realWindow) globalThis.window = realWindow;
  else Reflect.deleteProperty(globalThis, "window");
});

test("only a Mac that says it removed this phone ends the pairing", async () => {
  let unpaired = 0;
  const api = companion(undefined, () => unpaired++);
  answer = { status: 401, body: { error: "This phone isn't paired." } };
  await expect(api.hello()).rejects.toThrow(Refused);
  expect([token(), unpaired]).toEqual(["secret", 0]);

  // The same session works again once the right Mac answers.
  answer = { status: 200, body: { mac: "Studio" } };
  expect((await api.hello()).mac).toBe("Studio");

  answer = { status: 401, body: { error: "This phone isn't paired.", removed: true } };
  await expect(api.hello()).rejects.toThrow(Unauthorized);
  expect([token(), unpaired]).toEqual([null, 1]);
});

test("unpairing from the phone works even when the Mac refuses it", async () => {
  answer = { status: 401, body: { error: "This phone isn't paired." } };
  await expect(companion().unpair()).rejects.toThrow(Unauthorized);
  expect(token()).toBeNull();
});
