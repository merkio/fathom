// Copies the licence files of every package the built web app contains into <out>/web/.
// Used by the container image (the Dockerfile at the repository root).
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, realpathSync } from "node:fs";
import { join } from "node:path";

const out = join(process.argv[2], "web");
const root = new URL("..", import.meta.url).pathname;
const seen = new Set();

function visit(name, from) {
  // pnpm keeps a package's dependencies beside it.
  const dir = [join(from, "node_modules", name), join(from, "..", name), join(from, "..", "..", name)].find((d) =>
    existsSync(join(d, "package.json")),
  );
  if (!dir) return;
  const real = realpathSync(dir);
  const manifest = JSON.parse(readFileSync(join(real, "package.json"), "utf8"));
  const id = `${manifest.name.replace("/", "__")}-${manifest.version}`;
  if (seen.has(id)) return;
  seen.add(id);
  const to = join(out, id);
  mkdirSync(to, { recursive: true });
  cpSync(join(real, "package.json"), join(to, "package.json"));
  for (const file of readdirSync(real)) {
    if (/^(licen[sc]e|copying|notice|ofl)/i.test(file)) cpSync(join(real, file), join(to, file), { recursive: true });
  }
  for (const dependency of Object.keys(manifest.dependencies ?? {})) visit(dependency, real);
}

const manifest = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
for (const name of Object.keys(manifest.dependencies)) visit(name, root);
console.log(`licences of ${seen.size} web packages`);
