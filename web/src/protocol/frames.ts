// Frames as text, and the pieces of large ones. No Vue, no socket.
import type { ClientFrame, Command, Event, ServerFrame } from "@protocol";

/** The variant names of an externally tagged union. */
export type TagOf<T> = T extends string ? T : T extends object ? keyof T & string : never;
/** What the variant `K` carries (`null` for a variant without content). */
export type BodyOf<T, K extends string> = T extends object
  ? K extends keyof T
    ? T[K]
    : never
  : T extends K
    ? null
    : never;

export type EventName = TagOf<Event>;
export type CommandName = TagOf<Command>;
export type EventHandlers = { [K in EventName]?: (body: BodyOf<Event, K>) => void };

export function tag<T extends Command | Event>(message: T): TagOf<T> {
  return (typeof message === "string" ? message : Object.keys(message)[0]) as TagOf<T>;
}

/** What a command or event of the given name carries, or `undefined` if it is another one. */
export function bodyOf<T extends Command | Event, K extends TagOf<T>>(
  message: T,
  name: K,
): BodyOf<T, K> | undefined {
  if (typeof message === "string") return (message === name ? null : undefined) as BodyOf<T, K>;
  return (message as Record<string, unknown>)[name] as BodyOf<T, K> | undefined;
}

/** Calls the handler for the event's variant; events without one are ignored. */
export function dispatch(event: Event, handlers: EventHandlers): void {
  const name = tag(event);
  const handler = handlers[name] as ((body: unknown) => void) | undefined;
  handler?.(bodyOf(event, name));
}

export function encode(frame: ClientFrame): string {
  return JSON.stringify(frame);
}

export class FrameError extends Error {}

/** The most a frame in pieces may add up to (UTF-16 units; the server stops at 1 GiB). */
const MAX_JOINED = 512 * 1024 * 1024;

function decode(text: string): ServerFrame {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    throw new FrameError("the server sent something that is not JSON");
  }
  if (typeof value !== "object" || value === null) {
    throw new FrameError("the server sent an unknown message");
  }
  const [name] = Object.keys(value);
  if (name !== "Welcome" && name !== "Rejected" && name !== "Event" && name !== "Chunk") {
    throw new FrameError("the server sent an unknown message");
  }
  return value as ServerFrame;
}

/** Joins the pieces of large frames. Whole frames may arrive between the pieces. */
export class Joiner {
  private parts: string[] = [];
  private length = 0;

  /** The next frame, or `null` while it is still in pieces. */
  push(text: string): ServerFrame | null {
    const frame = decode(text);
    if (!("Chunk" in frame)) return frame;
    const { part, last } = frame.Chunk;
    this.length += part.length;
    if (this.length > MAX_JOINED) {
      this.reset();
      throw new FrameError("a message of the server is too large");
    }
    this.parts.push(part);
    if (!last) return null;
    const joined = decode(this.parts.join(""));
    this.reset();
    if ("Chunk" in joined) throw new FrameError("a piece inside a piece");
    return joined;
  }

  reset(): void {
    this.parts = [];
    this.length = 0;
  }
}
