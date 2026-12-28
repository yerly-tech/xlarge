import { spawn, type DoorChild } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { request as httpRequest } from "node:http";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test, type Locator, type Page } from "@playwright/test";
import {
  DEVELOPER_PASSWORD,
  doorOffers,
  frontDoor,
  labels,
  openEntry,
  pickLanguage,
  signIn,
  unique,
  WALK_TRANSFER_HOLDER,
  WALK_TRANSFER_IBAN,
} from "./session";

// A business arrives from yerly.tech's XL price page, looks at the apps with
// no account, picks some, and signs up with a company address (Yerly Tech
// spec 022). This server takes no sign-up of its own (it has no domain and
// plans stay off), so the door and the sign-up are stood in for, as the
// sign-up walk does. The form does send the picked apps. The workspace that
// opens is the seeded one, not a trial of those apps. The two tests at the
// end stand a hosted door up inside the test and open that trial. Plans,
// the domain and the sign-up terms stay off on this server. The owner then
// pays a month by card against the in-process iyzico fake, with the three
// boxes, and asks for a year by transfer. The screen then shows the
// reference, the IBAN with the account holder's name, the amount and the
// total with KDV, and stays that way while the transfer waits.

async function dictionary(page: Page, language: string): Promise<(code: string) => string> {
  const response = await page.request.get(`/api/v1/i18n/${language}`);
  const words: Record<string, string> = await response.json();
  return (code) => {
    const text = words[code];
    if (text === undefined) throw new Error(`the dictionary has no text for ${code}`);
    return text;
  };
}

test.describe.configure({ mode: "serial" });
test.setTimeout(180_000);

const FROM_THE_PRICE_PAGE = "https://yerly.tech/xl/fiyat/";

