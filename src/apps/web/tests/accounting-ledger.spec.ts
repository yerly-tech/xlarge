import { expect, test, type Page } from "@playwright/test";
import { labels, pickLanguage, revealEntry, signIn, unique } from "./session";

// Spec 204 round 4: a journal-driven report reads and names one ledger, VUK
// unless the accountant switches; statutory output stays VUK. The ledger
// selection and one TFRS-only adjustment are walked in every product language
// at a phone's width and a laptop's. API calls only seed the accounts and the
// two adjustments the screens then read.

test.describe.configure({ mode: "serial" });
test.setTimeout(120_000);

async function words(page: Page, language: string): Promise<(code: string) => string> {
  const response = await page.request.get(`/api/v1/i18n/${language}`);
  const dictionary = (await response.json()) as Record<string, string>;
  return (code) => {
    const text = dictionary[code];
    if (text === undefined) throw new Error(`${language} has no text for ${code}`);
    return text;
  };
}

function shown(value: string, language: string): string {
  return language === "en" ? value : value.replace(".", ",");
}

async function open(page: Page, text: (code: string) => string, label: string): Promise<void> {
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  const entry = page.getByRole("button", { name: label, exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

for (const language of ["tr", "en", "de"] as const) {
  for (const [width, height, viewport] of [
    [390, 844, "phone"],
    [1280, 800, "laptop"],
  ] as const) {
    test(`one ledger in reports (${language}, ${viewport})`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      const token = await signIn(page);
      const turkish = await labels(page);
      if (language !== "tr") await pickLanguage(page, language, turkish("shell.settings"));
      const text = await words(page, language);
      const stamp = unique();
      const call = async (action: string, context: Record<string, unknown>) => {
        const response = await page.request.post("/api/v1/action", {
          headers: { authorization: `Bearer ${token}` },
          data: { surfaceId: "", action, context },
        });
        expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
        return response.json();
      };

      const partner = await call("partners.create", {
        name: `Ledger report ${stamp}`,
        kind: "customer",
      });
      const code = `600.${stamp.slice(-6)}`;
      const asset = `120.${stamp.slice(-6)}`;
      await call("accounting.add_account", {
        code,
        name: `Ledger report ${stamp}`,
        kind: "income",
      });
      await call("accounting.add_account", {
        code: asset,
        name: `Ledger asset ${stamp}`,
        kind: "asset",
      });
      const base = await call("accounting.add_simple_entry", {
        description: `Ledger base ${stamp}`,
        debitAccount: asset,
        creditAccount: code,
        amount: "123.45",
        partner: partner.id,
      });
      const tfrsReason = `TFRS classification ${stamp}`;
      const vukReason = `VUK correction ${stamp}`;
      const tfrs = await call("accounting.adjust", {
        id: base.id,
        ledger: "TFRS_IFRS",
        key: `tfrs-${stamp}`,
        reason: tfrsReason,
        lines: [
          { account: code, debitMinor: 200 },
          { account: asset, creditMinor: 200 },
        ],
      });
      await call("accounting.adjust", {
        id: base.id,
        ledger: "VUK",
        key: `vuk-${stamp}`,
        reason: vukReason,
        lines: [
          { account: code, debitMinor: 100 },
          { account: asset, creditMinor: 100 },
        ],
      });

      // The income statement opens on VUK and names it; the TFRS row is the
      // same account, one lira lower, and never a combined total.
      await open(page, text, text("accounting.nav.income_statement"));
      await expect(
        page.getByRole("heading", { level: 1, name: text("accounting.title.income_statement") }),
      ).toBeVisible();
      const ledger = page.getByLabel(text("accounting.field.ledger"), { exact: true });
      await expect(ledger).toHaveValue("VUK");
      const incomeRow = page.getByRole("row").filter({ hasText: code });
      await expect(incomeRow).toContainText(shown("122.45", language));
      await ledger.selectOption("TFRS_IFRS");
      await page.getByRole("button", { name: text("accounting.action.show"), exact: true }).click();
      await expect(incomeRow).toContainText(shown("121.45", language));
      await expect(page.getByRole("row").filter({ hasText: shown("122.45", language) })).toHaveCount(0);

      // The trial balance filters the same way, and the journal lists only the
      // ledger's own adjustment.
      await open(page, text, text("accounting.nav.trial_balance"));
      await expect(
        page.getByRole("heading", { level: 1, name: text("accounting.title.trial_balance") }),
      ).toBeVisible();
      await expect(page.getByLabel(text("accounting.field.ledger"), { exact: true })).toHaveValue("VUK");
      await expect(page.getByRole("row").filter({ hasText: code })).toContainText(shown("1.00", language));

      await open(page, text, text("accounting.nav.entries"));
      await expect(
        page.getByRole("heading", { level: 1, name: text("accounting.title.entries") }),
      ).toBeVisible();
      const entryLedger = page.getByLabel(text("accounting.field.ledger"), { exact: true });
      await expect(entryLedger).toHaveValue("VUK");
      await expect(page.getByRole("row").filter({ hasText: vukReason })).toBeVisible();
      await expect(page.getByRole("row").filter({ hasText: tfrsReason })).toHaveCount(0);
      await entryLedger.selectOption("TFRS_IFRS");
      await page.getByRole("button", { name: text("accounting.action.show"), exact: true }).click();
      await expect(page.getByRole("row").filter({ hasText: tfrsReason })).toBeVisible();
      await expect(page.getByRole("row").filter({ hasText: vukReason })).toHaveCount(0);

      // The balance sheet and profitability open on VUK, and keep the choice.
      await open(page, text, text("accounting.nav.balance_sheet"));
      await expect(
        page.getByRole("heading", { level: 1, name: text("accounting.title.balance_sheet") }),
      ).toBeVisible();
      const sheetLedger = page.getByLabel(text("accounting.field.ledger"), { exact: true });
      await expect(sheetLedger).toHaveValue("VUK");
      await sheetLedger.selectOption("TFRS_IFRS");
      await page.getByRole("button", { name: text("accounting.action.show_sheet"), exact: true }).click();
      await expect(page.getByRole("row").filter({ hasText: asset })).toContainText(shown("121.45", language));

      await open(page, text, text("accounting.nav.profitability"));
      await expect(
        page.getByRole("heading", { level: 1, name: text("accounting.title.profitability") }),
      ).toBeVisible();
      const profitLedger = page.getByLabel(text("accounting.field.ledger"), { exact: true });
      await expect(profitLedger).toHaveValue("VUK");
      await profitLedger.selectOption("TFRS_IFRS");
      await page.getByRole("button", { name: text("period.action.show"), exact: true }).click();
      await expect(page.getByLabel(text("accounting.field.ledger"), { exact: true })).toHaveValue("TFRS_IFRS");
      await expect(page.getByText(text("accounting.metric.revenue"), { exact: true }).first()).toBeVisible();

      // The partner and analytic screens carry the same default and choice.
      for (const report of ["partner_statement", "analytic_report"] as const) {
        await open(page, text, text(`accounting.nav.${report}`));
        await expect(
          page.getByRole("heading", { level: 1, name: text(`accounting.title.${report}`) }),
        ).toBeVisible();
        const reportLedger = page.getByLabel(text("accounting.field.ledger"), { exact: true });
        await expect(reportLedger).toHaveValue("VUK");
        await reportLedger.selectOption("TFRS_IFRS");
        await page.getByRole("button", { name: text("accounting.action.show"), exact: true }).click();
        await expect(reportLedger).toHaveValue("TFRS_IFRS");
      }

      // Statutory output ignores the shared report's ledger and stays VUK.
      const vuk = await call("accounting.trial_balance", { ledger: "VUK" });
      const asked = await call("accounting.trial_balance", { ledger: "TFRS_IFRS" });
      const statutory = await call("accounting.statutory_trial_balance", { ledger: "TFRS_IFRS" });
      type TrialRow = { code: string; debit?: string; credit?: string };
      const rowOf = (report: { rows: TrialRow[] }) => report.rows.find((row) => row.code === code);
      expect(vuk.ledger).toBe("VUK");
      expect(asked.ledger).toBe("TFRS_IFRS");
      expect(statutory.ledger).toBe("VUK");
      expect(rowOf(statutory)?.debit).toBe(rowOf(vuk)?.debit);
      expect(rowOf(statutory)?.credit).toBe(rowOf(vuk)?.credit);
      expect(rowOf(asked)?.debit).not.toBe(rowOf(vuk)?.debit);

      // A TFRS adjustment is reversed in its own ledger and leaves VUK alone.
      await call("accounting.reverse", { id: tfrs.id, reason: `Undo TFRS ${stamp}` });
      const after = await call("accounting.trial_balance", { ledger: "TFRS_IFRS" });
      expect(rowOf(after)?.credit).not.toBe(rowOf(asked)?.credit);
      expect(rowOf(await call("accounting.trial_balance", { ledger: "VUK" }))?.credit).toBe(
        rowOf(vuk)?.credit,
      );

      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    });
  }
}
