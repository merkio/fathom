// The connection editor's state (`ui/client-core/src/form.rs`).
import type { ConnectionProfile, DriverKind } from "@protocol";
import { uuid } from "@/lib/uuid";

/** Options edited through their own controls rather than the free-form box. */
const RESERVED = ["read_only", "inline_ai", "declared"];

export interface ConnectionForm {
  /** The profile being edited, if any. Keeps its id, secret reference and options. */
  base: ConnectionProfile | null;
  name: string;
  driverKind: DriverKind;
  host: string;
  port: string;
  database: string;
  username: string;
  readOnly: boolean;
  inlineAi: boolean | null;
  /** One `key=value` per line. */
  extraOptions: string;
  /** Typed text only; taken on submit and never kept in a profile. */
  password: string;
}

export function isReadOnly(profile: ConnectionProfile): boolean {
  return profile.options.read_only === "true";
}

export function isDeclared(profile: ConnectionProfile): boolean {
  return profile.options.declared === "true";
}

export function newForm(kind: DriverKind | undefined): ConnectionForm {
  return {
    base: null,
    name: "",
    driverKind: kind ?? "",
    host: "localhost",
    port: "",
    database: "",
    username: "",
    readOnly: false,
    inlineAi: null,
    extraOptions: "",
    password: "",
  };
}

function inlineAi(profile: ConnectionProfile): boolean | null {
  const value = profile.options.inline_ai;
  return value === "on" ? true : value === "off" ? false : null;
}

export function formOf(profile: ConnectionProfile): ConnectionForm {
  return {
    base: profile,
    name: profile.name,
    driverKind: profile.driver_kind,
    host: profile.host,
    port: profile.port === null ? "" : String(profile.port),
    database: profile.database ?? "",
    username: profile.username,
    readOnly: isReadOnly(profile),
    inlineAi: inlineAi(profile),
    extraOptions: Object.entries(profile.options)
      .filter(([key]) => !RESERVED.includes(key))
      .sort(([a], [b]) => (a < b ? -1 : 1))
      .map(([key, value]) => `${key}=${value}`)
      .join("\n"),
    password: "",
  };
}

/** Parses `key=value` lines. Blank lines and `#` comments are skipped. */
export function parseOptions(text: string): [string, string][] | { error: string } {
  const out: [string, string][] = [];
  for (const [index, raw] of text.split("\n").entries()) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const at = `Advanced options, line ${index + 1}`;
    const equals = line.indexOf("=");
    if (equals < 0) return { error: `${at}: expected key=value, found \`${line}\`` };
    const key = line.slice(0, equals).trim();
    if (!key) return { error: `${at}: the key is empty` };
    if (RESERVED.includes(key)) return { error: `${at}: \`${key}\` has its own control in this dialog` };
    out.push([key, line.slice(equals + 1).trim()]);
  }
  return out;
}

export function toProfile(form: ConnectionForm): ConnectionProfile | { error: string } {
  const portText = form.port.trim();
  let port: number | null = null;
  if (portText) {
    if (!/^\+?\d+$/.test(portText) || Number(portText) > 65535) {
      return { error: `\`${portText}\` is not a valid port` };
    }
    port = Number(portText);
  }
  const parsed = parseOptions(form.extraOptions);
  if ("error" in parsed) return parsed;
  const options: Record<string, string> = {};
  for (const key of RESERVED) {
    const value = form.base?.options[key];
    if (value !== undefined) options[key] = value;
  }
  for (const [key, value] of parsed) options[key] = value;
  if (form.readOnly) options.read_only = "true";
  else delete options.read_only;
  if (form.inlineAi === null) delete options.inline_ai;
  else options.inline_ai = form.inlineAi ? "on" : "off";
  return {
    id: form.base?.id ?? uuid(),
    name: form.name.trim(),
    driver_kind: form.driverKind.trim(),
    host: form.host.trim(),
    port,
    database: form.database.trim() || null,
    username: form.username.trim(),
    secret_ref: form.base?.secret_ref ?? null,
    options,
  };
}

/** The TLS choices of the engines that have them; `""` leaves the driver's default. */
export const TLS_MODES: Record<string, string[]> = {
  postgres: ["disable", "prefer", "require", "verify-ca", "verify-full"],
  mysql: ["disable", "prefer", "require", "verify-ca", "verify-full"],
  clickhouse: ["disable", "require", "verify-full"],
};

export function tlsModeOf(options: string): string {
  const parsed = parseOptions(options);
  if ("error" in parsed) return "";
  return parsed.find(([key]) => key === "sslmode")?.[1] ?? "";
}

/** The options with `sslmode` set (or removed), other lines as they were. */
export function withTlsMode(options: string, mode: string): string {
  const lines = options.split("\n").filter((line) => line.split("=")[0]?.trim() !== "sslmode");
  while (lines.length && !lines[lines.length - 1]!.trim()) lines.pop();
  if (mode) lines.push(`sslmode=${mode}`);
  return lines.join("\n");
}
