// The dump tools the server runs for backups: from the database servers' own images, so that
// nothing has to be installed. The container image of Fathom brings its own.
import { homedir } from "node:os";

/** Set to run the server from this container image instead of the built binary. */
export const IMAGE = process.env.FATHOM_E2E_IMAGE ?? "";
export const CLI = process.env.FATHOM_E2E_CONTAINER_CLI ?? "docker";

function tool(image: string, password: string, program: string): string {
  // The server has a home of its own; the container command needs ours.
  const runtime = process.env.XDG_RUNTIME_DIR ? [`XDG_RUNTIME_DIR=${process.env.XDG_RUNTIME_DIR}`] : [];
  const words = ["env", `HOME=${homedir()}`, ...runtime, CLI, "run", "--rm", "-i", "--init"];
  words.push("--network=host", "-e", password, image, program);
  return `${program.replace("-", "_")} = ${JSON.stringify(words)}`;
}

/** `[backup.tools]` for the server's `fathom.toml`. */
export function toolsConfig(): string {
  if (IMAGE) return "";
  const postgres = "docker.io/library/postgres:18";
  const mysql = "docker.io/library/mysql:8.4";
  return [
    "[backup.tools]",
    ...["pg_dump", "pg_restore", "psql"].map((p) => tool(postgres, "PGPASSWORD", p)),
    ...["mysqldump", "mysql"].map((p) => tool(mysql, "MYSQL_PWD", p)),
    "",
  ].join("\n");
}
