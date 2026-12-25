// The connection to fathom-server: handshake, chunked frames, reconnecting with backoff, and
// clear reasons when the server will not have us. No Vue: the stores subscribe to it.
import { PROTOCOL_VERSION, type Command, type Event, type Welcome } from "@protocol";
import { encode, Joiner } from "./frames";

export type Refusal = "token" | "version" | "other";

export type LinkState =
  | { kind: "connecting" }
  | { kind: "ready"; welcome: Welcome }
  /** Trying again after `retryInMs`. `wasReady`: there was a working connection before. */
  | { kind: "waiting"; reason: string; retryInMs: number; wasReady: boolean }
  /** The server refuses this page; trying again would not help. */
  | { kind: "refused"; refusal: Refusal; reason: string };

export interface SocketLike {
  send(data: string): void;
  close(): void;
  onopen: (() => void) | null;
  onmessage: ((event: { data: unknown }) => void) | null;
  onclose: (() => void) | null;
  onerror: (() => void) | null;
}

export interface LinkOptions {
  url: string;
  token: string;
  onState: (state: LinkState) => void;
  onEvent: (event: Event) => void;
  socket?: (url: string) => SocketLike;
  setTimer?: (run: () => void, ms: number) => unknown;
  clearTimer?: (timer: unknown) => void;
}

const FIRST_RETRY_MS = 500;
const LONGEST_RETRY_MS = 10_000;
/** How long the server has to answer the `Hello`. */
const HANDSHAKE_MS = 20_000;

/** What to tell the user for each reason the server gives. `null`: worth trying again. */
function refusalOf(reason: string): { refusal: Refusal; reason: string } | null {
  if (reason === "wrong access token") {
    return { refusal: "token", reason: "The server did not accept this access token." };
  }
  if (reason.startsWith("too many wrong access tokens")) {
    return { refusal: "token", reason: "Too many wrong access tokens. Wait a little, then try again." };
  }
  if (reason === "protocol version mismatch") {
    return {
      refusal: "version",
      reason:
        "This page and the server are different versions. Reload the page; if that does not help, the server's web files are older than the server.",
    };
  }
  return null;
}

export class Link {
  private socket: SocketLike | null = null;
  private joiner = new Joiner();
  private ready = false;
  private wasReady = false;
  private stopped = false;
  private retryMs = FIRST_RETRY_MS;
  private timer: unknown = null;
  private readonly open: (url: string) => SocketLike;
  private readonly setTimer: (run: () => void, ms: number) => unknown;
  private readonly clearTimer: (timer: unknown) => void;

  constructor(private readonly options: LinkOptions) {
    this.open = options.socket ?? ((url) => new WebSocket(url) as unknown as SocketLike);
    this.setTimer = options.setTimer ?? ((run, ms) => setTimeout(run, ms));
    this.clearTimer = options.clearTimer ?? ((t) => clearTimeout(t as ReturnType<typeof setTimeout>));
  }

  start(): void {
    this.stopped = false;
    this.connect();
  }

  /** Sends a command; `false` when there is no accepted connection (nothing is queued). */
  send(command: Command): boolean {
    if (!this.ready || !this.socket) return false;
    this.socket.send(encode({ Command: command }));
    return true;
  }

  /** Stops waiting and tries now. */
  retryNow(): void {
    if (this.stopped || this.socket) return;
    this.cancelTimer();
    this.connect();
  }

  close(): void {
    this.stopped = true;
    this.cancelTimer();
    this.drop();
  }

  private cancelTimer(): void {
    if (this.timer !== null) this.clearTimer(this.timer);
    this.timer = null;
  }

  private drop(): void {
    const socket = this.socket;
    this.socket = null;
    this.ready = false;
    this.joiner.reset();
    if (socket) {
      socket.onopen = socket.onmessage = socket.onclose = socket.onerror = null;
      socket.close();
    }
  }

  private connect(): void {
    this.options.onState({ kind: "connecting" });
    let socket: SocketLike;
    try {
      socket = this.open(this.options.url);
    } catch {
      this.lost("Could not open a connection to the server.");
      return;
    }
    this.socket = socket;
    socket.onopen = () => {
      socket.send(encode({ Hello: { version: PROTOCOL_VERSION, token: this.options.token } }));
    };
    socket.onmessage = (message) => this.receive(message.data);
    socket.onclose = () =>
      this.lost(this.ready ? "The connection to the server was lost." : "Could not reach the server.");
    socket.onerror = () => {
      // `onclose` follows and says what happened.
    };
    this.timer = this.setTimer(() => this.lost("The server did not answer."), HANDSHAKE_MS);
  }

  private lost(reason: string): void {
    this.cancelTimer();
    this.drop();
    if (this.stopped) return;
    const retryInMs = this.retryMs;
    this.retryMs = Math.min(this.retryMs * 2, LONGEST_RETRY_MS);
    this.options.onState({ kind: "waiting", reason, retryInMs, wasReady: this.wasReady });
    this.timer = this.setTimer(() => {
      this.timer = null;
      this.connect();
    }, retryInMs);
  }

  private refused(refusal: Refusal, reason: string): void {
    this.close();
    this.options.onState({ kind: "refused", refusal, reason });
  }

  private receive(data: unknown): void {
    if (typeof data !== "string") return;
    let frame;
    try {
      frame = this.joiner.push(data);
    } catch (error) {
      this.lost(error instanceof Error ? error.message : "The server sent something unexpected.");
      return;
    }
    if (frame === null || "Chunk" in frame) return;
    if ("Rejected" in frame) {
      const refusal = refusalOf(frame.Rejected.reason);
      if (refusal) this.refused(refusal.refusal, refusal.reason);
      else this.lost(`The server refused the connection: ${frame.Rejected.reason}`);
      return;
    }
    if ("Welcome" in frame) {
      if (frame.Welcome.version !== PROTOCOL_VERSION) {
        const mismatch = refusalOf("protocol version mismatch")!;
        this.refused(mismatch.refusal, mismatch.reason);
        return;
      }
      this.cancelTimer();
      this.ready = true;
      this.wasReady = true;
      this.retryMs = FIRST_RETRY_MS;
      this.options.onState({ kind: "ready", welcome: frame.Welcome });
      return;
    }
    if (this.ready) this.options.onEvent(frame.Event);
  }
}