type CatalogApp = { key: string; name: { tr: string }; sentence: { tr: string } };

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a business arrives, picks apps, signs up, pays a month and asks for a year (${name})`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height });
    const session = await signIn(page);
    const text = await labels(page);
    const offers = await doorOffers(page);
    const catalog = (await (await page.request.get("/api/v1/apps")).json()) as { apps: CatalogApp[] };
    const sales = catalog.apps.find((app) => app.key === "sales");
    if (!sales) throw new Error("the catalog has no sales");
    await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
    const port = new URL(page.url()).port;
    const workspace = "kuzey-kafe.localhost";

    await page.route("**/api/v1/demo", (route) =>
      new URL(route.request().url()).hostname === workspace
        ? route.fulfill({ status: 404, json: { code: "demo.not_here" } })
        : route.fulfill({ json: frontDoor(offers) }),
    );
    await page.route("**/api/v1/sign-up", async (route) => {
      if (route.request().method() === "GET") {
        return route.fulfill({
          json: {
            terms: "2026-10",
            legal: "https://legal.example",
            domain: "xl.example",
            kinds: ["cafe"],
            full: false,
            minutes: 10,
            plans: true,
            appLimit: 2,
            kindApps: { cafe: ["pos", "stock"] },
            // turkish-on-purpose: the app names the Turkish form shows, which the walk ticks by.
            apps: [
              { key: "pos", edition: "community", name: { tr: "Hızlı Satış", en: "Point of sale", de: "Kasse" } },
              { key: "stock", edition: "community", name: { tr: "Stok", en: "Stock", de: "Lager" } },
              { key: "sales", edition: "community", name: { tr: "Satış", en: "Sales", de: "Verkauf" } },
            ],
          },
        });
      }
      const { code } = route.request().postDataJSON() as { code: string };
      return code === "123456"
        ? route.fulfill({ json: { host: workspace, session } })
        : route.fulfill({ status: 400, json: { code: "sign_up.wrong_code", field: "code" } });
    });
    const asked: Record<string, unknown>[] = [];
    await page.route("**/api/v1/sign-up/code", async (route) => {
      asked.push(route.request().postDataJSON() as Record<string, unknown>);
      return route.fulfill({ json: { sent: true, minutes: 10 } });
    });

    await page.goto("/", { referer: FROM_THE_PRICE_PAGE });
    expect(await page.evaluate(() => document.referrer)).toBe(FROM_THE_PRICE_PAGE);
    expect(await page.evaluate(() => window.sessionStorage.getItem("xlarge.session"))).toBeNull();
    await expect(page.getByRole("heading", { level: 1, name: text("demo.page.title") })).toBeVisible({
      timeout: 15_000,
    });

    const site = page.getByRole("navigation", { name: text("site.nav.label") });
    await site.getByRole("link", { name: text("site.nav.apps") }).click();
    await expect(page.getByRole("heading", { level: 1, name: text("site.nav.apps") })).toBeVisible();
    // On the phone the app is one link: its name and its sentence together.
    await page
      .getByRole("link", { name: `${sales.name.tr} ${sales.sentence.tr}`, exact: true })
      .click();
    await expect(page.getByRole("heading", { level: 1, name: sales.name.tr, exact: true })).toBeVisible();

    await page.goto("/try");
    const form = page.getByRole("region", { name: text("sign_up.page.title") });
    await expect(form).toBeVisible();
    await form.getByLabel(text("sign_up.field.kind")).selectOption("cafe");
    // turkish-on-purpose: the ticked app's name, as the Turkish form shows it.
    await expect(form.getByRole("checkbox", { name: "Hızlı Satış", exact: true })).toBeChecked();
    await expect(form.getByRole("checkbox", { name: "Stok", exact: true })).toBeChecked();
    await form.getByLabel(text("sign_up.field.email"), { exact: true }).fill("ayse@kuzeykafe.com.tr");
    await form.getByLabel(text("sign_up.field.name"), { exact: true }).fill("Ayse Kuzey");
    await form.getByLabel(text("sign_up.field.tax")).fill("1234567890");
    await form.getByLabel(text("sign_up.field.company"), { exact: true }).fill("Kuzey Kafe");
    await expect(form.getByLabel(text("sign_up.field.workspace"))).toHaveValue("kuzey-kafe");
    await form.getByRole("checkbox", { name: text("sign_up.field.terms") }).check();
    const codeButton = form.getByRole("button", { name: text("sign_up.action.code") });
    await expect(codeButton.locator("xpath=..").getByRole("link", { name: text("demo.legal.privacy") })).toHaveAttribute(
      "href",
      "https://legal.example/privacy/",
    );
    await codeButton.click();
    await expect(form.getByLabel(text("sign_up.field.code"), { exact: true })).toBeVisible();
    const sent = asked[0];
    if (!sent) throw new Error("the code was not asked for");
    expect(sent).toMatchObject({
      email: "ayse@kuzeykafe.com.tr",
      company: "Kuzey Kafe",
      workspace: "kuzey-kafe",
      kind: "cafe",
      apps: ["pos", "stock"],
    });
    await form.getByLabel(text("sign_up.field.code"), { exact: true }).fill("123456");
    await form.getByRole("button", { name: text("sign_up.action.open") }).click();
    await page.waitForURL(`http://${workspace}:${port}/**`);
    await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
      timeout: 15_000,
    });

    await openEntry(page, text("workspace.nav.subscription"));
    await expect(
      page.getByRole("heading", { name: text("workspace.title.subscription") }).first(),
    ).toBeVisible();
    const pay = text("pay.action.confirm_card");
    const transfer = text("pay.action.confirm_transfer");
    const pre = text("pay.field.pre_information");
    const contract = text("pay.field.distance_contract");
    const withdrawal = text("pay.field.no_withdrawal");
    const card = page.locator("form").filter({ has: page.getByRole("button", { name: pay }) });
    const payButton = card.getByRole("button", { name: pay });
    await expect(payButton).toBeDisabled();
    await card.getByRole("checkbox", { name: pre }).check();
    await expect(payButton).toBeDisabled();
    await card.getByRole("checkbox", { name: contract }).check();
    await expect(payButton).toBeDisabled();
    await card.getByRole("checkbox", { name: withdrawal }).check();
    await expect(payButton).toBeEnabled();

    await page.route("https://sandbox-cpp.iyzipay.com/**", (route) =>
      route.fulfill({
        status: 200,
        contentType: "text/html",
        body: "<!doctype html><title>card</title><p>card form</p>",
      }),
    );
    const seen = page.waitForRequest("https://sandbox-cpp.iyzipay.com/**");
    await payButton.click();
    const checkout = new URL((await seen).url()).pathname.replace(/^\//, "");
    expect(checkout).toMatch(/^tok-/);
    const back = await page.request.post("/pay/iyzico/callback", {
      form: { token: checkout },
      maxRedirects: 0,
    });
    expect(back.status(), "the card callback").toBe(303);

    await page.goto(`http://${workspace}:${port}/`);
    await openEntry(page, text("workspace.nav.subscription"));
    const year = page.locator("form").filter({ hasText: text("workspace.period.year") });
    await expect(year).toHaveCount(1);
    const yearButton = year.getByRole("button", { name: transfer });
    await expect(yearButton).toBeDisabled();
    await year.getByRole("checkbox", { name: pre }).check();
    await expect(yearButton).toBeDisabled();
    await year.getByRole("checkbox", { name: contract }).check();
    await expect(yearButton).toBeDisabled();
    await year.getByRole("checkbox", { name: withdrawal }).check();
    await expect(yearButton).toBeEnabled();
    const answer = page.waitForResponse(
      (response) =>
        response.request().method() === "POST" &&
        response.url().includes("/api/v1/action") &&
        (response.request().postData() ?? "").includes("workspace.ask_year"),
    );
    await yearButton.click();
    const response = await answer;
    const body = (await response.json()) as {
      reference?: string;
      iban?: string;
      holder?: string;
      amount?: string;
      total?: string;
      vat?: string;
    };
    expect(response.ok(), JSON.stringify(body)).toBeTruthy();
    const reference = body.reference ?? "";
    const amount = body.amount ?? "";
    const total = body.total ?? "";
    expect(reference).toMatch(/^XL/);
    expect(body.iban).toBe(WALK_TRANSFER_IBAN);
    expect(body.holder).toBe(WALK_TRANSFER_HOLDER);
    expect(amount).toMatch(/ TRY$/);
    expect(total).toMatch(/ TRY$/);
    expect(total).not.toBe(amount);
    expect(body.vat).toBe("pay.vat_excluded");

    const slip = () => page.locator("dl").filter({ has: page.getByText(reference, { exact: true }) });
    await expect(slip().getByText(reference, { exact: true })).toBeVisible();
    await expect(slip().getByText(WALK_TRANSFER_IBAN, { exact: true })).toBeVisible();
    await expect(slip().getByText(WALK_TRANSFER_HOLDER, { exact: true })).toBeVisible();
    await expect(page.getByText(text("pay.text.write_reference"))).toBeVisible();

    await page.goto(`http://${workspace}:${port}/`);
    await openEntry(page, text("workspace.nav.subscription"));
    await expect(slip().getByText(reference, { exact: true })).toBeVisible();
    await expect(slip().getByText(WALK_TRANSFER_IBAN, { exact: true })).toBeVisible();
    await expect(slip().getByText(WALK_TRANSFER_HOLDER, { exact: true })).toBeVisible();
    await expect(page.getByText(text("pay.text.write_reference"))).toBeVisible();

    let settings = text("shell.settings");
    for (const language of ["tr", "en", "de"] as const) {
      const words = language === "tr" ? text : await dictionary(page, language);
      if (language !== "tr") {
        await pickLanguage(page, language, settings);
        settings = words("shell.settings");
      }
      await expect(slip().getByText(reference, { exact: true })).toBeVisible();
      await expect(slip().getByText(WALK_TRANSFER_IBAN, { exact: true })).toBeVisible();
      await expect(slip().getByText(WALK_TRANSFER_HOLDER, { exact: true })).toBeVisible();
      await expect(slip().getByText(words("pay.field.holder"), { exact: true })).toBeVisible();
      await expect(slip().getByText(amount, { exact: true })).toBeVisible();
      await expect(slip().getByText(words("pay.vat_excluded"), { exact: true })).toBeVisible();
      await expect(slip().getByText(words("pay.field.total"), { exact: true })).toBeVisible();
      await expect(slip().getByText(total, { exact: true })).toBeVisible();
      await expect(page.getByText(words("pay.text.write_reference"))).toBeVisible();
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    }
  });
}

