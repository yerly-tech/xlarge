import { expect, test, type Page } from "@playwright/test";
import { pickLanguage, press, revealEntry, signIn, unique } from "./session";

// YerlyBot opens the invoice list (spec 150, A2) and the booking dialog
// filled in (spec 150, B2). The company's model is the in-process stand-in,
// so this walk never calls a provider. The runs share one workspace and one
// developer with the blind-mode walk, so this file lives in that project and
// puts the walks' model back before it ends.

test.describe.configure({ mode: "serial" });

/** Digits become letters, so a display name is not also a long number. */
function letters(stamp: string): string {
  return stamp.replace(/\d/g, (digit) => "abcdefghij"[Number(digit)] ?? "x");
}

/** The chip's own words, up to the screen it names. */
function chipPrefix(template: string): string {
  const cut = template.indexOf("{");
  return (cut === -1 ? template : template.slice(0, cut)).trim();
}

// turkish-on-purpose: the ask is the sentence spec 150 names, with the customer's name in front.
function askFor(lang: string, name: string): string {
  if (lang === "tr") return `${name} faturalarını aç`;
  // german-on-purpose: the stand-in matches "rechnungen", and the chip is the German sentence.
  if (lang === "de") return `Rechnungen von ${name} öffnen`;
  return `open the invoices of ${name}`;
}

// turkish-on-purpose: the booking sentence spec 150 names, with the customer's name in it.
function askToBook(lang: string, name: string): string {
  if (lang === "tr") return `Yarın 10'a ${name} randevu`;
  return `appointment tomorrow at 10 for ${name}`;
}

/** Tomorrow at 10:00 where the workspace is. The server resolves "tomorrow"
 *  as the next calendar day in Istanbul, not as twenty-four hours from now. */
function tomorrowAtTen(): string {
  const parts = new Intl.DateTimeFormat("en-CA", {
    timeZone: "Europe/Istanbul",
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  }).formatToParts(new Date());
  const year = Number(parts.find((part) => part.type === "year")?.value);
  const month = Number(parts.find((part) => part.type === "month")?.value);
  const day = Number(parts.find((part) => part.type === "day")?.value);
  const next = new Date(Date.UTC(year, month - 1, day + 1));
  const y = next.getUTCFullYear();
  const m = String(next.getUTCMonth() + 1).padStart(2, "0");
  const d = String(next.getUTCDate()).padStart(2, "0");
  return `${y}-${m}-${d}T10:00`;
}

async function speak(page: Page, lang: string): Promise<(code: string) => string> {
  const response = await page.request.get(`/api/v1/i18n/${lang}`);
  const raw = await response.text();
  expect(response.ok(), raw).toBeTruthy();
  const words = JSON.parse(raw) as Record<string, string>;
  return (code) => {
    const found = words[code];
    if (found === undefined) throw new Error(`the dictionary has no text for ${code}`);
    return found;
  };
}

async function call(
  page: Page,
  token: string,
  action: string,
  context: Record<string, unknown> = {},
): Promise<Record<string, unknown>> {
  const response = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action, context },
  });
  const raw = await response.text();
  expect(response.ok(), `${action}: ${raw}`).toBeTruthy();
  return JSON.parse(raw) as Record<string, unknown>;
}

/** Take the workspace model away, so the company's stand-in answers. */
async function companyOn(page: Page, token: string): Promise<void> {
  const shown = await call(page, token, "agents.model");
  if (shown.model) await call(page, token, "agents.remove_model");
  await call(page, token, "agents.lend", { rights: "agents.reading" });
}

async function restore(page: Page, token: string): Promise<void> {
  const shown = await call(page, token, "agents.model");
  if (shown.model) return;
  await call(page, token, "agents.set_model", {
    place: "local",
    endpoint: "walk-model",
    model: "walk-model",
  });
}

function watchActions(page: Page): { count: (action: string) => number } {
  const counts = new Map<string, number>();
  page.on("request", (request) => {
    if (request.method() !== "POST" || !request.url().endsWith("/api/v1/action")) return;
    try {
      const body = request.postDataJSON() as { action?: unknown } | null;
      const action = body?.action;
      const name =
        typeof action === "string"
          ? action
          : action && typeof action === "object" && typeof (action as { name?: unknown }).name === "string"
            ? (action as { name: string }).name
            : null;
      if (name) counts.set(name, (counts.get(name) ?? 0) + 1);
    } catch {
      // A body that is not JSON is not an action.
    }
  });
  return { count: (action) => counts.get(action) ?? 0 };
}

