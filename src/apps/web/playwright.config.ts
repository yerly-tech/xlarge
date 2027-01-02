import { randomBytes } from "node:crypto";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { defineConfig } from "@playwright/test";
import { DEVELOPER_PASSWORD, WALK_TRANSFER_HOLDER, WALK_TRANSFER_IBAN } from "./tests/session";

// Two servers, because the product is two processes: the Rust binary that
// knows everything, and a static web client that knows how to draw. The client
// carries no product logic, so it cannot be tested without the real server, and
// that is the point of testing it this way.
// `XLARGE_WEB_URL` points the same tests at a server that is already running.
// Then nothing is started here.
const given = process.env.XLARGE_WEB_URL;
// `XLARGE_E2E_WEB`, a folder of the client built for release: the server
// serves it itself, the way the image does, and no development server starts
// (`just rehearse served-client`). The server is the one started below, with
// every setting the walks need, so the two ways of walking cannot drift apart:
// the rehearsal started a server of its own and fell behind these settings
// until the door turned most walks away (found 2026-10-14, spec 137).
const served = process.env.XLARGE_E2E_WEB;

// The port the test server listens on. 3001 by default and settable, because a
// hardcoded one is a port somebody else's software may already be using (Docker
// Desktop once held 3001 on the development Mac). The tests never reuse a server
// they did not start (below), so a busy port fails the run at the start; `just e2e`
// checks the port first and says how to pick another. The vite proxy reads the
// same variable.
const port = process.env.XLARGE_E2E_PORT ?? "3001";
// Where the walks' model in the building listens (spec 033): an
// OpenAI-compatible stand-in the server reaches through rig, as it would reach
// Ollama, at the address its operator named.
const modelPort = process.env.XLARGE_E2E_MODEL_PORT ?? "3091";
// Where the walks' company door listens (spec 036): the walk is the console,
// with the key whose digest `tests/fixtures/console-key.sha256` keeps, from
// this machine's own address.
const companyPort = process.env.XLARGE_E2E_COMPANY_PORT ?? "3191";
// Where the browser opens the product: the development server, or the binary
// itself when it serves the built client.
const clientUrl = served ? `http://localhost:${port}` : "http://localhost:1420";
const temporary = join(process.cwd(), "..", "..", "..", "target", "tmp");
mkdirSync(temporary, { recursive: true });
const serverLog = join(temporary, "passkey-server.log");
// The server's sealing key (spec 035): a person's authenticator app is kept
// only by a server that has one. Made fresh for each run, since the database
// it seals for dies with the process, and said once: the workers read this
// file too and inherit the variable.
if (!process.env.XLARGE_WALK_SEALING_KEY) {
  const file = join(mkdtempSync(join(tmpdir(), "xlarge-walk-")), "sealing.key");
  writeFileSync(file, randomBytes(32).toString("hex"));
  process.env.XLARGE_WALK_SEALING_KEY = file;
}