// The walk above stands the door in, because that server has plans off and no
// domain. These two stand a hosted door up themselves, on the binary the
// suite already built, and forward the browser's `/api` with the Host the
// browser used. `route.fetch` would rewrite that Host, and the door compares
// it to the domain, so the forward is a plain request. The code is not in
// the answer; a debug build writes it to the log when asked. The event
// stream never ends, so it is answered here instead of being proxied.

const DOOR_PORT = 30173;
const DOOR_BINARY = join(dirname(fileURLToPath(import.meta.url)), "../../../../target/debug/xlarge-server");
const HOP = new Set([
  "host",
  "accept-encoding",
  "content-length",
  "connection",
  "keep-alive",
  "transfer-encoding",
  "upgrade",
  "proxy-connection",
  "te",
  "trailer",
]);

let door: DoorChild | undefined;
let doorRoot = "";
let doorLog = "";

type Words = (code: string) => string;
type Asked = { asked: Record<string, unknown>[]; opened: Record<string, unknown>[] };
type Pick = {
  kind: string[];
  drop: string;
  extra: string;
  picked: string[];
  names: Map<string, string>;
};
type Priced = { currency: string; cap: number; lines: { app: string; amount: number }[] };

function callDoor(
  port: number,
  path: string,
  host: string,
  method: string,
  headers: Record<string, string>,
  body: string | null,
): Promise<{ status: number; type: string; body: string; outcome: string }> {
  return new Promise((resolve, reject) => {
    const req = httpRequest(
      { agent: false, hostname: "127.0.0.1", port, path, method, headers },
      (res) => {
        res.setEncoding("utf8");
        let received = "";
        res.on("data", (chunk) => {
          received += chunk;
        });
        res.on("end", () => {
          const raw = res.headers["content-type"];
          const type = Array.isArray(raw) ? (raw[0] ?? "application/octet-stream") : (raw ?? "application/octet-stream");
          resolve({ status: res.statusCode ?? 502, type, body: received, outcome: String(res.headers["x-xl-outcome"] ?? "") });
        });
      },
    );
    req.setTimeout(60_000, () => req.destroy(new Error("the trial door took too long")));
    req.on("error", reject);
    if (body) req.write(body);
    req.end();
  });
}

