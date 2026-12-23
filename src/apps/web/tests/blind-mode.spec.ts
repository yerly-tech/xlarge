import { expect, test, type Page } from "@playwright/test";
import { labels, pickLanguage, signIn, unique } from "./session";

// Blind mode with the company's model (spec 148, test 5). The server answers
// from the in-process stand-in, so this walk never calls a provider. The six
// runs share one workspace and one developer, so they go one after another
// and put the walks' own model back before the sweep.

test.describe.configure({ mode: "serial" });

// turkish-on-purpose: the article title is the heading the server stores, not a dictionary code
const ARTICLE: Record<string, string> = {
  tr: "Gizli mod: model ne görür, ne görmez?",
  en: "Gizli mod: what the model sees, and what it does not",
  de: "Gizli mod: Was das Modell sieht und was nicht",
};

const QUOTE = /teklif|quote|angebot/i;

/** Digits become letters, so a display name is not also a long number. */
function letters(stamp: string): string {
  return stamp.replace(/\d/g, (digit) => "abcdefghij"[Number(digit)] ?? "x");
}

function quoteFor(lang: string, name: string): string {
  if (lang === "tr") return `${name} icin teklif hazirla`;
  if (lang === "de") return `erstelle ein Angebot fur ${name}`;
  return `prepare a quote for ${name}`;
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

/** Take a workspace model away, and lend the two sets the bubble asks under. */
async function companyOn(page: Page, token: string): Promise<void> {
  const shown = await call(page, token, "agents.model");
  if (shown.model) await call(page, token, "agents.remove_model");
  await call(page, token, "agents.lend", { rights: "agents.reading" });
  await call(page, token, "agents.lend", { rights: "sales.drafting_quotes" });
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

function watch(page: Page): { asks: () => number; runs: () => number } {
  const posted: string[] = [];
  page.on("request", (request) => {
    if (request.method() !== "POST" || !request.url().endsWith("/api/v1/action")) return;
    let action = "";
    try {
      const body = request.postDataJSON() as { action?: unknown } | null;
      if (typeof body?.action === "string") action = body.action;
      else if (body?.action && typeof body.action === "object" && "name" in body.action) action = String(body.action.name);
    } catch {
      return;
    }
    if (action) posted.push(action);
  });
  return {
    asks: () => posted.filter((action) => action === "agents.ask").length,
    runs: () => posted.filter((action) => action === "report.run").length,
  };
}

function absent(haystack: string, needles: string[]): void {
  for (const needle of needles) expect(haystack, needle).not.toContain(needle);
}

for (const lang of ["tr", "en", "de"] as const) {
  for (const [width, height, size] of [
    [390, 844, "phone"],
    [1440, 900, "desk"],
  ] as const) {
    test(`blind mode at ${width} in ${lang} (${size})`, { tag: "@path" }, async ({ page }) => {
      test.setTimeout(180_000);
      await page.setViewportSize({ width, height });
      const seen = watch(page);
      let token = "";
      try {
        token = await signIn(page);
        const tr = await labels(page);
        // Exact: a chart's label can contain the same letters (Reddedildi holds "dil").
        await pickLanguage(page, lang, tr("shell.settings"));
        const text = await speak(page, lang);
        await expect(
          page.getByRole("button", { name: text("helper.open"), exact: true }),
        ).toBeVisible({ timeout: 15_000 });

        await companyOn(page, token);
        const stamp = unique();
        const mark = letters(stamp);
        const shared = `Samepartner${mark}`;
        const quoted = `Quotepartner${mark}`;
        // A phone the server keeps must be a number (spec 178): `+90` and the
        // last seven digits of this run's stamp make three distinct numbers.
        const phone = (prefix: string) => `+90${prefix}${stamp.slice(-7)}`;
        const canaries = [
          `canary-a-${mark}@walk.example`,
          `canary-b-${mark}@walk.example`,
          `canary-q-${mark}@walk.example`,
          phone("555"),
          phone("532"),
          phone("541"),
        ];
        await call(page, token, "partners.create", {
          name: shared,
          kind: "customer",
          email: canaries[0],
          phone: canaries[3],
        });
        await call(page, token, "partners.create", {
          name: shared,
          kind: "customer",
          email: canaries[1],
          phone: canaries[4],
        });
        await call(page, token, "partners.create", {
          name: quoted,
          kind: "customer",
          email: canaries[2],
          phone: canaries[5],
        });

        await page.getByRole("button", { name: text("helper.open"), exact: true }).click();
        const bubble = page.getByRole("dialog", { name: text("helper.title") });
        await expect(bubble).toBeVisible();

        // The switch is on and really disabled, so it is not in the tab order.
        // Full mode is shown and cannot be chosen.
        const mode = bubble.getByRole("switch", { name: text("helper.mode.blind") });
        await expect(mode).toBeVisible();
        await expect(mode).toBeDisabled();
        await expect(mode).toHaveAttribute("aria-checked", "true");
        const full = bubble.getByRole("button", {
          name: `${text("helper.mode.full")} ${text("helper.mode.soon")}`,
        });
        await expect(full).toBeDisabled();

        const what = bubble.getByRole("button", { name: text("helper.mode.what"), exact: true });
        await what.focus();
        await expect(what).toBeFocused();
        await what.press("Enter");
        await expect(bubble.getByRole("heading", { name: ARTICLE[lang], exact: true })).toBeVisible();
        await bubble.getByRole("button", { name: text("helper.back") }).click();
        await bubble.getByRole("button", { name: text("helper.tab.home"), exact: true }).click();

        // An empty bubble offers drafts. One that is not a quote is tapped
        // from the keyboard and comes back as a report.
        const drafts = bubble.getByRole("group", { name: text("helper.drafts") });
        await expect(drafts).toBeVisible();
        const buttons = drafts.getByRole("button");
        const count = await buttons.count();
        let picked = -1;
        for (let i = 0; i < count; i++) {
          const name = (await buttons.nth(i).innerText()).trim();
          if (!QUOTE.test(name)) {
            picked = i;
            break;
          }
        }
        expect(picked, "a draft that is not a quote").toBeGreaterThanOrEqual(0);
        const draft = buttons.nth(picked);
        await draft.focus();
        await expect(draft).toBeFocused();
        await draft.press("Enter");
        const chip = bubble.getByRole("button", { name: text("report.chip.remove") }).first();
        await expect(chip).toBeVisible({ timeout: 45_000 });
        const period = bubble.getByRole("combobox", { name: text("report.period") });
        if ((await period.count()) > 0) {
          await expect(period.first()).toContainText(text("report.period.tomorrow"));
        }
        const filters = bubble.getByRole("group", { name: text("report.period") }).getByRole("textbox");
        for (let i = 0; i < (await filters.count()); i++) {
          const name = await filters.nth(i).getAttribute("aria-label");
          expect(name, "a filter is labelled by its field").toBeTruthy();
          expect(name).not.toBe(text("report.chip.change"));
        }
        const bar = bubble.getByRole("img", { name: text("report.view.bar") });
        if ((await bar.count()) > 0) {
          const sticksOut = await bar.evaluate((node) =>
            [...node.children].some((row) => row.scrollWidth > row.clientWidth + 1),
          );
          expect(sticksOut).toBe(false);
        }
        const line = bubble.getByRole("img", { name: text("report.view.line") });
        if ((await line.count()) > 0) {
          await expect(bubble.locator(".sr-only table").first()).toBeAttached();
        }

        const sent = bubble.locator("details").filter({ hasText: text("helper.sent") });
        await expect(sent).toBeVisible();
        await sent.locator("summary").focus();
        await expect(sent.locator("summary")).toBeFocused();
        await sent.locator("summary").press("Enter");
        absent(await sent.innerText(), canaries);

        const asksBefore = seen.asks();
        const runsBefore = seen.runs();
        await chip.focus();
        await expect(chip).toBeFocused();
        await chip.press("Enter");
        await expect.poll(() => seen.runs()).toBe(runsBefore + 1);
        expect(seen.asks()).toBe(asksBefore);

        // Two partners with one name: a card, no model, then the redacted words.
        const box = bubble.getByRole("textbox", { name: text("helper.ask") });
        await box.focus();
        await expect(box).toBeFocused();
        await box.fill(`Show ${shared} record`);
        await bubble.getByRole("button", { name: text("agents.action.ask"), exact: true }).click();
        const choice = bubble.getByRole("group", { name: text("helper.choose") });
        await expect(choice).toBeVisible({ timeout: 30_000 });
        await expect(choice.getByRole("button")).toHaveCount(2);
        await expect(choice.getByText(text("helper.kind.partner")).first()).toBeVisible();
        await expect(choice.getByText(/helper\.kind\./)).toHaveCount(0);
        await expect(bubble.getByText(text("helper.sent"))).toHaveCount(0);
        const one = choice.getByRole("button").first();
        await one.focus();
        await expect(one).toBeFocused();
        await one.press("Enter");
        const redacted = bubble.locator("details").filter({ hasText: text("helper.sent") });
        await expect(redacted).toBeVisible({ timeout: 45_000 });
        await redacted.locator("summary").click();
        const words = (await redacted.locator("p.whitespace-pre-wrap").allTextContents()).join("\n");
        expect(words).toMatch(/@n\d+/);
        expect(words).not.toContain(shared);
        absent(words, canaries);
        absent(await redacted.innerText(), canaries);

        // The press creates the draft and asks once for the next step.
        await box.fill(quoteFor(lang, quoted));
        await bubble.getByRole("button", { name: text("agents.action.ask"), exact: true }).click();
        const confirm = bubble.getByRole("alertdialog", { name: text("action.confirm") });
        await expect(confirm).toBeVisible({ timeout: 45_000 });
        const yes = confirm.getByRole("button", { name: text("action.yes_go_ahead"), exact: true });
        const no = confirm.getByRole("button", { name: text("action.cancel"), exact: true });
        await yes.focus();
        await expect(yes).toBeFocused();
        await no.focus();
        await expect(no).toBeFocused();
        const beforeYes = seen.asks();
        await yes.click();
        await expect(confirm).toHaveCount(0);
        await expect.poll(seen.asks).toBe(beforeYes + 1);
        await expect(bubble).toContainText(text("agents.outcome.taken"));

        // The provider is down: the plain message, and both ways forward.
        await box.fill("walk-provider-down");
        await bubble.getByRole("button", { name: text("agents.action.ask"), exact: true }).click();
        const down = bubble.getByRole("status").filter({ hasText: text("agents.company_unavailable") });
        await expect(down).toBeVisible({ timeout: 30_000 });
        const help = down.getByRole("button", { name: text("helper.tab.help"), exact: true });
        const write = down.getByRole("button", { name: text("helper.write_to_team"), exact: true });
        await expect(help).toBeVisible();
        await expect(write).toBeVisible();
        await help.focus();
        await expect(help).toBeFocused();
        await write.focus();
        await expect(write).toBeFocused();

        // Too many steps, in the same plain way.
        await box.fill("walk-step-limit");
        await bubble.getByRole("button", { name: text("agents.action.ask"), exact: true }).click();
        await expect(
          bubble.getByRole("status").getByText(text("agent.too_many_steps")),
        ).toBeVisible({ timeout: 60_000 });
      } finally {
        if (token) {
          // A stopped ask is kept as its code. The sweep opens the latest
          // conversation and reads that code as a missing translation.
          const listed = await call(page, token, "agents.conversations");
          const rows = Array.isArray(listed.rows) ? listed.rows : [];
          for (const row of rows) {
            if (typeof row !== "object" || row === null) continue;
            const record = row as { title?: unknown; id?: unknown };
            const title = typeof record.title === "string" ? record.title : "";
            const id = typeof record.id === "string" ? record.id : "";
            if (id && title === "walk-step-limit") {
              await call(page, token, "agents.forget_conversation", { id });
            }
          }
          await restore(page, token);
        }
      }
    });
  }
}
