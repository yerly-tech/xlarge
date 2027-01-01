import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { defineConfig } from "@playwright/test";
import { DEVELOPER_PASSWORD } from "./tests/session";

const port = "30206";
const clientPort = "1422";
// `XLARGE_E2E_WEB`, a folder of the client built for release: the server
// serves it itself, under the door's content policy, and no development
// server starts (`just csp-walk`).
const served = process.env.XLARGE_E2E_WEB;
const clientUrl = served ? `http://localhost:${port}` : `http://localhost:${clientPort}`;
const temporary = join(process.cwd(), "..", "..", "..", "target", "tmp");
mkdirSync(temporary, { recursive: true });
const serverLog = join(temporary, "passkey-server.log");

export default defineConfig({
  testDir: "./tests",
  testMatch: /passkey\.spec\.ts/,
  timeout: 120_000,
  workers: 1,
  reporter: [[process.env.CI ? "dot" : "list"], ["./tests/fixtures/server-lines.ts"]],
  use: {
    baseURL: clientUrl,
    locale: "tr-TR",
  },
  webServer: [
    {
      command: `cargo run --quiet -p xlarge-server --bin xlarge-server -- --db mem:// serve --port ${port}${served ? ` --web ${served}` : ""} > ${JSON.stringify(serverLog)} 2>&1`,
      cwd: "../../..",
      url: `http://127.0.0.1:${port}/health`,
      reuseExistingServer: false,
      timeout: 240_000,
      env: {
        NO_COLOR: "1",
        XLARGE_DEV_PASSWORD: DEVELOPER_PASSWORD,
        XLARGE_RATE_PER_MINUTE: "100000",
        XLARGE_GUARD: "testing",
        XLARGE_PUBLIC_URL: clientUrl,
        XLARGE_CODE_TO_LOG: "1",
      },
    },
    ...(served
      ? []
      : [
          {
            command: `npm run dev -- --port ${clientPort} --host 127.0.0.1`,
            url: `${clientUrl}/`,
            reuseExistingServer: false,
            timeout: 120_000,
            env: { XLARGE_E2E_PORT: port },
          },
        ]),
  ],
});