function remember(chunk: string): void {
  doorLog += chunk;
}

function logSince(from: number): string {
  return doorLog.slice(from).replace(/\u001b\[[0-9;]*m/g, "");
}

function childEnv(): Record<string, string> {
  return {
    PATH: "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin",
    HOME: homedir(),
    TMPDIR: tmpdir(),
    RUST_LOG: "info",
    XLARGE_CODE_TO_LOG: "1",
    XLARGE_WALK_MAIL_DNS: "1",
    RUST_MIN_STACK: "16777216",
    XLARGE_DEV_PASSWORD: DEVELOPER_PASSWORD,
  };
}

async function startDoor(): Promise<void> {
  if (!existsSync(DOOR_BINARY)) throw new Error(`the trial door's binary is not built: ${DOOR_BINARY}`);
  doorLog = "";
  doorRoot = mkdtempSync(join(tmpdir(), "xlarge-pick-"));
  const files = join(doorRoot, "files");
  mkdirSync(files);
  door = spawn(
    DOOR_BINARY,
    [
      "--db",
      "mem://",
      "--pos",
      "on",
      "--helper",
      "off",
      "--guard",
      "testing",
      "--rate-per-minute",
      "100000",
      "--files",
      files,
      "serve",
      "--port",
      String(DOOR_PORT),
      "--domain",
      "localhost",
      // Serve the front door, but do not provision demo workspaces while
      // the walk is provisioning two real trials.
      "--sandboxes",
      "0",
      "--legal",
      "https://legal.example",
      "--plans",
      "on",
      "--sign-up-terms",
      "2026-10",
      "--sign-ups-per-day",
      "20",
    ],
    { cwd: join(dirname(DOOR_BINARY), "../.."), env: childEnv(), stdio: ["ignore", "pipe", "pipe"] },
  );
  door.stdout.setEncoding("utf8");
  door.stderr.setEncoding("utf8");
  door.stdout.on("data", remember);
  door.stderr.on("data", remember);
  const child = door;
  if (!child) throw new Error("the trial door did not start");
  const deadline = Date.now() + 150_000;
  let last = "";
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(`the trial door exited ${child.exitCode}\n${logSince(0).slice(-2000)}`);
    }
    try {
      const answer = await callDoor(DOOR_PORT, "/health", "localhost", "GET", { host: "localhost", connection: "close" }, null);
      last = answer.body;
      if (answer.status === 200 && last.includes("ok")) return;
    } catch (error) {
      last = error instanceof Error ? error.message : "not yet";
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  throw new Error(`the trial door did not answer /health\n${last}\n${logSince(0).slice(-2000)}`);
}

async function stopDoor(): Promise<void> {
  const child = door;
  door = undefined;
  if (child && child.exitCode === null) {
    try {
      child.kill("SIGTERM");
    } catch {
      // Already gone.
    }
    const died = await new Promise<boolean>((resolve) => {
      const timer = setTimeout(() => resolve(false), 2_000);
      child.once("exit", () => {
        clearTimeout(timer);
        resolve(true);
      });
    });
    if (!died) {
      try {
        child.kill("SIGKILL");
      } catch {
        // Already gone.
      }
    }
  }
  doorLog = "";
  if (doorRoot) {
    rmSync(doorRoot, { recursive: true, force: true });
    doorRoot = "";
  }
}

function forwarded(headers: Record<string, string>, host: string): Record<string, string> {
  const out: Record<string, string> = { host };
  for (const [name, value] of Object.entries(headers)) {
    if (HOP.has(name.toLowerCase())) continue;
    out[name] = value;
  }
  return out;
}

async function fulfill(route: { fulfill(options: { status: number; headers: Record<string, string>; body: string }): Promise<void> }, status: number, contentType: string, body: string, outcome = ""): Promise<void> {
  try {
    await route.fulfill({ status, headers: { "content-type": contentType, ...(outcome && { "x-xl-outcome": outcome }) }, body });
  } catch {
    // The browser left before this answer landed.
  }
}

async function arm(page: Page): Promise<void> {
  await page.route("**/api/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.hostname !== "localhost" && !url.hostname.endsWith(".localhost")) {
      await route.continue();
      return;
    }
    if (url.pathname === "/api/v1/events" || url.pathname === "/api/v1/follow") {
      await fulfill(route, 200, "text/event-stream", "retry: 60000\n\n");
      return;
    }
    const body = request.postData();
    try {
      const answered = await callDoor(
        DOOR_PORT,
        `${url.pathname}${url.search}`,
        url.host,
        request.method(),
        forwarded(request.headers(), url.host),
        body,
      );
      await fulfill(route, answered.status, answered.type, answered.body, answered.outcome);
    } catch (error) {
      await fulfill(route, 502, "text/plain", error instanceof Error ? error.message : "the trial door did not answer");
    }
  });
}

