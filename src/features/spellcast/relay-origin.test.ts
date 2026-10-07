// @vitest-environment node
import { afterEach, beforeEach, expect, it, vi } from "vitest";
// The deployed Worker is JavaScript; exercise its actual upgrade method.
// @ts-expect-error Worker has no declaration file
import { Relay } from "../../../deploy/worker/src/index.js";

const RealResponse = globalThis.Response;
const frames: unknown[] = [];
class Socket {
  static OPEN = 1;
  readyState = 1;
  accept = vi.fn();
  send = (text: string) => frames.push(JSON.parse(text));
  addEventListener = vi.fn();
}
beforeEach(() => {
  frames.length = 0;
  vi.stubGlobal("WebSocket", Socket);
  vi.stubGlobal("WebSocketPair", class { 0 = new Socket(); 1 = new Socket(); });
  vi.stubGlobal("Response", class {
    constructor(body: BodyInit | null, options: ResponseInit & { webSocket?: unknown }) {
      if (options.status === 101) return { status: 101, webSocket: options.webSocket };
      return new RealResponse(body, options);
    }
  });
});
afterEach(() => vi.unstubAllGlobals());

it("rejects missing, null, foreign and forged forwarded Origins before accepting a socket", () => {
  const relay = new Relay(); relay.agent = new Socket();
  for (const origin of [undefined, "null", "https://evil.invalid", "https://relay.example/"]) {
    const headers: Record<string, string> = { "x-forwarded-origin": "https://relay.example", "x-ccgui-via": "relay" };
    if (origin) headers.Origin = origin;
    expect(relay.tunnelSocket(new Request("https://relay.example/ws", { headers })).status).toBe(403);
    expect(relay.streams.size).toBe(0);
    expect(frames).toHaveLength(0);
  }
});

it("forwards the actual browser Origin and cookie in the socket open frame", () => {
  const relay = new Relay(); relay.agent = new Socket();
  const response = relay.tunnelSocket(new Request("https://relay.example/ws?token=synthetic", {
    headers: { Origin: "https://relay.example", Cookie: "ccgui_device=synthetic", Host: "forged.invalid", "x-forwarded-origin": "https://evil.invalid" },
  }));
  expect(response.status).toBe(101);
  expect(frames).toHaveLength(1);
  expect(frames[0]).toMatchObject({ t: "open", ws: true, path: "/ws?token=synthetic", headers: { origin: "https://relay.example", cookie: "ccgui_device=synthetic" } });
  expect((frames[0] as { headers: Record<string,string> }).headers.host).toBeUndefined();
});
