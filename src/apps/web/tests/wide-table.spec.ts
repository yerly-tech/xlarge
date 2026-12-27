import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// A table with more columns than fit scrolls inside its card, a state's badge
// is never cut off, a column that grows is the widest, a heading stands over
// its own cells, and a record's activities come after its own tables. The
// tables are a laboratory's, drawn in the partners list's place: their screens
// are a vertical's, and this client draws what it is sent.

type Column = { field: string; label: string; [property: string]: unknown };
type Row = Record<string, unknown>;

// turkish-on-purpose: the words the laboratory's screens were cut off at.
const WAITING = "Sonuç bekliyor";
const NO_SPECIFICATION = "Şartname yok";
const NOTE = "Barit 200 mesh, sevk numunesi, müşterinin kendi kabından";
const INVOICE = ["Fatura", "Fatura tarihi", "Para birimi", "Cari kodu", "Müşteri", "Vergi numarası", "Vergi dairesi",
  "Talep", "Teklif", "Kalem kodu", "Açıklama", "Miktar (ondalık ayırıcı virgül)", "Birim",
  "Birim fiyat (ondalık ayırıcı virgül)", "İndirim % (ondalık ayırıcı virgül)",
  "Tutar (KDV hariç) (ondalık ayırıcı virgül)", "KDV oranı % (ondalık ayırıcı virgül)",
  "KDV tutarı (ondalık ayırıcı virgül)", "Satır toplamı (ondalık ayırıcı virgül)",
  "Fatura matrahı (ondalık ayırıcı virgül)", "Fatura KDV (ondalık ayırıcı virgül)",
  "Fatura toplamı (ondalık ayırıcı virgül)"];
const RESULTS = ["Numune", "Ölçülen", "Sonuç", "Sınırlar", "Hüküm", "Durum", "Öncelik", "Teslim"] as const;
const REPORT = ["Rapor no", "Numune", "Metot", "Ölçülen", "Sonuç", "Birim", "Alt sınır", "Üst sınır", "Hüküm",
  "Kapsam", "Genel sonuç", "Test koşulları", "Görüş", "Dayanak"];

const tones = { [WAITING]: "warning", [NO_SPECIFICATION]: "neutral" };

/** An accounting file's 22 columns, most of them plain text. */
const invoice = {
  columns: INVOICE.map((label, index) => ({ field: `f${index}`, label, ...(index === 10 ? { grow: true } : {}) })),
  rows: Array.from({ length: 30 }, (_, row) => ({
    id: `i${row}`,
    ...Object.fromEntries(INVOICE.map((_, index) => [`f${index}`, index === 10 ? NOTE : index < 11 ? `FT-${row}${index}` : "1.234,50"])),
  })),
};

/** A report's 14 columns, three of them a state. */
const report = {
  columns: REPORT.map((label, index) => ({
    field: `f${index}`,
    label,
    ...(index >= 8 && index <= 10 ? { tones } : {}),
    ...(index === 4 || index === 6 || index === 7 ? { format: "decimal" } : {}),
  })),
  rows: [
    {
      id: "r0",
      f0: "DR-S-000009", f1: "S-000009", f2: "TS EN ISO 12677", f3: "Fe2O3", f4: "0.29", f5: "%",
      f8: NO_SPECIFICATION, f9: WAITING, f10: WAITING,
    },
  ],
};

/** The work list's eight columns, which fit a laptop. */
const results = {
  columns: [
    { field: "sample", label: RESULTS[0], short: true },
    { field: "analyte", label: RESULTS[1], below: "method", grow: true },
    { field: "value", label: RESULTS[2], format: "decimal", unitField: "unit" },
    { field: "limits", label: RESULTS[3] },
    { field: "verdict", label: RESULTS[4], tones },
    { field: "state", label: RESULTS[5], tones },
    { field: "priority", label: RESULTS[6], tones },
    { field: "due", label: RESULTS[7], format: "date" },
  ],
  rows: Array.from({ length: 12 }, (_, row) => ({
    id: `s${row}`, sample: `S-00000${row}`, analyte: "SiO2", method: "XRF-SIO2", value: "2.44", unit: "%",
    verdict: NO_SPECIFICATION, state: WAITING, priority: "Normal", due: "2026-12-08",
  })),
};

/** The partners list, with this table in place of its own. */
async function draw(page: Page, text: (code: string) => string, table: { columns: Column[]; rows: Row[] }) {
  await page.unroute("**/api/v1/action");
  await page.route("**/api/v1/action", async (route) => {
    const asked = route.request().postDataJSON() as { action?: { name?: string } };
    if (asked.action?.name !== "screen:partners.list") return route.fallback();
    const response = await route.fetch();
    const messages = (await response.json()) as {
      version?: string;
      createSurface?: { surfaceId: string };
      updateComponents?: { surfaceId: string; components: { component: string; [property: string]: unknown }[] };
    }[];
    let surfaceId = "";
    for (const message of messages) {
      surfaceId = message.updateComponents?.surfaceId ?? surfaceId;
      for (const component of message.updateComponents?.components ?? []) {
        if (component.component !== "Table") continue;
        component.columns = table.columns;
        component.rows = { "@path": "/wide" };
      }
    }
    const rows = { version: messages[0]?.version, updateDataModel: { surfaceId, path: "/wide", value: table.rows } };
    return route.fulfill({ response, json: [...messages, rows] });
  });
  await openEntry(page, text("products.nav.products"));
  await expect(page.getByRole("heading", { name: text("products.title.list") })).toBeVisible();
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("columnheader", { name: table.columns[0]!.label, exact: true })).toBeVisible();
  await expect(page.locator("main [aria-busy='true']")).toHaveCount(0);
}

