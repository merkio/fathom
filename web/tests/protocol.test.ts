// The connection layer against the golden frames of `backends/protocol/fixtures`.
import type { Command, Event, ServerFrame } from "@protocol";
import { PROTOCOL_VERSION } from "@protocol";
import { describe, expect, it } from "vitest";
import client from "@fixtures/client.json";
import server from "@fixtures/server.json";
import { dispatch, encode, FrameError, Joiner, tag, type EventHandlers } from "@/protocol/frames";
import { Link, type LinkState, type SocketLike } from "@/protocol/link";
import { takeToken, type TokenEnvironment } from "@/protocol/token";
import { byteLength, display, floatText, hexDump } from "@/lib/values";

const frames = Object.entries(server) as unknown as [string, ServerFrame][];
const welcome = (server.Welcome as unknown as ServerFrame & { Welcome: { version: number } });

describe("frames", () => {
  it("decodes every golden server frame", () => {
    const joiner = new Joiner();
    for (const [name, frame] of frames) {
      if ("Chunk" in frame) continue;
      expect(joiner.push(JSON.stringify(frame)), name).toEqual(sameNumbers(frame));
    }
  });

  // JSON.stringify writes -0.0 as 0; the two are equal to every database.
  const sameNumbers = (value: unknown) => JSON.parse(JSON.stringify(value)) as unknown;

  it("writes the golden client frames", () => {
    expect(encode({ Hello: { version: PROTOCOL_VERSION, token: "example-token" } })).toBe(
      JSON.stringify(client.Hello),
    );
    for (const [name, frame] of Object.entries(client)) {
      expect(JSON.parse(encode(frame as never)), name).toEqual(sameNumbers(frame));
    }
  });

  it("joins pieces, letting whole frames in between", () => {
    const event: ServerFrame = { Event: { Notice: { Ok: "é😀\"\\".repeat(50) } } };
    const text = JSON.stringify(event);
    const chunk = (part: string, last: boolean) => JSON.stringify({ Chunk: { part, last } });
    const joiner = new Joiner();
    expect(joiner.push(chunk(text.slice(0, 40), false))).toBeNull();
    expect(joiner.push(JSON.stringify({ Rejected: { reason: "x" } }))).toEqual({
      Rejected: { reason: "x" },
    });
    expect(joiner.push(chunk(text.slice(40), true))).toEqual(event);
  });

  it("rejects what is not a frame", () => {
    for (const bad of ["", "nonsense", "3", "{\"Nope\":1}", "{\"Chunk\":{\"part\":\"{\\\"Chunk\\\":{}}\",\"last\":true}}"]) {
      expect(() => new Joiner().push(bad), bad).toThrow(FrameError);
    }
  });

  it("dispatches every event by its name", () => {
    const events = frames.flatMap(([, f]) => ("Event" in f ? [f.Event] : []));
    expect(events.length).toBeGreaterThan(30);
    const seen: string[] = [];
    const handlers = new Proxy({} as EventHandlers, {
      get: (_, name: string) => () => seen.push(name),
    });
    for (const event of events) dispatch(event, handlers);
    expect(seen).toEqual(events.map((e: Event) => tag(e)));
  });
});

class FakeSocket implements SocketLike {
  sent: string[] = [];
  closed = false;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  send(data: string) {
    this.sent.push(data);
  }
  close() {
    this.closed = true;
  }
  say(frame: unknown) {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }
}

function link() {
  const sockets: FakeSocket[] = [];
  const states: LinkState[] = [];
  const events: Event[] = [];
  const timers = new Map<number, { run: () => void; ms: number }>();
  let next = 1;
  const it = new Link({
    url: "ws://test/ws",
    token: "secret",
    onState: (s) => states.push(s),
    onEvent: (e) => events.push(e),
    socket: () => {
      const s = new FakeSocket();
      sockets.push(s);
      return s;
    },
    setTimer: (run, ms) => {
      timers.set(next, { run, ms });
      return next++;
    },
    clearTimer: (t) => timers.delete(t as number),
  });
  /** Runs the one pending timer and returns its delay. */
  const tick = () => {
    const [id, timer] = [...timers][0]!;
    timers.delete(id);
    timer.run();
    return timer.ms;
  };
  it.start();
  return { it, sockets, states, events, tick, timers, socket: () => sockets[sockets.length - 1]! };
}

