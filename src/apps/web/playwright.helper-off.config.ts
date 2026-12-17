import { defineConfig } from "@playwright/test";
import { DEVELOPER_PASSWORD } from "./tests/session";

// The bubble with the server setting off (spec 036). `just e2e` starts the
// helper on, so this walk starts a server that does not. A blank console is
// not a console, so a company door a parent shell named stays closed.
const port = "30236";
const client = "1422";

export default defineConfig({
  testDir: "./tests",
  testMatch: /helper-off\.spec\.ts/,
  timeout: 120_000,
  workers: 1,
  use: { baseURL: `http://127.0.0.1:${client}`, locale: "tr-TR" },
  webServer: [
    {
      command: `cargo run --quiet -p xlarge-server --bin xlarge-server -- --db mem:// --helper off --pos on --scripts on serve --port ${port}`,
      cwd: "../../..",
      url: `http://127.0.0.1:${port}/health`,
      reuseExistingServer: false,
      timeout: 600_000,
      env: {
        XLARGE_DEV_PASSWORD: DEVELOPER_PASSWORD,
        XLARGE_RATE_PER_MINUTE: "100000",
        XLARGE_GUARD: "testing",
        XLARGE_COMPANY_CONSOLE: " ",
      },
    },
    {
      command: `npx vite --port ${client} --strictPort --host 127.0.0.1`,
      url: `http://127.0.0.1:${client}/`,
      reuseExistingServer: false,
      timeout: 120_000,
      env: { XLARGE_E2E_PORT: port },
    },
  ],
});
