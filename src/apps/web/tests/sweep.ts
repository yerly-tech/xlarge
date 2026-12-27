import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { expect, type Page } from "@playwright/test";
import { chooseTheme, labels, revealEntry, signIn } from "./session";

// The surface sweep (spec 145, F1).
//
// One signed-in workspace, every module of this build switched on, and a few
// records so the lists that a business opens on its first day have a first
// row. Every menu entry is opened, and the first row of every list on it,
// at a laptop's size and a phone's. A raw dictionary key, an English word
// from the short list below on the Turkish page, a console error, an HTTP
// status of 400 or more, or a main area with nothing in it fails the run
// and names the surface. A row is opened only when it opens a screen: a row
// whose action would change a record is left alone.

export type Edition = "community" | "enterprise";

type Theme = "light" | "dark";

type Failure = {
  surface: string;
  size: string;
  theme: Theme;
  reasons: string[];
};

type NavEntry = { screen: string; label: string };

const SIZES = [
  { width: 1440, height: 900 },
  { width: 390, height: 844 },
] as const;

// Five surfaces again, in the dark. The same five every run, and the first
// entries of the menu where this build does not have one of them.
const DARK_SAMPLE = [
  "screen:shell.dashboard",
  "screen:partners.list",
  "screen:products.list",
  "screen:sales.quotes",
  "screen:invoice.list",
];

// A refusal whose code is in this list is the answer that surface is built
// to give. A code is added only when that surface's own definition says so.
// Nothing is added here to turn a red sweep green.
const DECLARED: Record<string, readonly string[]> = {};

const KEY = /\b[a-z][a-z0-9_]*\.[a-z][a-z0-9_]+(?:\.[a-z0-9_]+)*\b/g;
const TLD = new Set([
  "com", "org", "net", "app", "io", "dev", "local", "tr", "de", "en", "co", "uk", "eu", "info", "biz",
  "ai", "example",
]);
const EXTENSION = new Set(["pdf", "csv", "xml", "json", "png", "jpg", "jpeg", "svg", "txt", "xlsx", "docx", "zip", "html"]);
const ENGLISH = [
  /\bLoading\b/i,
  /\bError\b/i,
  /\bundefined\b/,
  /\bnull\b/,
  /\bNaN\b/,
  /\bNot found\b/i,
  /\bSomething went wrong\b/i,
];

// Both recipes start in src/apps/web. The enterprise walk loads this file
// from outside that package, where import.meta is not a module.
const ROOT = resolve(process.cwd(), "../../..");
const SHOTS = resolve(ROOT, "target/screenshots/sweep");
const SUMMARY = resolve(ROOT, "target/sweep.json");

type HttpHit = { status: number; url: string; code: string };

/** Statuses of 400 or more while a surface is open, and console errors. */
class Watch {
  private on = false;
  private http: HttpHit[] = [];
  private logs: string[] = [];
  private refuses = new Set<string>();

  constructor(page: Page) {
    page.on("response", (response) => {
      if (!this.on || response.status() < 400) return;
      const hit: HttpHit = { status: response.status(), url: response.url(), code: "" };
      this.http.push(hit);
      void response
        .text()
        .then((body) => {
          try {
            const parsed = JSON.parse(body) as { code?: unknown };
            if (typeof parsed.code === "string") hit.code = parsed.code;
          } catch {
            // Not JSON: the status alone is the finding.
          }
        })
        .catch(() => {
          // The body was already gone. The status stays.
        });
    });
    page.on("console", (message) => {
      if (this.on && message.type() === "error") this.logs.push(message.text());
    });
    page.on("pageerror", (error) => {
      if (this.on) this.logs.push(String(error));
    });
  }

  start(refuses: readonly string[]): void {
    this.http = [];
    this.logs = [];
    this.refuses = new Set(refuses);
    this.on = true;
  }

  async stop(): Promise<{ http: string[]; logs: string[] }> {
    // The body of a response that just arrived is read on the next turn.
    await new Promise((done) => setTimeout(done, 300));
    this.on = false;
    const http = this.http
      .filter((hit) => hit.code === "" || !this.refuses.has(hit.code))
      .map((hit) => `${hit.status} ${hit.url}${hit.code ? ` (${hit.code})` : ""}`);
    return { http, logs: [...this.logs] };
  }
}

