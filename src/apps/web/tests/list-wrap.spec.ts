import { expect, test, type Locator } from "@playwright/test";
import { TAX_NUMBER, namesTheSeller } from "./filing";
import { labels, openEntry, signIn, unique } from "./session";

// A list carries values to be read. At a laptop's width a value that does not
// fit its column must wrap inside it: an ellipsis hides the end of a name, a
// date or a number, and a sideways scroll would hide the column instead (only a
// table with more columns than fit scrolls, wide-table.spec.ts). Under 640 px the rows are drawn as cards (spec 213, 2A) and
// the header is kept for a screen reader only. A header breaks between words at both widths, and breaks a
// word only when that word cannot fit the column.

/** Header words that were drawn on more than one line even though the column
 *  can hold them. A word that truly does not fit is not one of these. */
async function wordsBrokenThoughTheyFit(table: Locator): Promise<string[]> {
  return table.locator("th").evaluateAll((cells) =>
    cells.flatMap((cell) => {
      const style = getComputedStyle(cell);
      const room = cell.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
      const node = [...cell.childNodes].find(
        (child) => child.nodeType === Node.TEXT_NODE && (child.textContent ?? "").trim() !== "",
      );
      if (!node?.textContent) return [];
      const source = node.textContent;
      return source
        .trim()
        .split(/\s+/)
        .filter(Boolean)
        .flatMap((word) => {
          const start = source.indexOf(word);
          if (start < 0) return [];
          const range = document.createRange();
          range.setStart(node, start);
          range.setEnd(node, start + word.length);
          const tops = new Set(
            [...range.getClientRects()].filter((rect) => rect.width > 0).map((rect) => Math.round(rect.top)),
          );
          if (tops.size <= 1) return [];
          const probe = document.createElement("span");
          probe.textContent = word;
          probe.style.position = "absolute";
          probe.style.visibility = "hidden";
          probe.style.whiteSpace = "nowrap";
          probe.style.font = style.font;
          probe.style.letterSpacing = style.letterSpacing;
          probe.style.textTransform = style.textTransform;
          probe.style.fontWeight = style.fontWeight;
          probe.style.fontSize = style.fontSize;
          probe.style.fontFamily = style.fontFamily;
          document.body.appendChild(probe);
          const needed = probe.getBoundingClientRect().width;
          probe.remove();
          return needed <= room + 1 ? [word] : [];
        });
    }),
  );
}

test("a list's cells wrap at a laptop's width instead of being cut short", async ({ page }) => {
  test.setTimeout(120_000);
  const token = await signIn(page);
  const text = await labels(page);
  const call = async (action: string, context: Record<string, unknown>) => {
    const answer = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
    return answer.json();
  };

  const stamp = unique();
  // turkish-on-purpose: a Turkish customer, and its long address.
  const customer = `Uluslararası Marmara Çevre Analiz ve Kalite Kontrol Teknolojileri Anonim Şirketi ${stamp}`;
  await namesTheSeller(call);
  const partner = await call("partners.create", {
    name: customer,
    kind: "customer",
    taxNumber: TAX_NUMBER,
    phone: "+90 212 555 01 02",
    email: `kalite.kontrol.ve.musteri.iliskileri.${stamp}@marmara-cevre-analiz.example.com`,
  });
  const draft = await call("invoice.create", { partner: partner.id, paymentDays: "30" });
  await call("invoice.add_line", {
    id: draft.id,
    description: "Uzun açıklamalı analiz kalemi",
    qty: "1",
    unitPrice: "100",
    vatCode: "KDV20",
  });
  const now = await call("invoice.invoice", { id: draft.id });
  await call("invoice.issue", { id: draft.id, version: now.version });

  await page.setViewportSize({ width: 1280, height: 800 });

  const lists = [
    { entry: text("partners.nav.partners"), title: text("partners.title.list"), name: "partners" },
    { entry: text("invoice.nav.invoices"), title: text("invoice.title.invoices"), name: "invoices" },
  ];

  for (const list of lists) {
    await openEntry(page, list.entry);
    await expect(page.getByRole("heading", { name: list.title }).first()).toBeVisible();
    const table = page.locator("table").first();
    await expect(table.getByRole("row").filter({ hasText: stamp }).first()).toBeVisible();

    // Every cell says all of what it holds: nothing is left behind an
    // ellipsis, and nothing spills out of its own box.
    const cut = await table.locator("th, td").evaluateAll((cells) =>
      cells
        .filter((cell) => cell.scrollWidth > cell.clientWidth + 1)
        .map((cell) => String(cell.textContent ?? "").trim()),
    );
    expect(cut, `${list.name}: a cell is cut short`).toEqual([]);

    // The table fits the card it sits in, so the list does not scroll
    // sideways at this width.
    const overflow = await table.evaluate((element) => {
      const box = element.parentElement;
      if (!box) return 0;
      return box.scrollWidth - box.clientWidth;
    });
    expect(overflow, `${list.name}: the table is wider than its card`).toBeLessThanOrEqual(1);
    expect(
      await wordsBrokenThoughTheyFit(table),
      `${list.name}: a header word is broken though it fits`,
    ).toEqual([]);

    await page.screenshot({ path: test.info().outputPath(`list-wrap-${list.name}.png`) });

    // The phone keeps each header on one line and scrolls. A word is still
    // not broken while it fits.
    await page.setViewportSize({ width: 390, height: 844 });
    expect(
      await wordsBrokenThoughTheyFit(table),
      `${list.name} at 390: a header word is broken though it fits`,
    ).toEqual([]);
    await page.screenshot({ path: test.info().outputPath(`list-wrap-${list.name}-phone.png`) });
    await page.setViewportSize({ width: 1280, height: 800 });
  }
});
