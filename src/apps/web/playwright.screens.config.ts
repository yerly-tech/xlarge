import { defineConfig } from "@playwright/test";
import { DEVELOPER_PASSWORD } from "./tests/session";

// The pictures `just screenshots` takes (spec 007), apart from the tests: they
// prove nothing and are run on purpose, when somebody wants to see the product.
// The same two processes the tests start, on an in-memory database that goes
// away with them.
const port = process.env.XLARGE_E2E_PORT ?? "3011";

export default defineConfig({
  testDir: "./screens",
  timeout: 240_000,
  // A debug server takes about five seconds to answer a quote's screen, which
  // is Playwright's whole default wait: the walk clicked the row, the screen
  // was on its way, and the picture's wait gave up first (2026-12-16). The
  // pictures judge how a screen looks, not how fast it comes; the tests'
  // config gives a slow runner the same twenty seconds.
  expect: { timeout: 20_000 },
  metadata: { shots: process.env.XLARGE_SHOTS_DIR },
  // What a laptop shows, at the density a Mac draws it.
  use: {
    baseURL: "http://127.0.0.1:1420",
    viewport: { width: 1280, height: 800 },
    deviceScaleFactor: 2,
    locale: "tr-TR",
  },
  webServer: [
    {
      command: `cargo run --quiet -p xlarge-server --bin xlarge-server -- --db mem:// --helper on --pos on serve --port ${port}`,
      cwd: "../../..",
      url: `http://127.0.0.1:${port}/health`,
      reuseExistingServer: false,
      timeout: 240_000,
      // A debug build's sign-in needs more than a worker's default stack:
      // without this the server aborted on "has overflowed its stack" at the
      // first sign-in, and every walk after it met a refused connection
      // (`just e2e-path` sets the same for the same reason).
      env: { XLARGE_DEV_PASSWORD: DEVELOPER_PASSWORD, XLARGE_GUARD: "testing", RUST_MIN_STACK: "16777216" },
    },
    {
      command: "npm run dev",
      url: "http://127.0.0.1:1420",
      reuseExistingServer: false,
      env: { XLARGE_E2E_PORT: port },
    },
  ],
});