function rawKeys(text: string): string[] {
  // A web address or an e-mail is not a dictionary key. The central-bank
  // screen shows the bulletin's own address, and the scan used to read that
  // address as keys; the wrapping walk makes a partner with a long dotted
  // e-mail, whose local part and host read as keys too. A brace is a template
  // slot (`{quote.code}`), which every language keeps as written. A file name
  // (`procedure.pdf`) and a host (`claude.ai`, `customer.example`) are not keys
  // either. A missing translation is the code itself, with no brace and no
  // extension.
  const plain = text
    .replace(/https?:\/\/\S+/g, " ")
    .replace(/\S+@\S+/g, " ")
    .replace(/\{[^{}]+\}/g, " ");
  const found = new Set<string>();
  for (const match of plain.match(KEY) ?? []) {
    const parts = match.split(".");
    const last = parts[parts.length - 1] ?? "";
    if (parts.length === 2 && (TLD.has(last) || EXTENSION.has(last))) continue;
    found.add(match);
  }
  return [...found].map((key) => `raw i18n key ${key}`);
}

function firstLine(error: unknown): string {
  const line = (error instanceof Error ? error.message : String(error)).split("\n")[0] ?? "";
  return line.slice(0, 300);
}

function english(text: string): string[] {
  return ENGLISH.filter((pattern) => pattern.test(text)).map(
    (pattern) => `english word ${pattern.source.replace(/\\b/g, "")}`,
  );
}

function shotOf(edition: Edition, surface: string, size: string, theme: Theme): string {
  const safe = surface.replace(/^screen:/, "").replace(/[^a-z0-9._-]+/gi, "-");
  return resolve(SHOTS, `${edition}-${safe}-${size}-${theme}.png`);
}

function writeSummary(edition: Edition, surfaces: string[], failures: Failure[]): void {
  mkdirSync(dirname(SUMMARY), { recursive: true });
  let all: Record<string, unknown> = {};
  if (existsSync(SUMMARY)) {
    try {
      all = JSON.parse(readFileSync(SUMMARY, "utf8")) as Record<string, unknown>;
    } catch {
      all = {};
    }
  }
  all[edition] = { surfaces, failures };
  writeFileSync(SUMMARY, `${JSON.stringify(all, null, 2)}\n`);
}

type Call = (action: string, context: Record<string, unknown>) => Promise<Record<string, unknown>>;

function caller(page: Page, token: string): Call {
  return async (action, context) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
      timeout: 180_000,
    });
    const body = await response.text();
    if (!response.ok()) throw new Error(`${action}: ${response.status()} ${body}`);
    return body ? (JSON.parse(body) as Record<string, unknown>) : {};
  };
}

/**
 * Partners, products and one invoice, through the same actions
 * the product saves with. Names a Turkish business would use, so the sweep
 * is not failed by English it planted itself.
 */
async function seed(call: Call): Promise<void> {
  // turkish-on-purpose: the records a Turkish workspace is swept with.
  const names = ["Beyaz Su Ltd.", "Kadıköy Belediyesi", "Ak Gıda A.Ş."];
  const made: string[] = [];
  for (const name of names) {
    const partner = await call("partners.create", { name, kind: "customer" });
    made.push(String(partner.id));
  }
  const goods = [
    { sku: "SWEEP-SU", name: "Kuyu suyu" },
    { sku: "SWEEP-SISE", name: "Cam şişe" },
  ];
  for (const good of goods) {
    await call("products.create", { sku: good.sku, name: good.name, unit: "KG" });
  }
  const invoice = await call("invoice.create", { partner: made[0], paymentDays: 30 });
  await call("invoice.add_line", {
    id: String(invoice.id),
    product: "SWEEP-SU",
    qty: "1",
    unitPrice: "100",
    vatCode: "KDV20",
  });
}

async function everyModuleOn(call: Call): Promise<void> {
  await call("workspace.everything_on", {});
  const listed = await call("workspace.modules", {});
  const modules = (listed.modules ?? []) as { id?: string; state?: string }[];
  const off = modules
    .filter((row) => row.state !== "on" && row.state !== "on_paid")
    .map((row) => `${row.id}:${row.state}`);
  expect(off, "every module of this build is on").toEqual([]);
}

