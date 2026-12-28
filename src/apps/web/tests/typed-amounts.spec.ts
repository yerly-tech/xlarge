import { expect, test } from "@playwright/test";
import { readAmount } from "../src/typed-amounts";
import { labels, openEntry, signIn, unique } from "./session";

test("opening an old quantity and pressing Enter leaves its three decimal places alone", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  async function call(action: string, context: Record<string, unknown>) {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok(), await response.text()).toBeTruthy();
    return response.json();
  }

  const description = `Visit ${unique()}`;
  const partner = await call("partners.create", { name: `Customer ${unique()}`, kind: "customer" });
  const quote = await call("sales.create_quote", { partner: partner.id });
  await call("sales.add_line", { id: quote.id, description, qty: "1.500", unitPrice: "10", vatCode: "KDV20" });
  await openEntry(page, text("sales.nav.quotes"));
  await page.getByRole("cell", { name: quote.code, exact: true }).click();
  await page.getByRole("cell", { name: description, exact: true }).click();

  const label = text("sales.field.qty");
  const edit = page.getByTitle(text("detail.correct").replace("{field}", label), { exact: true });
  await edit.click();
  const box = page.getByLabel(label, { exact: true });
  await expect(box).toHaveValue("1.500");
  const writes: string[] = [];
  page.on("request", (request) => {
    if (request.postData()?.includes("sales.update_line")) writes.push(request.url());
  });
  await box.press("Enter");
  await expect(edit).toBeVisible();
  expect(writes).toEqual([]);
  expect((await call("sales.quote", { id: quote.id })).lines[0].qty).toBe("1.500");
});

for (const language of ["tr", "de", "en"]) {
  const point = language === "en" ? "." : ",";
  const typed = (text: string) => readAmount({ typed: text }, language);

  test(`${language}: only typing can make a stored decimal ambiguous`, () => {
    for (const value of ["1.500", "1,500", " 1.234,5 ", "", null, undefined]) {
      expect(readAmount({ supplied: value }, language)).toEqual({ value });
    }
  });

  test(`${language}: either separator can mean thousands`, () => {
    for (const mark of [".", ","]) {
      const { error } = typed(`1${mark}500`);
      expect(error).toContain("1500");
      expect(error).toContain(`1${point}50`);
      expect(typed(`0${mark}125`)).toEqual({ value: "0.125" });
      expect(typed(`1234${mark}567`)).toEqual({ value: "1234.567" });
    }
    expect(typed("1500")).toEqual({ value: "1500" });
    expect(typed(`1${point}50`)).toEqual({ value: "1.50" });
    expect(typed("  ")).toEqual({ value: null });
  });

  test(`${language}: both instructions for a dinar amount work without rounding`, () => {
    const decimal = `-12${point}3450`;
    const { error } = typed(" -12.345 ");
    expect(error).toContain("-12345");
    expect(error).toContain(decimal);
    expect(typed("-12345")).toEqual({ value: "-12345" });
    expect(typed(decimal)).toEqual({ value: "-12.345" });
  });

  test(`${language}: groups follow the screen language and preserve every digit`, () => {
    const local = (text: string) =>
      language === "en" ? text.replace(/[.,]/g, (m) => (m === "." ? "," : ".")) : text;
    expect(typed(local("1.234,5"))).toEqual({ value: "1234.5" });
    expect(typed(local("12.500,00"))).toEqual({ value: "12500.00" });
    expect(typed(local("1.234.567"))).toEqual({ value: "1234567" });
    expect(typed(local("-9.007.199.254.740.993,01"))).toEqual({ value: "-9007199254740993.01" });
    for (const bad of ["1..500", "12.34,56", "0.123,4", "1,23,456", "1e3", local("1,234.5")]) {
      expect(typed(bad), bad).toHaveProperty("error");
    }
  });
}