describe("the connection", () => {
  it("says hello, waits for the welcome, then passes commands and events", () => {
    const t = link();
    const command: Command = "LoadConnections";
    expect(t.it.send(command)).toBe(false);
    t.socket().onopen?.();
    expect(t.socket().sent).toEqual([
      JSON.stringify({ Hello: { version: PROTOCOL_VERSION, token: "secret" } }),
    ]);
    t.socket().say(welcome);
    expect(t.states.at(-1)?.kind).toBe("ready");
    expect(t.timers.size).toBe(0);
    expect(t.it.send(command)).toBe(true);
    expect(t.socket().sent.at(-1)).toBe("{\"Command\":\"LoadConnections\"}");
    t.socket().say({ Event: { Disconnected: 3 } });
    expect(t.events).toEqual([{ Disconnected: 3 }]);
  });

  it.each([
    ["wrong access token", "token"],
    ["too many wrong access tokens; try again later", "token"],
    ["protocol version mismatch", "version"],
  ])("gives up and says why on `%s`", (reason, refusal) => {
    const t = link();
    t.socket().onopen?.();
    t.socket().say({ Rejected: { reason } });
    expect(t.states.at(-1)).toMatchObject({ kind: "refused", refusal });
    expect(t.socket().closed).toBe(true);
    expect(t.timers.size).toBe(0);
  });

  it("notices a server of another version", () => {
    const t = link();
    t.socket().say({ Welcome: { ...welcome.Welcome, version: PROTOCOL_VERSION + 1 } });
    expect(t.states.at(-1)).toMatchObject({ kind: "refused", refusal: "version" });
  });

  it("tries again with growing pauses, and starts over once accepted", () => {
    const t = link();
    const pauses: number[] = [];
    for (let i = 0; i < 7; i++) {
      t.socket().onclose?.();
      pauses.push(t.tick());
    }
    expect(pauses).toEqual([500, 1000, 2000, 4000, 8000, 10000, 10000]);
    expect(t.states.at(-2)).toMatchObject({ kind: "waiting", wasReady: false });
    t.socket().say(welcome);
    t.socket().onclose?.();
    expect(t.states.at(-1)).toMatchObject({ kind: "waiting", retryInMs: 500, wasReady: true });
    expect(t.it.send("LoadConnections")).toBe(false);
    t.it.retryNow();
    expect(t.states.at(-1)?.kind).toBe("connecting");
  });

  it("gives up on a silent server, and on a garbled one", () => {
    const t = link();
    t.tick(); // the handshake timeout
    expect(t.states.at(-1)).toMatchObject({ kind: "waiting" });
    t.tick();
    t.socket().onmessage?.({ data: "garbage" });
    expect(t.states.at(-1)).toMatchObject({ kind: "waiting" });
  });

  it("stops when closed", () => {
    const t = link();
    t.it.close();
    expect(t.socket().closed).toBe(true);
    expect(t.timers.size).toBe(0);
  });
});

function environment(hash: string, stored: string | null = null) {
  const items = new Map<string, string>(stored ? [["fathom.token", stored]] : []);
  const replaced: string[] = [];
  const env: TokenEnvironment = {
    location: { hash, pathname: "/", search: "" },
    history: { replaceState: (_d, _t, url) => replaced.push(url) },
    storage: {
      getItem: (k) => items.get(k) ?? null,
      setItem: (k, v) => void items.set(k, v),
      removeItem: (k) => void items.delete(k),
    },
  };
  return { env, items, replaced };
}

describe("the token", () => {
  it("is taken from the address, removed from it and kept", () => {
    const e = environment("#token=abc%2B1");
    expect(takeToken(e.env)).toBe("abc+1");
    expect(e.replaced).toEqual(["/"]);
    expect(e.items.get("fathom.token")).toBe("abc+1");
  });

  it("comes from the tab's storage after a reload", () => {
    const e = environment("", "kept");
    expect(takeToken(e.env)).toBe("kept");
    expect(e.replaced).toEqual([]);
  });

  it("is absent otherwise", () => {
    expect(takeToken(environment("#other=1").env)).toBeNull();
  });
});

describe("values", () => {
  it("read as the desktop shows them", () => {
    expect(display("Null")).toBe("NULL");
    expect(display({ Int: "-9223372036854775808" })).toBe("-9223372036854775808");
    expect(display({ Decimal: "0.1000000000000000000000000001" })).toBe("0.1000000000000000000000000001");
    expect(display({ Text: "" })).toBe("");
    expect(display({ Bytes: "AAECAw==" })).toBe("<4 bytes>");
    expect(floatText(1e21)).toBe("1000000000000000000000");
    expect(floatText(1.5e-7)).toBe("0.00000015");
    expect(floatText(-0)).toBe("-0");
    expect(floatText("-Infinity")).toBe("-inf");
    expect(floatText("NaN")).toBe("NaN");
    expect(byteLength("")).toBe(0);
    expect(hexDump("aGk=")).toContain("68 69");
    expect(hexDump("aGk=")).toContain("hi");
  });
});
