// Type-checks every golden fixture against the generated types: writes a TypeScript file with
// each fixture as a typed literal and hands it to `tsc`.
//
//   node backends/protocol/typescript/check-fixtures.mjs <path to tsc>
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync, copyFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const here = fileURLToPath(new URL(".", import.meta.url));
const tsc = process.argv[2] ?? "tsc";
const out = mkdtempSync(join(tmpdir(), "fathom-protocol-"));
try {
  copyFileSync(join(here, "protocol.ts"), join(out, "protocol.ts"));
  let source = 'import type { ClientFrame, ServerFrame } from "./protocol";\n';
  let n = 0;
  for (const [file, type] of [["client", "ClientFrame"], ["server", "ServerFrame"]]) {
    const fixtures = JSON.parse(readFileSync(join(here, "..", "fixtures", `${file}.json`), "utf8"));
    for (const [name, frame] of Object.entries(fixtures)) {
      source += `// ${file}: ${name}\nexport const f${n++}: ${type} = ${JSON.stringify(frame)};\n`;
    }
  }
  writeFileSync(join(out, "fixtures.ts"), source);
  execFileSync(tsc, ["--noEmit", "--strict", "--target", "es2022", join(out, "fixtures.ts")], {
    stdio: "inherit",
  });
  console.log(`${n} fixtures match the types`);
} finally {
  rmSync(out, { recursive: true, force: true });
}
