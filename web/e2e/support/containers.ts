// The database servers of one run: started once, seeded, and removed afterwards.
import { GenericContainer, Wait, type StartedTestContainer } from "testcontainers";
import { ADMIN_PASSWORD, LIMITED_PASSWORD } from "./databases.ts";
import { BUCKET, S3_KEY, S3_SECRET } from "./s3.ts";
import { clickhouseSeed, mysqlSeed, postgresSeed, postgresShopSeed, postgresWideSeed } from "./seed.ts";

const IMAGES = {
  postgres: "docker.io/library/postgres:18",
  mysql: "docker.io/library/mysql:8.4",
  clickhouse: "docker.io/clickhouse/clickhouse-server:latest",
  seaweedfs: "docker.io/chrislusf/seaweedfs:latest",
};

const SCRIPT = "/tmp/seed.sql";

/** Runs a seed script with the image's own client. Without a shell: not every image has one. */
async function run(container: StartedTestContainer, command: string[], script: string): Promise<void> {
  await container.copyContentToContainer([{ content: script, target: SCRIPT }]);
  const result = await container.exec(command);
  if (result.exitCode !== 0) throw new Error(`seeding failed: ${result.output.slice(-2000)}`);
}

function publish(name: string, container: StartedTestContainer, port: number): void {
  process.env[`FATHOM_E2E_${name}_HOST`] = container.getHost();
  process.env[`FATHOM_E2E_${name}_PORT`] = String(container.getMappedPort(port));
}

async function postgres(): Promise<StartedTestContainer> {
  const c = await new GenericContainer(IMAGES.postgres)
    .withEnvironment({ POSTGRES_PASSWORD: ADMIN_PASSWORD })
    .withExposedPorts(5432)
    // Over TCP, which the server only listens on once it has finished initialising.
    .withWaitStrategy(Wait.forSuccessfulCommand("pg_isready -h 127.0.0.1 -U postgres"))
    .withStartupTimeout(180_000)
    .start();
  const psql = (database: string) =>
    ["psql", "-v", "ON_ERROR_STOP=1", "-q", "-U", "postgres", "-d", database, "-f", SCRIPT];
  await run(c, psql("postgres"), postgresSeed(LIMITED_PASSWORD));
  await run(c, psql("shop"), postgresShopSeed());
  await run(c, psql("wide"), postgresWideSeed());
  publish("POSTGRES", c, 5432);
  return c;
}

async function mysql(): Promise<StartedTestContainer> {
  const c = await new GenericContainer(IMAGES.mysql)
    .withEnvironment({ MYSQL_ROOT_PASSWORD: ADMIN_PASSWORD })
    .withExposedPorts(3306)
    .withWaitStrategy(
      Wait.forSuccessfulCommand(`mysql -h 127.0.0.1 -uroot -p${ADMIN_PASSWORD} -e 'select 1'`),
    )
    .withStartupTimeout(180_000)
    .start();
  await run(c, ["mysql", "-uroot", `-p${ADMIN_PASSWORD}`, "-e", `source ${SCRIPT}`], mysqlSeed(LIMITED_PASSWORD));
  publish("MYSQL", c, 3306);
  return c;
}

async function clickhouse(): Promise<StartedTestContainer> {
  const c = await new GenericContainer(IMAGES.clickhouse)
    .withEnvironment({
      CLICKHOUSE_USER: "admin",
      CLICKHOUSE_PASSWORD: ADMIN_PASSWORD,
      CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT: "1",
    })
    .withExposedPorts(8123)
    .withWaitStrategy(Wait.forHttp("/ping", 8123))
    .withStartupTimeout(180_000)
    .start();
  await run(
    c,
    ["clickhouse", "client", "--user", "admin", "--password", ADMIN_PASSWORD, "--queries-file", SCRIPT],
    clickhouseSeed(LIMITED_PASSWORD),
  );
  publish("CLICKHOUSE", c, 8123);
  return c;
}

/** An S3 server, with the filer API to look at what was stored. */
async function seaweedfs(): Promise<StartedTestContainer> {
  const c = await new GenericContainer(IMAGES.seaweedfs)
    .withCommand(["server", "-s3", "-dir=/data"])
    .withEnvironment({ AWS_ACCESS_KEY_ID: S3_KEY, AWS_SECRET_ACCESS_KEY: S3_SECRET })
    .withExposedPorts(8333, 8888)
    .withWaitStrategy(Wait.forLogMessage("Start Seaweed S3 API Server"))
    .withStartupTimeout(180_000)
    .start();
  publish("S3", c, 8333);
  process.env.FATHOM_E2E_FILER_PORT = String(c.getMappedPort(8888));
  // The gateway answers before the volume server can take data.
  for (let attempt = 0; ; attempt++) {
    const made = await c.exec(["sh", "-c", `echo "s3.bucket.create -name ${BUCKET}" | weed shell`]);
    const filer = `http://${c.getHost()}:${c.getMappedPort(8888)}/buckets/${BUCKET}/ready.txt`;
    const form = new FormData();
    form.set("file", new Blob(["ready"]), "ready.txt");
    const stored = await fetch(filer, { method: "POST", body: form }).catch(() => null);
    if (made.exitCode === 0 && stored?.ok) {
      await fetch(filer, { method: "DELETE" });
      return c;
    }
    if (attempt === 60) throw new Error(`SeaweedFS never became ready: ${made.output}`);
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

export default async function setup(): Promise<() => Promise<void>> {
  const started = await Promise.allSettled([postgres(), mysql(), clickhouse(), seaweedfs()]);
  const containers = started.flatMap((r) => (r.status === "fulfilled" ? [r.value] : []));
  const stop = async () => {
    await Promise.all(containers.map((c) => c.stop()));
  };
  const failed = started.find((r) => r.status === "rejected");
  if (failed) {
    await stop();
    throw failed.reason;
  }
  return stop;
}
