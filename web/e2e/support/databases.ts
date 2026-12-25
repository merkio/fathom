// Where the run's database servers are, as connection profiles.
import { randomUUID } from "node:crypto";
import type { ConnectionProfile } from "../../../backends/protocol/typescript/protocol.ts";

export const ADMIN_PASSWORD = "e2e-Admin-pw-1";
export const LIMITED_PASSWORD = "e2e-Limited-pw-1";

export type Engine = "postgres" | "mysql" | "clickhouse";

const ADMINS: Record<Engine, string> = { postgres: "postgres", mysql: "root", clickhouse: "admin" };

export function address(engine: Engine): { host: string; port: number } {
  const host = process.env[`FATHOM_E2E_${engine.toUpperCase()}_HOST`];
  const port = process.env[`FATHOM_E2E_${engine.toUpperCase()}_PORT`];
  if (!host || !port) throw new Error(`no ${engine} server: did the global setup run?`);
  return { host, port: Number(port) };
}

export interface Login {
  profile: ConnectionProfile;
  password: string;
}

export function login(
  engine: Engine,
  name: string,
  options: { limited?: boolean; database?: string | null; readOnly?: boolean } = {},
): Login {
  const { host, port } = address(engine);
  return {
    profile: {
      id: randomUUID(),
      name,
      driver_kind: engine,
      host,
      port,
      database: options.database === undefined ? "shop" : options.database,
      username: options.limited ? "limited" : ADMINS[engine],
      secret_ref: null,
      options: options.readOnly ? { read_only: "true" } : {},
    },
    password: options.limited ? LIMITED_PASSWORD : ADMIN_PASSWORD,
  };
}
