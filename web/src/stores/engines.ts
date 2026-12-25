// The completion engines, kept outside reactive state: one per open session (its schema indexed
// once per load) and one per database kind for text without a session.
import type { DialectInfo } from "@protocol";
import { createEngine, type Engine } from "@/sql/engine";

const sessions = new Map<number, Engine>();
const kinds = new Map<string, Engine>();

export function openEngine(session: number, dialect: DialectInfo): Engine {
  closeEngine(session);
  const engine = createEngine(dialect);
  sessions.set(session, engine);
  return engine;
}

export function engineOf(session: number | null): Engine | undefined {
  return session === null ? undefined : sessions.get(session);
}

export function closeEngine(session: number): void {
  sessions.get(session)?.free();
  sessions.delete(session);
}

export function closeAllEngines(): void {
  for (const session of [...sessions.keys()]) closeEngine(session);
}

/** An engine with the dialect and no schema. */
export function dialectEngine(dialect: DialectInfo): Engine {
  const key = JSON.stringify(dialect);
  let engine = kinds.get(key);
  if (!engine) {
    engine = createEngine(dialect);
    kinds.set(key, engine);
  }
  return engine;
}