function darkSample(nav: NavEntry[]): string[] {
  const have = new Set(nav.map((entry) => entry.screen));
  const picked = DARK_SAMPLE.filter((screen) => have.has(screen));
  for (const entry of nav) {
    if (picked.length >= 5) break;
    if (!picked.includes(entry.screen)) picked.push(entry.screen);
  }
  return picked.slice(0, 5);
}

/** Open every menu entry, and the first screen-opening row of every list. */
export async function sweepEdition(page: Page, edition: Edition): Promise<void> {
  const failures: Failure[] = [];
  const visited: string[] = [];
  const seen = new Set<string>();
  try {
    await page.addInitScript(() => localStorage.setItem("xlarge.theme", "light"));
    await page.emulateMedia({ colorScheme: "light" });
    await page.setViewportSize({ width: 1440, height: 900 });

    const token = await signIn(page);
    const text = await labels(page);
    const call = caller(page, token);
    await everyModuleOn(call);
    await seed(call);
    await page.reload();
    await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
      timeout: 20_000,
    });
    await expect(page.locator("main [aria-busy='true']")).toHaveCount(0, { timeout: 20_000 });

    const described = (await call("shell.describe", {})) as { nav?: NavEntry[] };
    const nav = described.nav ?? [];
    expect(nav.length, "the menu is empty").toBeGreaterThan(0);

    const watch = new Watch(page);
    const menuName = text("shell.menu");
    mkdirSync(SHOTS, { recursive: true });

    const note = (surface: string) => {
      if (seen.has(surface)) return;
      seen.add(surface);
      visited.push(surface);
    };

    /** How many screens the menu holds. The drawer's long list has every one
     *  of them, drawn or not; from 1024 px the panel shows one group at a time
     *  (spec 213). */
    const menuCount = () => page.locator("#xl-menu-drawer nav button[data-menu-entry]").count();

    /** One screen's entry, brought into view the way a person finds it. */
    const menuButton = async (index: number) => {
      const entry = nav[index];
      if (!entry) throw new Error(`no menu entry ${index}`);
      const button = page
        .getByRole("navigation", { name: menuName })
        .locator(`button[data-tour="${entry.screen.replace(/^screen:/, "")}"]`)
        .first();
      await revealEntry(page, button);
      return button;
    };

    // Settings, from the person's menu (spec 213, 1C).
    const useTheme = async (theme: Theme) => {
      const dark = await page.locator("html").evaluate((el) => el.classList.contains("dark"));
      if (dark === (theme === "dark")) return;
      await chooseTheme(page, text("shell.settings"), text(`shell.theme.${theme}`));
    };

    const inspect = async (surface: string, size: string, theme: Theme) => {
      let stuck: string | null = null;
      try {
        await expect(page.locator("main [aria-busy='true']")).toHaveCount(0, { timeout: 20_000 });
      } catch {
        stuck = "did not finish drawing";
      }
      const heard = await watch.stop();
      const mainText = await page.getByRole("main").innerText().catch(() => "");
      const crumbText = await page
        .getByRole("navigation", { name: text("shell.breadcrumb") })
        .innerText()
        .catch(() => "");
      const shown = `${mainText}\n${crumbText}`;
      const reasons = [
        ...(stuck ? [stuck] : []),
        ...rawKeys(shown),
        ...english(shown),
        ...heard.http.map((line) => `HTTP ${line}`),
        ...heard.logs.map((line) => `console error: ${line}`),
      ];
      // The breadcrumb sits outside the main area. A screen that drew
      // nothing fails here even when the shell still names it.
      if (!stuck && !mainText.trim()) reasons.push("empty main area");
      if (reasons.length > 0) failures.push({ surface, size, theme, reasons });
      note(surface);
      await page.screenshot({ path: shotOf(edition, surface, size, theme) }).catch(() => {
        failures.push({
          surface,
          size,
          theme,
          reasons: ["screenshot was not written"],
        });
      });
    };

    // A click can leave the previous list visible until the new screen arrives.
    // The client records the step only after applying the screen's messages.
    const opened = (screen: string) =>
      page.waitForFunction((name) => window.history.state?.screen === name, screen, { timeout: 20_000 });

    /** Click a menu entry. The caller decides whether this opening is checked. */
    const showEntry = async (index: number): Promise<string> => {
      const entry = nav[index];
      if (!entry) throw new Error(`no menu entry ${index}`);
      const button = await menuButton(index);
      await button.scrollIntoViewIfNeeded();
      await button.click();
      await opened(entry.screen);
      return entry.screen;
    };

    const openEntry = async (index: number, size: string, theme: Theme) => {
      const entry = nav[index];
      if (!entry) throw new Error(`no menu entry ${index}`);
      watch.start(DECLARED[entry.screen] ?? []);
      await showEntry(index);
      await inspect(entry.screen, size, theme);
    };

    const backTo = async (index: number) => {
      await showEntry(index);
      await expect(page.locator("main [aria-busy='true']")).toHaveCount(0, { timeout: 20_000 });
    };

    const openFirstRows = async (index: number, size: string, theme: Theme) => {
      const count = await page.locator("main table").count();
      for (let table = 0; table < count; table += 1) {
        const row = page.locator("main table").nth(table).locator("tbody tr[data-opens^='screen:']").first();
        if ((await row.count()) === 0) continue;
        const opens = (await row.getAttribute("data-opens")) ?? "row";
        watch.start(DECLARED[opens] ?? []);
        await row.click();
        await opened(opens);
        await inspect(opens, size, theme);
        await backTo(index);
      }
    };

    const pass = async (screens: string[] | null, theme: Theme) => {
      await useTheme(theme);
      for (const size of SIZES) {
        await page.setViewportSize({ width: size.width, height: size.height });
        const label = `${size.width}x${size.height}`;
        const count = await menuCount();
        if (count !== nav.length) {
          failures.push({
            surface: "shell",
            size: label,
            theme,
            reasons: [`menu showed ${count} entries, the server listed ${nav.length}`],
          });
        }
        // The menu's own words, once per size: a missing group name would
        // otherwise be reported on every surface under it. The screen on
        // show has a header of its own; the shell's is the one with the way out.
        try {
          const shellHeader = page.locator("header").filter({
            has: page.getByRole("button", { name: text("shell.account"), exact: true }),
          });
          const menuBox = page.getByRole("navigation", { name: menuName });
          await revealEntry(page, menuBox);
          // From 1024 px the groups' names are the rail's, said by its places.
          const railWords = await page
            .getByRole("toolbar", { name: text("shell.menu_groups") })
            .getByRole("button")
            .evaluateAll((places) => places.map((place) => place.getAttribute("aria-label") ?? ""));
          const shellText = `${await shellHeader.innerText()}\n${await menuBox.innerText()}\n${railWords.join("\n")}`;
          const shellReasons = [...rawKeys(shellText), ...english(shellText)];
          if (shellReasons.length > 0) {
            failures.push({ surface: "shell", size: label, theme, reasons: shellReasons });
          }
        } catch (error) {
          failures.push({
            surface: "shell",
            size: label,
            theme,
            reasons: [`could not read the shell: ${firstLine(error)}`],
          });
        }
        note("shell");
        const indexes = screens
          ? screens.map((screen) => nav.findIndex((entry) => entry.screen === screen)).filter((index) => index >= 0)
          : nav.map((_, index) => index);
        for (const index of indexes) {
          if (index >= count) continue;
          const entry = nav[index];
          if (!entry) continue;
          try {
            await openEntry(index, label, theme);
            await openFirstRows(index, label, theme);
          } catch (error) {
            // One surface that will not open is recorded and the walk goes
            // on, so the summary names every failure from this run.
            failures.push({
              surface: entry.screen,
              size: label,
              theme,
              reasons: [`could not open: ${firstLine(error)}`],
            });
            note(entry.screen);
          }
        }
      }
    };

    await pass(null, "light");
    await pass(darkSample(nav), "dark");
  } finally {
    writeSummary(edition, visited, failures);
  }

  const lines = failures.slice(0, 40).map(
    (failure) => `${failure.surface} ${failure.size} ${failure.theme}: ${failure.reasons.join("; ")}`,
  );
  if (failures.length > 40) lines.push(`… ${failures.length - 40} more in target/sweep.json`);
  expect(failures, lines.join("\n") || "sweep").toEqual([]);
}