function clientOrigin(): string {
  const base = test.info().project.use.baseURL;
  if (!base) throw new Error("the walk has no address");
  const url = new URL(base);
  url.hostname = "localhost";
  return url.origin;
}

function codesIn(text: string): string[] {
  const found: string[] = [];
  for (const line of text.split("\n")) {
    if (!line.includes("development delivery")) continue;
    const code = /code=("?)(\d{6})\1/.exec(line)?.[2];
    if (code) found.push(code);
  }
  return found;
}

async function readCode(from: number): Promise<string> {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    const code = codesIn(logSince(from)).at(-1);
    if (code) return code;
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  throw new Error(`no code in the trial door's log\n${logSince(from).slice(-1500)}`);
}

function watchSignUp(page: Page): Asked {
  const asked: Record<string, unknown>[] = [];
  const opened: Record<string, unknown>[] = [];
  page.on("request", (request) => {
    if (request.method() !== "POST") return;
    const url = request.url();
    const code = url.includes("/api/v1/sign-up/code");
    const open = !code && /\/api\/v1\/sign-up(?:\?|$)/.test(url);
    if (!code && !open) return;
    const raw = request.postData();
    if (!raw) return;
    let body: unknown;
    try {
      body = JSON.parse(raw) as unknown;
    } catch {
      return;
    }
    if (typeof body !== "object" || body === null) return;
    const record = body as Record<string, unknown>;
    if (code) asked.push(record);
    else opened.push(record);
  });
  return { asked, opened };
}

async function readJson(page: Page, path: string): Promise<unknown> {
  return page.evaluate(async (path) => {
    const response = await fetch(path);
    if (!response.ok) throw new Error(`${path} answered ${response.status}`);
    return response.json();
  }, path);
}

function asRecord(value: unknown, why: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null) throw new Error(why);
  return value as Record<string, unknown>;
}

function strings(value: unknown, why: string): string[] {
  if (!Array.isArray(value)) throw new Error(why);
  const out: string[] = [];
  for (const one of value) {
    if (typeof one !== "string") throw new Error(why);
    out.push(one);
  }
  return out;
}

/** A kind's ticks, then one untick and one tick. The unticked app is one
 *  nothing that stays needs, so the door does not turn it back on. */
function chooseSet(kind: string[], apps: { key: string; edition: string }[], needs: Map<string, string[]>): {
  drop: string;
  extra: string;
  picked: string[];
} {
  const extra = apps.find((app) => {
    if (app.edition !== "community" || kind.includes(app.key)) return false;
    return (needs.get(app.key) ?? []).every((need) => kind.includes(need));
  })?.key;
  if (!extra) throw new Error("the catalog has no community app to add to this kind");
  const drop = kind.find((key) => {
    const staying = [...kind.filter((other) => other !== key), extra];
    return staying.every((other) => !(needs.get(other) ?? []).includes(key));
  });
  if (!drop) throw new Error("every ticked app is needed by another, so none can be unticked");
  const picked = [...kind.filter((key) => key !== drop), extra];
  if (picked.length === 0 || picked.length > 10) throw new Error(`the set has ${picked.length} apps`);
  return { drop, extra, picked };
}

async function openTry(page: Page): Promise<Words> {
  await arm(page);
  const origin = clientOrigin();
  await page.goto(`${origin}/try`);
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await page.goto(`${origin}/try`);
  const text = await labels(page);
  expect(await page.evaluate(() => window.sessionStorage.getItem("xlarge.session"))).toBeNull();
  await expect(page.getByRole("region", { name: text("sign_up.page.title") })).toBeVisible({ timeout: 15_000 });
  return text;
}