async function bookedFor(page: Page, token: string, name: string): Promise<number> {
  const listed = await call(page, token, "appointment.list", {});
  const rows = listed.rows;
  if (!Array.isArray(rows)) return 0;
  return rows.filter((row) => {
    if (!row || typeof row !== "object") return false;
    return (row as { partnerName?: unknown }).partnerName === name;
  }).length;
}

function watch(page: Page): { asks: () => number } {
  let asks = 0;
  page.on("request", (request) => {
    if (request.method() !== "POST" || !request.url().endsWith("/api/v1/action")) return;
    try {
      const body = request.postDataJSON() as { action?: unknown } | null;
      if (body?.action === "agents.ask") asks += 1;
    } catch {
      // A body that is not JSON is not an ask.
    }
  });
  return { asks: () => asks };
}

async function menu(page: Page, label: string, text: (code: string) => string): Promise<void> {
  const entry = page.getByRole("button", { name: label, exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

for (const lang of ["tr", "en", "de"] as const) {
  for (const [width, height, size] of [
    [390, 844, "phone"],
    [1440, 900, "desk"],
  ] as const) {
    test(`an open shows the chip and one undo at ${width} in ${lang} (${size})`, async ({ page }) => {
      test.setTimeout(120_000);
      await page.setViewportSize({ width, height });
      const seen = watch(page);
      let token = "";
      try {
        token = await signIn(page);
        const door = await speak(page, "tr");
        await pickLanguage(page, lang, door("shell.settings"));
        const text = await speak(page, lang);
        await expect(
          page.getByRole("button", { name: text("helper.open"), exact: true }),
        ).toBeVisible({ timeout: 15_000 });
        const before = (await page.getByRole("heading", { level: 1 }).first().textContent()) ?? "";

        await companyOn(page, token);
        const mark = letters(unique());
        const named = `Quill${mark}`;
        const other = `Lantern${mark}`;
        const customer = await call(page, token, "partners.create", { name: named, kind: "customer" });
        const someone = await call(page, token, "partners.create", { name: other, kind: "customer" });
        await call(page, token, "invoice.create", { partner: customer.id });
        await call(page, token, "invoice.create", { partner: someone.id });

        await page.getByRole("button", { name: text("helper.open"), exact: true }).click();
        const bubble = page.getByRole("dialog", { name: text("helper.title") });
        const box = bubble.getByRole("textbox", { name: text("helper.ask") });
        await box.fill(askFor(lang, named));
        const asks = seen.asks();
        await bubble.getByRole("button", { name: text("agents.action.ask"), exact: true }).click();

        const chip = page.locator("[data-open-chip='true']");
        await expect(chip).toBeVisible({ timeout: 45_000 });
        await expect(chip).toContainText(chipPrefix(text("helper.opened_about")));
        await expect(chip).toContainText(text("invoice.title.invoices"));
        await expect(chip).toContainText(named);
        await expect(page.getByRole("heading", { level: 1, name: text("invoice.title.invoices") })).toBeVisible();
        const search = page.getByRole("searchbox", { name: text("list.search") });
        await expect(search).toHaveValue("");
        await expect(search).not.toHaveValue(named);
        await expect(page.getByRole("cell", { name: named, exact: true })).toBeVisible();
        await expect(page.getByRole("cell", { name: other, exact: true })).toHaveCount(0);

        expect(seen.asks()).toBe(asks + 1);
        // The bubble covers the chip on a phone. Closing it is how the chip
        // is used: it sits on the shell, and undo does not call the model.
        await bubble.getByRole("button", { name: text("helper.close"), exact: true }).click();
        await expect(bubble).toBeHidden();
        await chip.getByRole("button", { name: text("helper.undo"), exact: true }).click();
        await expect(chip).toHaveCount(0);
        await expect(page.getByRole("heading", { level: 1 }).first()).toHaveText(before);
        expect(seen.asks()).toBe(asks + 1);

        await menu(page, text("invoice.nav.invoices"), text);
        await expect(page.getByRole("cell", { name: named, exact: true })).toBeVisible();
        await expect(page.getByRole("cell", { name: other, exact: true })).toBeVisible();
      } finally {
        if (token) await restore(page, token);
      }
    });
  }
}

for (const lang of ["tr", "en"] as const) {
  for (const [width, height, size] of [
    [390, 844, "phone"],
    [1440, 900, "desk"],
  ] as const) {
    test(`a filled booking waits for the form's button at ${width} in ${lang} (${size})`, async ({ page }) => {
      test.setTimeout(180_000);
      await page.setViewportSize({ width, height });
      const posts = watchActions(page);
      let token = "";
      try {
        token = await signIn(page);
        const door = await speak(page, "tr");
        await pickLanguage(page, lang, door("shell.settings"));
        const text = await speak(page, lang);
        await expect(page.getByRole("button", { name: text("helper.open"), exact: true })).toBeVisible({
          timeout: 15_000,
        });
        const before = (await page.getByRole("heading", { level: 1 }).first().textContent()) ?? "";
        await companyOn(page, token);
        const mark = letters(unique());
        const named = `Quill${mark}`;
        const kind = `Visit${mark}`;
        await call(page, token, "partners.create", { name: named, kind: "customer" });
        await call(page, token, "appointment.create_type", {
          name: kind,
          minutes: 30,
          capacity: 2,
          bookable: true,
          weekdays: "1-7",
          opens: "09:00",
          closes: "17:00",
        });
        expect(await bookedFor(page, token, named)).toBe(0);

        const chip = page.locator("[data-open-chip='true']");
        const booking = () => page.getByRole("dialog", { name: text("appointment.action.create") });
        const ask = async (sentence: string): Promise<void> => {
          // On a phone the open button hides while the bubble is open. A
          // second ask uses the bubble that is already there.
          const opener = page.getByRole("button", { name: text("helper.open"), exact: true });
          if (await opener.isVisible()) await opener.click();
          const bubble = page.getByRole("dialog", { name: text("helper.title") });
          await bubble.getByRole("textbox", { name: text("helper.ask") }).fill(sentence);
          await bubble.getByRole("button", { name: text("agents.action.ask"), exact: true }).click();
          await expect(booking()).toBeVisible({ timeout: 45_000 });
          await expect(booking().getByRole("combobox", { name: text("appointment.field.partner"), exact: true }).locator("option:checked")).toHaveText(named);
          await expect(booking().getByLabel(text("appointment.field.starts_at"), { exact: true })).toHaveValue(tomorrowAtTen());
          await expect(booking().getByRole("combobox", { name: text("appointment.field.type"), exact: true })).toHaveValue("");
          await expect(page.getByRole("group", { name: text("helper.choose") })).toHaveCount(0);
          expect(posts.count("appointment.create")).toBe(0);
          // The dialog's veil covers the bubble on a phone, so a click at
          // the close button's place hits the veil. The button itself still
          // closes the bubble, and the dialog stays.
          await bubble
            .getByRole("button", { name: text("helper.close"), exact: true })
            .evaluate((button: HTMLButtonElement) => button.click());
          await expect(bubble).toBeHidden();
        };

        await ask(askToBook(lang, named));
        await expect(chip).toBeVisible();
        await expect(chip).toContainText(named);
        await chip.getByRole("button", { name: text("helper.undo"), exact: true }).click();
        await expect(chip).toHaveCount(0);
        await expect(booking()).toBeHidden();
        await expect(page.getByRole("heading", { level: 1 }).first()).toHaveText(before);
        expect(posts.count("appointment.create")).toBe(0);
        expect(await bookedFor(page, token, named)).toBe(0);

        await ask(askToBook(lang, named));
        await chip.getByRole("button", { name: text("helper.dismiss_open"), exact: true }).click();
        await expect(chip).toHaveCount(0);
        await expect(booking()).toBeVisible();
        await expect(page.getByRole("heading", { level: 1, name: text("appointment.title.list") })).toBeVisible();
        expect(posts.count("appointment.create")).toBe(0);
        await booking().getByRole("combobox", { name: text("appointment.field.type"), exact: true }).selectOption({ label: kind });
        await booking().getByRole("button", { name: text("appointment.action.create"), exact: true }).click();
        await expect(page.getByRole("heading", { name: kind })).toBeVisible({ timeout: 15_000 });
        await expect(page.getByText(named, { exact: true }).first()).toBeVisible();
        expect(posts.count("appointment.create")).toBe(1);
        expect(await bookedFor(page, token, named)).toBe(1);
        // The booking dialog has closed, so the bubble's own close is free.
        const bubble = page.getByRole("dialog", { name: text("helper.title") });
        if (await bubble.isVisible()) {
          await bubble.getByRole("button", { name: text("helper.close"), exact: true }).click();
          await expect(bubble).toBeHidden();
        }

        await press(page.getByRole("button", { name: text("appointment.action.cancel"), exact: true }));
        const cancelling = page.getByRole("dialog", { name: text("appointment.action.cancel") });
        // English names both this submit and the dialog's own cancel "Cancel".
        await cancelling.locator("button[type=submit]").click();
        await expect(page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true })).toBeVisible();
        expect(posts.count("appointment.cancel")).toBe(0);
      } finally {
        if (token) await restore(page, token);
      }
    });
  }
}
