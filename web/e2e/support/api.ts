// A front end written by hand: sends the protocol's messages, to set a test up or to try what
// the pages would never send.
import { randomUUID } from "node:crypto";
import type {
  Command,
  Event,
  QueryResult,
  ServerFrame,
  Welcome,
} from "../../../backends/protocol/typescript/protocol.ts";
import { PROTOCOL_VERSION } from "../../../backends/protocol/typescript/protocol.ts";
import type { Login } from "./databases.ts";
import type { Server } from "./server.ts";

export class Api {
  private events: Event[] = [];
  private waiting: (() => void) | null = null;
  private pieces = "";
  welcome!: Welcome;

  private constructor(private readonly socket: WebSocket) {}

  static async connect(server: Server): Promise<Api> {
    const socket = new WebSocket(`${server.origin.replace("http", "ws")}/ws`);
    const api = new Api(socket);
    await new Promise<void>((resolve, reject) => {
      socket.onerror = () => reject(new Error("could not connect"));
      socket.onopen = () =>
        socket.send(JSON.stringify({ Hello: { version: PROTOCOL_VERSION, token: server.token } }));
      socket.onmessage = (message) => {
        const frame = api.receive(String(message.data));
        if (frame && "Welcome" in frame) {
          api.welcome = frame.Welcome;
          resolve();
        } else if (frame && "Rejected" in frame) {
          reject(new Error(frame.Rejected.reason));
        } else if (frame && "Event" in frame) {
          api.events.push(frame.Event);
          api.waiting?.();
        }
      };
    });
    return api;
  }

  private receive(text: string): ServerFrame | null {
    const frame = JSON.parse(text) as ServerFrame;
    if (!("Chunk" in frame)) return frame;
    this.pieces += frame.Chunk.part;
    if (!frame.Chunk.last) return null;
    const joined = JSON.parse(this.pieces) as ServerFrame;
    this.pieces = "";
    return joined;
  }

  send(command: Command): void {
    this.socket.send(JSON.stringify({ Command: command }));
  }

  /** The next event of this name (that `matches`). */
  async event<T = unknown>(name: string, matches: (body: T) => boolean = () => true): Promise<T> {
    for (;;) {
      const body = (e: Event) => (e as unknown as Record<string, T>)[name]!;
      const at = this.events.findIndex((e) => typeof e === "object" && name in e && matches(body(e)));
      if (at >= 0) return body(this.events.splice(at, 1)[0]!);
      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error(`no ${name} event`)), 30_000);
        this.waiting = () => {
          clearTimeout(timer);
          this.waiting = null;
          resolve();
        };
      });
    }
  }

  async save({ profile, password }: Login): Promise<string> {
    this.send({ SaveConnection: { profile, password } });
    const saved = await this.event<{ Ok?: { id: string }; Err?: string }>("Saved");
    if (!saved.Ok) throw new Error(saved.Err);
    return saved.Ok.id;
  }

  async open(connection: string): Promise<number> {
    this.send({ Connect: connection });
    const done = await this.event<{ result: { Ok?: number; Err?: string } }>("Connected");
    if (done.result.Ok === undefined) throw new Error(done.result.Err);
    return done.result.Ok;
  }

  /** Runs statements one by one in the connection's default database. */
  async execute(connection: string, ...statements: string[]): Promise<QueryResult> {
    const session = await this.open(connection);
    let last: QueryResult | undefined;
    for (const text of statements) {
      const tab = Math.floor(Math.random() * 1e9);
      this.send({ Execute: { tab, session, connection, text } });
      const done = await this.event<{ tab: number; result: { Ok?: QueryResult; Err?: string } }>(
        "QueryFinished",
        (e) => e.tab === tab,
      );
      if (!done.result.Ok) throw new Error(done.result.Err);
      last = done.result.Ok;
    }
    this.send({ Disconnect: session });
    await this.event("Disconnected");
    return last!;
  }

  close(): void {
    this.socket.close();
  }
}

export const unique = (prefix: string) => `${prefix}_${randomUUID().replaceAll("-", "").slice(0, 10)}`;
