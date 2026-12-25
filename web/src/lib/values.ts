// How a result cell reads, the same as `domain::Value::display`.
import type { Float, Value } from "@protocol";

export type ValueKind =
  | "null"
  | "bool"
  | "number"
  | "text"
  | "bytes"
  | "temporal"
  | "json";

export function isNull(value: Value): value is "Null" {
  return value === "Null";
}

export function kindOf(value: Value): ValueKind {
  if (value === "Null") return "null";
  if ("Bool" in value) return "bool";
  if ("Int" in value || "Float" in value || "Decimal" in value) return "number";
  if ("Bytes" in value) return "bytes";
  if ("Temporal" in value) return "temporal";
  if ("Json" in value) return "json";
  return "text";
}

/** Rust writes floats without exponents (`1e21` as all its digits). */
export function floatText(value: Float): string {
  if (typeof value === "string") {
    return value === "Infinity" ? "inf" : value === "-Infinity" ? "-inf" : value;
  }
  if (Object.is(value, -0)) return "-0";
  const text = String(value);
  const exponent = /^(-?)(\d)(?:\.(\d+))?e([+-]\d+)$/.exec(text);
  if (!exponent) return text;
  const [, sign = "", first = "", rest = "", power = "0"] = exponent;
  const digits = first + rest;
  const point = 1 + Number(power);
  if (point <= 0) return `${sign}0.${"0".repeat(-point)}${digits}`;
  if (point >= digits.length) return sign + digits + "0".repeat(point - digits.length);
  return `${sign}${digits.slice(0, point)}.${digits.slice(point)}`;
}

export function byteLength(base64: string): number {
  const padding = base64.endsWith("==") ? 2 : base64.endsWith("=") ? 1 : 0;
  return (base64.length / 4) * 3 - padding;
}

export function display(value: Value): string {
  if (value === "Null") return "NULL";
  if ("Bool" in value) return String(value.Bool);
  if ("Int" in value) return value.Int;
  if ("Float" in value) return floatText(value.Float);
  if ("Decimal" in value) return value.Decimal;
  if ("Text" in value) return value.Text;
  if ("Bytes" in value) return `<${byteLength(value.Bytes)} bytes>`;
  if ("Temporal" in value) return value.Temporal;
  return value.Json;
}

/** Offsets, hex and printable characters, 16 bytes a line, of at most `limit` bytes. */
export function hexDump(base64: string, limit = 4096): string {
  const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
  const lines: string[] = [];
  for (let at = 0; at < Math.min(bytes.length, limit); at += 16) {
    const row = [...bytes.slice(at, Math.min(at + 16, limit))];
    const hex = row.map((b) => b.toString(16).padStart(2, "0")).join(" ");
    const text = row.map((b) => (b >= 0x20 && b < 0x7f ? String.fromCharCode(b) : ".")).join("");
    lines.push(`${at.toString(16).padStart(8, "0")}  ${hex.padEnd(47)}  ${text}`);
  }
  if (bytes.length > limit) lines.push(`... ${bytes.length - limit} more bytes`);
  return lines.join("\n");
}