/** What a person sees of the table: how wide it and its card are, the words
 *  broken in two, the badges cut off, and the headings that start elsewhere
 *  than their cells. */
async function seen(page: Page) {
  return page.locator("main table.xl-list-table").first().evaluate((table) => {
    const box = table.parentElement!;
    const main = table.closest("main")!;
    const heads = [...table.querySelectorAll<HTMLElement>("thead th")];
    const cells = [...table.querySelectorAll<HTMLElement>("tbody tr:first-child td")];
    const broken = heads.flatMap((head) => {
      const node = [...head.childNodes].find((child) => child.nodeType === Node.TEXT_NODE && child.textContent);
      const words = node?.textContent?.match(/\S+/g) ?? [];
      let from = 0;
      return words.filter((word) => {
        const start = node!.textContent!.indexOf(word, from);
        from = start + word.length;
        const range = document.createRange();
        range.setStart(node!, start);
        range.setEnd(node!, from);
        return new Set([...range.getClientRects()].map((rect) => Math.round(rect.top))).size > 1;
      });
    });
    const cut = [...table.querySelectorAll<HTMLElement>(".xl-badge")].filter((badge) => {
      const cell = badge.closest("td")!;
      return badge.getBoundingClientRect().right > cell.getBoundingClientRect().right + 0.5 || cell.scrollWidth > cell.clientWidth + 1;
    });
    const astray = heads.filter((head, index) => {
      const heading = getComputedStyle(head);
      const cell = getComputedStyle(cells[index]!);
      return heading.textAlign !== cell.textAlign || heading.paddingInline !== cell.paddingInline;
    });
    return {
      over: box.scrollWidth - box.clientWidth,
      scrolls: getComputedStyle(box).overflowX,
      page: main.scrollWidth - main.clientWidth,
      widths: heads.map((head) => Math.round(head.getBoundingClientRect().width)),
      broken,
      cut: cut.map((badge) => badge.textContent),
      astray: astray.map((head) => head.textContent),
    };
  });
}

/** The same screen, light and dark, at a laptop's width and a phone's. */
async function pictures(page: Page, name: string) {
  for (const [width, height] of [[1280, 800], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await page.waitForTimeout(300);
      await page.screenshot({ path: test.info().outputPath(`${name}-${width}-${colorScheme}.png`) });
    }
  }
  await page.emulateMedia({ colorScheme: "light" });
  await page.setViewportSize({ width: 1280, height: 800 });
}

test("a table wider than its card scrolls inside it, and no heading or badge is cut", async ({ page }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page);
  const text = await labels(page);

  for (const [name, table] of [["invoice", invoice], ["report", report]] as const) {
    await draw(page, text, table);
    await expect.poll(async () => (await seen(page)).scrolls, `${name}: its card scrolls`).toBe("auto");
    const now = await seen(page);
    expect(now.over, `${name}: the table is wider than its card`).toBeGreaterThan(1);
    expect(now.page, `${name}: the page does not`).toBeLessThanOrEqual(0);
    expect(now.broken, `${name}: a heading's word is broken`).toEqual([]);
    expect(now.cut, `${name}: a badge is cut off`).toEqual([]);
    expect(now.astray, `${name}: a heading is not over its cells`).toEqual([]);
    // The arrow keys move it, and the header stays in view as its rows scroll.
    const box = page.getByRole("region", { name: text("partners.title.list") });
    await expect(box).toHaveAttribute("tabindex", "0");
    await pictures(page, name);
    if (name === "invoice") {
      await box.evaluate((element) => element.scrollBy(400, 300));
      const gap = await box.evaluate(
        (element) => element.querySelector("th")!.getBoundingClientRect().top - element.getBoundingClientRect().top,
      );
      expect(Math.abs(gap), "the header stays").toBeLessThanOrEqual(1);
    }
  }
});

test("a list that fits keeps its badges whole and gives the growing column the most", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page);
  const text = await labels(page);
  await draw(page, text, results);
  const now = await seen(page);
  expect(now.over, "the list fits its card").toBeLessThanOrEqual(1);
  expect(now.broken).toEqual([]);
  expect(now.cut).toEqual([]);
  expect(now.astray).toEqual([]);
  const grows = now.widths[1]!;
  expect(Math.max(...now.widths.filter((_, index) => index !== 1)), `widths ${now.widths}`).toBeLessThan(grows);
  await pictures(page, "results");
});

test("a record's activities come after its own tables", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const token = await signIn(page);
  const text = await labels(page);
  const name = `Activities ${unique()}`;
  const made = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "partners.create", context: { name, kind: "customer" } },
  });
  expect(made.ok(), await made.text()).toBeTruthy();
  await openEntry(page, text("partners.nav.partners"));
  await page.getByRole("cell", { name }).click();
  await expect(page.getByRole("heading", { level: 1, name })).toBeVisible({ timeout: 15_000 });
  const heading = (code: string) => page.getByRole("heading", { name: text(code), exact: true });
  await expect(heading("activities.title.on_record")).toBeVisible();
  const top = async (code: string) => (await heading(code).boundingBox())!.y;
  expect(await top("activities.title.on_record")).toBeGreaterThan(await top("audit.title.history"));
  await page.setViewportSize({ width: 1280, height: 2400 });
  await page.screenshot({ path: test.info().outputPath("record.png") });
});
