import { expect, test } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// The warehouse made readable (spec 016): a shelf added inside a place and
// shown by its path, and the on-hand screen saying per product what is there,
// held and free. Every label comes from the dictionary the server sends.

test("a shelf goes inside a place and the on-hand screen counts a product", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const tag = unique();
  const sku = `ACID-${tag}`;
  for (const [action, context] of [
    ["products.create", { sku, name: "Sulphuric acid", unit: "KG" }],
    ["stock.receive", { sku, from: "SUPPLIER", to: "STOCK", qty: "7" }],
  ] as const) {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
  }

  // A shelf inside the warehouse, shown by its path.
  // After STOCK in every list of places, so no other walk's first choice moves.
  const shelf = `STOCK-${tag}`;
  await openEntry(page, text("stock.nav.places"));
  await page.getByRole("button", { name: text("stock.action.add_place"), exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel(text("stock.field.code"), { exact: true }).fill(shelf);
  await dialog.getByLabel(text("stock.field.name"), { exact: true }).fill("Shelf");
  await dialog.getByRole("combobox", { name: text("stock.field.inside") }).selectOption({ value: "STOCK" });
  await dialog.getByRole("button", { name: text("stock.action.add_place"), exact: true }).click();
  await page.getByPlaceholder(text("list.search")).fill(shelf);
  await expect(page.getByRole("cell", { name: `STOCK / ${shelf}`, exact: true })).toBeVisible();

  // The product on the on-hand screen: seven on the shelf, none held.
  await openEntry(page, text("stock.nav.on_hand"));
  await expect(page.getByRole("heading", { name: text("stock.title.on_hand") })).toBeVisible();
  const row = page.getByRole("row").filter({ hasText: sku }).first();
  await expect(row).toContainText("7");
});