async function loadPick(page: Page, text: Words): Promise<Pick> {
  const about = asRecord(await readJson(page, "/api/v1/sign-up"), "sign-up");
  if (about.plans !== true) throw new Error("the trial door is not taking a plan");
  const limit = about.appLimit;
  if (typeof limit !== "number") throw new Error("the form has no limit");
  const kind = strings(asRecord(about.kindApps, "kinds").cafe, "the cafe kind has no apps");
  if (kind.length === 0) throw new Error("the cafe kind has no apps");
  const names = new Map<string, string>();
  const brief: { key: string; edition: string }[] = [];
  for (const raw of stringsOfApps(about.apps)) {
    names.set(raw.key, raw.name);
    brief.push({ key: raw.key, edition: raw.edition });
  }
  const catalog = asRecord(await readJson(page, "/api/v1/apps"), "catalog");
  const needs = new Map<string, string[]>();
  const catalogApps = catalog.apps;
  if (!Array.isArray(catalogApps)) throw new Error("the catalog has no apps");
  for (const raw of catalogApps) {
    const app = asRecord(raw, "catalog app");
    if (typeof app.key !== "string") throw new Error("a catalog app has no key");
    needs.set(app.key, strings(app.needs, `the catalog did not say what ${app.key} needs`));
  }
  for (const key of kind) {
    if (!needs.has(key)) throw new Error(`the catalog did not say what ${key} needs`);
  }
  const chosen = chooseSet(kind, brief, needs);
  if (chosen.picked.length > limit) throw new Error("the set is over the ten");
  for (const key of [...chosen.picked, chosen.drop]) {
    const shown = names.get(key);
    if (!shown) throw new Error(`the form does not show ${key}`);
    expect(text(`app.${key}.name`)).toBe(shown);
  }
  return { kind, ...chosen, names };
}

function stringsOfApps(value: unknown): { key: string; edition: string; name: string }[] {
  if (!Array.isArray(value)) throw new Error("the form has no catalog");
  const out: { key: string; edition: string; name: string }[] = [];
  for (const raw of value) {
    const app = asRecord(raw, "app");
    const name = asRecord(app.name, "name");
    if (typeof app.key !== "string" || typeof app.edition !== "string" || typeof name.tr !== "string") {
      throw new Error("an app is incomplete");
    }
    out.push({ key: app.key, edition: app.edition, name: name.tr });
  }
  return out;
}

function named(names: Map<string, string>, key: string): string {
  const name = names.get(key);
  if (!name) throw new Error(`no name for ${key}`);
  return name;
}

async function tickSet(form: Locator, text: Words, pick: Pick): Promise<void> {
  await form.getByLabel(text("sign_up.field.kind")).selectOption("cafe");
  for (const key of pick.kind) {
    await expect(form.getByRole("checkbox", { name: named(pick.names, key), exact: true })).toBeChecked();
  }
  await form.getByRole("checkbox", { name: named(pick.names, pick.drop), exact: true }).uncheck();
  await form.getByRole("checkbox", { name: named(pick.names, pick.extra), exact: true }).check();
  for (const key of pick.picked) {
    await expect(form.getByRole("checkbox", { name: named(pick.names, key), exact: true })).toBeChecked();
  }
  await expect(form.getByRole("checkbox", { name: named(pick.names, pick.drop), exact: true })).not.toBeChecked();
}

async function fillWho(form: Locator, text: Words, company: string, email: string): Promise<string> {
  await form.getByLabel(text("sign_up.field.email"), { exact: true }).fill(email);
  await form.getByLabel(text("sign_up.field.name"), { exact: true }).fill("Ayse Kuzey");
  await form.getByLabel(text("sign_up.field.company"), { exact: true }).fill(company);
  const tax = email.startsWith("a") ? "1234567890" : email.startsWith("b") ? "0010000009" : "10000000146";
  await form.getByLabel(text("sign_up.field.tax")).fill(tax);
  const field = form.getByLabel(text("sign_up.field.workspace"));
  await expect(field).not.toHaveValue("");
  const workspace = await field.inputValue();
  if (!/^[a-z][a-z0-9-]*[a-z0-9]$/.test(workspace) || workspace.length < 3 || workspace.length > 30 || workspace.includes("--")) {
    throw new Error(`the workspace address ${workspace} is not one the door accepts`);
  }
  await form.getByRole("checkbox", { name: text("sign_up.field.terms") }).check();
  return workspace;
}

async function ask(form: Locator, text: Words, asked: Record<string, unknown>[], email: string, apps: string[]): Promise<string> {
  const before = asked.length;
  const from = doorLog.length;
  await form.getByRole("button", { name: text("sign_up.action.code") }).click();
  await expect(form.getByLabel(text("sign_up.field.code"), { exact: true })).toBeVisible({ timeout: 30_000 });
  await expect.poll(() => asked.length).toBeGreaterThan(before);
  const sent = asked.at(-1);
  if (!sent) throw new Error("the code was not asked for");
  expect(sent.apps).toEqual(apps);
  expect(sent.email).toBe(email);
  expect(sent.price).toBeUndefined();
  expect(sent.currency).toBeUndefined();
  expect(sent.version).toBeUndefined();
  expect(sent.priceVersion).toBeUndefined();
  return readCode(from);
}

async function wrongCode(form: Locator, text: Words, code: string): Promise<void> {
  const wrong = code === "000000" ? "111111" : "000000";
  await form.getByLabel(text("sign_up.field.code"), { exact: true }).fill(wrong);
  await form.getByRole("button", { name: text("sign_up.action.open") }).click();
  await expect(form.getByRole("alert")).toHaveText(text("sign_up.wrong_code"));
}

