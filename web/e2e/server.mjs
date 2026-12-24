// Starts MockNet with an empty database in a temporary folder.
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "../..");
const server =
  process.env.MOCKNET_SERVER ?? join(root, "target/debug/mocknet-server");
const folder = mkdtempSync(join(tmpdir(), "mocknet-e2e-"));
const config = join(folder, "mocknet.yaml");
writeFileSync(
  config,
  JSON.stringify({
    seed: 1,
    api: `127.0.0.1:${process.env.PORT}`,
    profiles: join(root, "profiles"),
    web: join(root, "web/out"),
    bulk: [
      {
        count: 1000,
        first_port: 21000,
        hostname: "dev-{n:05}",
        profiles: { "cisco-ios": 3, mynewos: 1 },
        tags: ["lab"],
        credentials: { username: "admin", password: "mocknet" },
      },
    ],
  }),
);
const child = spawn(server, [config], { stdio: "inherit" });
const stop = () => child.kill("SIGINT");
process.on("SIGTERM", stop);
process.on("SIGINT", stop);
child.on("error", (error) => {
  console.error(`${error.message}: run \`cargo build\` first`);
  process.exitCode = 1;
});
child.on("exit", (code) => {
  rmSync(folder, { recursive: true });
  process.exit(code ?? 1);
});
