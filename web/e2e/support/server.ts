// The real fathom-server over a fresh data directory, serving the built web app: the built
// binary, or the container image when FATHOM_E2E_IMAGE names one.
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { CLI, IMAGE } from "./tools.ts";

const root = fileURLToPath(new URL("../../..", import.meta.url));
const binary = process.env.FATHOM_SERVER_BIN ?? join(root, "target/debug/fathom-server");
const dist = join(root, "web/dist");

export class Server {
  readonly token = "e2e-token-5f0c";
  private child: ChildProcess | null = null;
  private address = "127.0.0.1:0";
  private readonly name = `fathom-e2e-${randomUUID().slice(0, 8)}`;
  /** What the server printed, for a failing test. */
  log = "";

  private constructor(
    readonly data: string,
    private readonly env: Record<string, string>,
  ) {}

  static async start(config = "", env: Record<string, string> = {}): Promise<Server> {
    for (const needed of IMAGE ? [] : [binary, join(dist, "index.html")]) {
      if (!existsSync(needed)) throw new Error(`${needed} is missing: build the server and the web app first`);
    }
    const data = await mkdtemp(join(tmpdir(), "fathom-e2e-"));
    await writeFile(join(data, "fathom.toml"), config);
    const server = new Server(data, env);
    await server.launch();
    return server;
  }

  get origin(): string {
    return `http://${this.address}`;
  }

  get url(): string {
    return `${this.origin}/#token=${this.token}`;
  }

  async launch(): Promise<void> {
    const child = IMAGE ? this.container() : this.binary();
    this.child = child;
    const lines = createInterface({ input: child.stderr! });
    await new Promise<void>((resolve, reject) => {
      child.once("exit", (code) => reject(new Error(`the server ended (${code}): ${this.log}`)));
      lines.on("line", (line) => {
        this.log = `${this.log}${line}\n`.slice(-20_000);
        const printed = /^Fathom server: http:\/\/([^/]+)\//.exec(line);
        if (printed?.[1]) {
          this.address = printed[1];
          resolve();
        }
      });
    });
  }

  private binary(): ChildProcess {
    return spawn(binary, [], {
      env: {
        PATH: process.env.PATH ?? "",
        HOME: this.data,
        FATHOM_DATA_DIR: this.data,
        FATHOM_CONFIG: join(this.data, "fathom.toml"),
        FATHOM_SECRET_STORE: "memory",
        FATHOM_SERVER_TOKEN: this.token,
        FATHOM_SERVER_BIND: this.address,
        FATHOM_WEB_DIR: dist,
        ...this.env,
      },
      stdio: ["ignore", "ignore", "pipe"],
    });
  }

  /** As the README runs it, on the host's network to reach the test's databases. */
  private container(): ChildProcess {
    const env = {
      FATHOM_SERVER_TOKEN: this.token,
      FATHOM_SERVER_BIND: this.address,
      ...this.env,
    };
    const args = ["run", "--rm", "--name", this.name, "--network=host", "--read-only", "--tmpfs", "/tmp"];
    args.push("-v", `${join(this.data, "fathom.toml")}:/etc/fathom/fathom.toml:ro,z`);
    for (const [key, value] of Object.entries(env)) args.push("-e", `${key}=${value}`);
    return spawn(CLI, [...args, IMAGE], { stdio: ["ignore", "ignore", "pipe"] });
  }

  /** Kills the process, as a crash would; `launch` brings it back on the same port. */
  async kill(): Promise<void> {
    const child = this.child;
    this.child = null;
    if (!child || child.exitCode !== null) return;
    if (IMAGE) spawnSync(CLI, ["rm", "-f", "--volumes", this.name], { stdio: "ignore" });
    const ended = new Promise((resolve) => child.once("exit", resolve));
    child.kill("SIGKILL");
    await ended;
  }

  async stop(): Promise<void> {
    await this.kill();
    await rm(this.data, { recursive: true, force: true });
  }
}