async function bringBack(
  page: Page,
  form: Locator,
  text: Words,
  email: string,
  workspace: string,
  code: string,
  opened: Record<string, unknown>[],
): Promise<void> {
  const before = opened.length;
  const signingUp = page.waitForResponse(
    (response) => response.request().method() === "POST" && new URL(response.url()).pathname === "/api/v1/sign-up",
  );
  await form.getByLabel(text("sign_up.field.code"), { exact: true }).fill(code);
  await form.getByRole("button", { name: text("sign_up.action.open") }).click();
  const answer = await signingUp;
  expect(answer.ok(), `sign-up returned HTTP ${answer.status()}`).toBeTruthy();
  expect(opened.length).toBeGreaterThan(before);
  const brought = opened.at(-1);
  if (!brought) throw new Error("the code was not brought back");
  expect(Object.keys(brought).sort()).toEqual(["code", "email"]);
  expect(brought.email).toBe(email);
  expect(brought.code).toBe(code);
  const port = new URL(clientOrigin()).port;
  await page.waitForURL(`http://${workspace}.localhost:${port}/**`);
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 30_000,
  });
}

async function shownMoney(page: Page, amount: number, currency: string, language: string): Promise<string> {
  return page.evaluate(
    ({ amount, currency, language }) => {
      const negative = amount < 0;
      const minor = Math.abs(Math.trunc(amount));
      const text = `${negative ? "-" : ""}${Math.trunc(minor / 100)}.${String(minor % 100).padStart(2, "0")}`;
      return new Intl.NumberFormat(language, { style: "currency", currency }).format(text as unknown as number);
    },
    { amount, currency, language },
  );
}

function serverMoney(minor: number, currency: string): string {
  const negative = minor < 0;
  const abs = Math.abs(Math.trunc(minor));
  return `${negative ? "-" : ""}${Math.trunc(abs / 100)}.${String(abs % 100).padStart(2, "0")} ${currency}`;
}

function sentence(template: string, params: Record<string, string>, text: Words): string {
  return template.replace(/\{(\w+)\}/g, (_whole, key: string) => {
    const given = params[key];
    if (given === undefined) return "…";
    try {
      return text(given);
    } catch {
      return given;
    }
  });
}

async function expectPrices(page: Page, form: Locator, text: Words, pick: Pick): Promise<Priced> {
  await expect(form.getByText(text("sign_up.price.trial"))).toBeVisible();
  const body = asRecord(
    await readJson(page, `/api/v1/prices?country=TR&apps=${encodeURIComponent(pick.picked.join(","))}`),
    "prices",
  );
  if (body.currency !== "TRY") throw new Error(`the form's language priced in ${String(body.currency)}`);
  const published = asRecord(body.picked, "picked");
  const month = published.month;
  if (typeof month !== "number") throw new Error("the set has no month");
  const cap = asRecord(body.list, "list").cap;
  if (typeof cap !== "number") throw new Error("the list has no cap");
  const lines: { app: string; amount: number }[] = [];
  if (!Array.isArray(published.lines)) throw new Error("the set has no lines");
  for (const raw of published.lines) {
    const line = asRecord(raw, "line");
    if (typeof line.app !== "string" || typeof line.amount !== "number") throw new Error("a line is incomplete");
    lines.push({ app: line.app, amount: line.amount });
  }
  const currency = "TRY";
  const set = form.locator("p").filter({ hasText: text("sign_up.price.set") });
  await expect(set).toContainText(await shownMoney(page, month, currency, "tr"));
  await expect(set).toContainText(text("site.price.vat"));
  const due = form.locator("p").filter({ hasText: text("sign_up.price.trial") });
  await expect(due).toContainText(await shownMoney(page, 0, currency, "tr"));
  for (const key of pick.picked) {
    const line = lines.find((one) => one.app === key);
    if (!line) throw new Error(`no published month for ${key}`);
    const row = form.getByRole("checkbox", { name: named(pick.names, key), exact: true }).locator("xpath=ancestor::div[1]");
    await expect(row).toContainText(await shownMoney(page, line.amount, currency, "tr"));
    await expect(row).toContainText(text("site.price.vat"));
    await expect(row).toContainText(text("site.price.a_month"));
  }
  return { currency, cap, lines };
}