export default defineConfig({
  testDir: "./tests",
  // GitHub's runner answers an action two to three times slower than the
  // development Mac, and one tap can wait for several: three walks that pass
  // here in seconds ran past Playwright's five there (2026-12-14). The walks
  // check what the screen says, not how fast; speed has tests of its own.
  ...(process.env.CI ? { timeout: 90_000, expect: { timeout: 20_000 } } : {}),
  // A walk that fails keeps the server's lines of its own time.
  reporter: [[process.env.CI ? "dot" : "list"], ["./tests/fixtures/server-lines.ts"]],
  // A Turkish reader, as every walk's labels are: the client opens in the
  // device's language until somebody chooses one (spec 078), and a browser
  // left to itself says English.
  use: {
    baseURL: given ?? clientUrl,
    locale: "tr-TR",
    // This seatbelt refuses Chromium's mach port. A normal `just e2e` leaves
    // the browser alone; the variable is only for a walk that cannot start one.
    ...(process.env.XLARGE_WALK_SINGLE_PROCESS
      ? { launchOptions: { args: ["--single-process", "--no-sandbox", "--disable-gpu"] } }
      : {}),
  },
  webServer: given ? [] : [
    {
      command: `cargo run --quiet -p xlarge-server --bin xlarge-server -- --db mem:// --helper on --pos on --scripts on serve --port ${port}${served ? ` --web ${served}` : ""} > ${JSON.stringify(serverLog)} 2>&1`,
      cwd: "../../..",
      url: `http://127.0.0.1:${port}/health`,
      // Never reuse a server this run did not start.
      //
      // It used to reuse one whenever `CI` was unset, which is a way of testing
      // something other than the working tree: on this machine a container from
      // `just rehearse docker` was publishing 3001 and answering `/health` with
      // `ok`, so every run tested that older build and sixteen tests failed for
      // reasons that were not in the code. A port somebody else has is now a
      // refusal with instructions (`just e2e`), not a silent substitution.
      // `XLARGE_WEB_URL` is the deliberate way to point these at a server that
      // is already running.
      reuseExistingServer: false,
      timeout: 240_000,
      // An in-memory server makes itself one account at boot, because nothing
      // it writes survives the process and no command could have created it.
      // The password is named here rather than compiled in, so no build of the
      // product carries a password anyone could guess.
      //
      // Every walk comes from this machine's one address, several at once, so
      // the general limit of a hundred a minute (spec 023) is raised for them;
      // that it refuses the hundred and first is a Rust test.
      env: {
        NO_COLOR: "1",
        XLARGE_DEV_PASSWORD: DEVELOPER_PASSWORD,
        XLARGE_RATE_PER_MINUTE: "100000",
        // The door's guard counts every walk as one address (spec 169); the
        // browser suite asks far more than its minute, so the counts are off
        // here, in a debug build only.
        XLARGE_GUARD: "testing",
        XLARGE_LOCAL_MODELS: `walk-model=openai@http://127.0.0.1:${modelPort}/v1`,
        XLARGE_COMPANY_PORT: companyPort,
        XLARGE_COMPANY_KEY_FILE: "src/apps/web/tests/fixtures/console-key.sha256",
        XLARGE_COMPANY_CONSOLE: "127.0.0.1",
        // A workspace's door for agents outside (spec 036).
        XLARGE_CONNECTOR: "on",
        XLARGE_SEALING_KEY_FILE: process.env.XLARGE_WALK_SEALING_KEY,
        // Single sign-on (spec 074): the provider at https://idp.walk.example
        // is a fake one inside the server (a debug build only), and the
        // workspace is reached at the client's address, where the provider
        // sends the browser back to.
        XLARGE_WALK_PROVIDER: "on",
        // WhatsApp's send, answered in this process (spec 175): a walk must
        // never message a real number, and no token leaves this machine.
        XLARGE_WALK_WHATSAPP: "on",
        // IYS is the in-process no-socket fake; a release build ignores this.
        XLARGE_WALK_IYS: "on",
        // The walks' own site, walk.localhost, whose domain no DNS can prove.
        XLARGE_WALK_SITE: "on",
        // The site's pricing page reads the published list. Plans stay off,
        // so the throwaway workspace keeps its modules (spec 145, spec 146).
        XLARGE_WALK_PRICES: "on",
        // A month by card against the in-process fake, and a year by transfer
        // (spec 171). A release build ignores the fake. The IBAN is the
        // example the platform's payment tests use, not an account. The
        // holder's name is the one shown beside it.
        XLARGE_WALK_IYZICO: "fake",
        XLARGE_TRANSFER_IBAN: WALK_TRANSFER_IBAN,
        XLARGE_TRANSFER_HOLDER: WALK_TRANSFER_HOLDER,
        XLARGE_PUBLIC_URL: clientUrl,
        XLARGE_CODE_TO_LOG: "1",
        // The company model for the blind-mode walk (spec 148): an in-process
        // stand-in, off the network. No address is set, so the server writes
        // its own loopback sentinel and never fetches one. The ask ceilings
        // are high because every walk shares this one developer, and a choosing
        // card is counted too.
        XLARGE_COMPANY_MODEL: "scripted",
        XLARGE_COMPANY_ASKS_HOUR_PERSON: "100000",
        XLARGE_COMPANY_ASKS_DAY_PERSON: "100000",
        XLARGE_COMPANY_ASKS_DAY_WORKSPACE: "100000",
      },
    },
    {
      command: `node tests/fixtures/fake-model.mjs ${modelPort}`,
      url: `http://127.0.0.1:${modelPort}/health`,
      reuseExistingServer: false,
    },
    // The client is built from this working tree for the same reason.
    ...(served
      ? []
      : [{ command: "npm run dev", url: "http://127.0.0.1:1420", reuseExistingServer: false }]),
  ],
  // The sweep turns every module on in this one database (spec 145). It runs
  // after the walks, so their screens are still the workspace they signed
  // into. `just sweep` runs it on its own with `--no-deps`.
  // The blind-mode walk takes the workspace's model away and puts it back.
  // It runs after the other walks, alone, so it cannot meet one that needs
  // the walks' model, and the sweep still finds that model afterwards.
  projects: [
    {
      name: "walks",
      testIgnore: [
        /sweep\.spec\.ts/,
        /blind-mode\.spec\.ts/,
        /open-screen\.spec\.ts/,
        /panels-guide\.spec\.ts/,
        /qualified-sign\.spec\.ts/,
        // These start a server of their own (spec 036): the helper off, and
        // the helper on with no company door. This server has both the other
        // way. `just helper-walks` runs them.
        /helper-off\.spec\.ts/,
        /helper-no-team\.spec\.ts/,
        // Adds a second company. That ends the rule that a person with no
        // membership still sees the one company, so it runs after the others.
        /company-switcher\.spec\.ts/,
        /companies\.spec\.ts/,
      ],
    },
    {
      name: "blind",
      testMatch: [/blind-mode\.spec\.ts/, /open-screen\.spec\.ts/, /panels-guide\.spec\.ts/],
      dependencies: ["walks"],
      // Both files take the workspace's model away and put it back. One
      // worker, so they cannot do that at the same time.
      workers: 1,
      timeout: 180_000,
    },
    {
      name: "sweep",
      testMatch: /sweep\.spec\.ts/,
      dependencies: ["walks", "blind"],
      timeout: 1_200_000,
    },
    {
      // After every other walk (spec 189). Adding a company is permanent for
      // this process: a person with no membership then sees no company.
      name: "company",
      testMatch: /company-switcher\.spec\.ts/,
      dependencies: ["walks", "blind", "sweep"],
      workers: 1,
    },
    {
      // After the switcher: it adds company B, and the switcher's walk
      // starts from a workspace with one company.
      name: "companies",
      testMatch: /companies\.spec\.ts/,
      dependencies: ["company"],
      workers: 1,
    },
  ],
});
