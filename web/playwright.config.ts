import { defineConfig } from "@playwright/test";

const port = 28080;

/** Tests run against a MockNet server of their own, with the built web UI. */
export default defineConfig({
  testDir: "e2e",
  // They share one server and build on its state.
  workers: 1,
  retries: 0,
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    viewport: { width: 1440, height: 900 },
    trace: "retain-on-failure",
  },
  webServer: {
    command: "node e2e/server.mjs",
    env: { PORT: String(port) },
    url: `http://127.0.0.1:${port}/api/v1/devices`,
    timeout: 120_000,
  },
});