async function expectSet(page: Page, text: Words, pick: Pick): Promise<void> {
  await expect(page.getByText(text("shell.text.trial").replaceAll("{days}", "30")).first()).toBeVisible();
  await openEntry(page, text("workspace.nav.modules"));
  await expect(page.getByRole("heading", { name: text("workspace.title.modules") }).first()).toBeVisible();
  const table = page.getByRole("table");
  await expect(table).toHaveCount(1);
  const on = text("workspace.state.on");
  const off = text("workspace.state.off");
  for (const key of pick.picked) {
    const row = table.getByRole("row").filter({ has: page.getByRole("cell", { name: named(pick.names, key), exact: true }) });
    await expect(row.getByRole("cell", { name: on, exact: true })).toBeVisible();
  }
  const left = table.getByRole("row").filter({ has: page.getByRole("cell", { name: named(pick.names, pick.drop), exact: true }) });
  await expect(left.getByRole("cell", { name: off, exact: true })).toBeVisible();
  await expect(table.getByRole("cell", { name: "partners", exact: true })).toHaveCount(0);
  await expect(table.getByRole("row").filter({ has: page.getByRole("cell", { name: on, exact: true }) })).toHaveCount(pick.picked.length);
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") }).first()).toBeVisible();
}

async function expectBill(page: Page, text: Words, pick: Pick, priced: Priced): Promise<void> {
  await openEntry(page, text("workspace.nav.subscription"));
  await expect(page.getByRole("heading", { name: text("workspace.title.subscription") }).first()).toBeVisible();
  const zero = serverMoney(0, priced.currency);
  const due = sentence(
    text("pay.text.before"),
    { period: "workspace.period.month", net: zero, vat: "20", kdv: zero, total: zero, how: "pay.how.card" },
    text,
  );
  await expect(page.getByText(due)).toBeVisible();
  const cap = sentence(text("workspace.text.cap"), { monthly: zero, cap: serverMoney(priced.cap, priced.currency) }, text);
  await expect(page.getByText(cap)).toBeVisible();
  for (const key of pick.picked) {
    const line = priced.lines.find((one) => one.app === key);
    if (!line) throw new Error(`no published month for ${key}`);
    const row = page
      .getByRole("row")
      .filter({ has: page.getByRole("cell", { name: named(pick.names, key), exact: true }) })
      .first();
    await expect(row.getByRole("cell", { name: serverMoney(line.amount, priced.currency), exact: true })).toBeVisible();
    await expect(row.getByRole("cell", { name: "30", exact: true })).toBeVisible();
  }
}

test.describe("a hosted door stood up inside the test", () => {
  test.describe.configure({ timeout: 240_000 });
  test.beforeAll(async () => {
    test.setTimeout(180_000);
    await startDoor();
  });
  test.afterAll(async () => {
    await stopDoor();
  });

  test("keeps the picked apps across sign-up into a trial", async ({ page }) => {
    const text = await openTry(page);
    const pick = await loadPick(page, text);
    const stamp = unique();
    const watched = watchSignUp(page);
    const form = page.getByRole("region", { name: text("sign_up.page.title") });
    await tickSet(form, text, pick);
    const email = `a${stamp}@beta-kimya.com.tr`;
    const workspace = await fillWho(form, text, `Cafe a ${stamp}`, email);
    const code = await ask(form, text, watched.asked, email, pick.picked);
    await wrongCode(form, text, code);
    await bringBack(page, form, text, email, workspace, code, watched.opened);
    await expectSet(page, text, pick);

    await page.goto(`${clientOrigin()}/try`);
    expect(await page.evaluate(() => window.sessionStorage.getItem("xlarge.session"))).toBeNull();
    const again = page.getByRole("region", { name: text("sign_up.page.title") });
    await expect(again).toBeVisible();
    const otherEmail = `b${stamp}@kuzeykafe.com.tr`;
    const otherWorkspace = await fillWho(again, text, `Cafe b ${stamp}`, otherEmail);
    await again.getByLabel(text("sign_up.field.kind")).selectOption("cafe");
    for (const key of pick.kind) {
      await expect(again.getByRole("checkbox", { name: named(pick.names, key), exact: true })).toBeChecked();
    }
    const first = await ask(again, text, watched.asked, otherEmail, pick.kind);
    await again.getByRole("button", { name: text("sign_up.action.back") }).click();
    await tickSet(again, text, pick);
    const second = await ask(again, text, watched.asked, otherEmail, pick.picked);
    expect(second).not.toBe(first);
    await wrongCode(again, text, first);
    await bringBack(page, again, text, otherEmail, otherWorkspace, second, watched.opened);
    await expectSet(page, text, pick);
  });

  test("starts the trial of the picked apps", async ({ page }) => {
    const text = await openTry(page);
    const pick = await loadPick(page, text);
    const stamp = unique();
    const watched = watchSignUp(page);
    const form = page.getByRole("region", { name: text("sign_up.page.title") });
    await tickSet(form, text, pick);
    const priced = await expectPrices(page, form, text, pick);
    const email = `c${stamp}@ornek-beta.com.tr`;
    const workspace = await fillWho(form, text, `Cafe c ${stamp}`, email);
    const code = await ask(form, text, watched.asked, email, pick.picked);
    await bringBack(page, form, text, email, workspace, code, watched.opened);
    await expectSet(page, text, pick);
    await expectBill(page, text, pick, priced);
  });
});
