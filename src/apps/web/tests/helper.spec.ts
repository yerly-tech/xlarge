import { expect, test } from "@playwright/test";
import { labels, pickLanguage, revealEntry, signIn } from "./session";
import { touch } from "./safir";

// YerlyBot, the bubble in the corner of every screen (spec 036). On the
// people's screen it offers the article about that screen, finds it by words
// typed without Turkish letters, and reads it; the help tab files every
// article under the menu's groups. Nothing it does loads anything from
// another address or sets a cookie. Walked at a phone's width and a
// laptop's, and photographed.

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`the bubble offers, finds and reads help (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    const asked: string[] = [];
    page.on("request", (request) => asked.push(request.url()));
    await signIn(page);
    const text = await labels(page);

    const menu = async (code: string) => {
      const entry = page.getByRole("button", { name: text(code), exact: true });
      if (!(await entry.isVisible())) await revealEntry(page, entry, text(code));
      await entry.click();
    };
    await menu("identity.nav.people");
    await expect(page.getByRole("heading", { name: text("identity.title.people") }).first()).toBeVisible();

    // turkish-on-purpose: the walk reads the platform's Turkish article by its title
    await page.getByRole("button", { name: text("helper.open"), exact: true }).click();
    const bubble = page.getByRole("dialog", { name: text("helper.title") });
    await expect(bubble).toBeVisible();
    if (name === "phone") {
      const small = await bubble.locator("button").evaluateAll(
        (buttons, min) =>
          buttons
            .filter((button) => button.getClientRects().length > 0)
            .map((button) => button.getBoundingClientRect())
            .filter((box) => box.width < min || box.height < min)
            .map((box) => `${box.width}x${box.height}`),
        touch,
      );
      expect(small, "small buttons in the bubble are finger targets").toEqual([]);
    }
    await expect(bubble.getByText(text("helper.subtitle"))).toBeVisible();
    await expect(bubble.getByText(text("helper.for_this_screen"))).toBeVisible();
    await expect(bubble.getByRole("button", { name: "Kişileri davet etmek ve roller" })).toBeVisible();
    // The walks' server has a company door, so messages to the team too.
    await expect(bubble.getByRole("button", { name: text("helper.tab.messages") })).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`helper-home-${name}.png`) });

    // turkish-on-purpose: the walk reads the platform's Turkish article by its title
    // Typed without Turkish letters, and found.
    await bubble.getByRole("searchbox", { name: text("helper.search") }).fill("kisi davet");
    await bubble.getByRole("button", { name: "Kişileri davet etmek ve roller" }).click();
    await expect(bubble.getByRole("heading", { name: "Kişileri davet etmek ve roller" })).toBeVisible();
    await expect(bubble.getByRole("heading", { name: "Nasıl yapılır" })).toBeVisible();
    await expect(bubble.getByRole("listitem").filter({ hasText: "Davet et" }).first()).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`helper-article-${name}.png`) });

    // turkish-on-purpose: the walk reads the platform's Turkish article by its title
    // Every article, under the menu's groups.
    await bubble.getByRole("button", { name: text("helper.back") }).click();
    await bubble.getByRole("searchbox", { name: text("helper.search") }).fill("");
    await bubble.getByRole("button", { name: text("helper.tab.help"), exact: true }).click();
    await expect(bubble.getByRole("heading", { name: text("shell.group.system") })).toBeVisible();
    await expect(bubble.getByRole("button", { name: "Elektronik tablodan yüklemek" })).toBeVisible();

    await page.keyboard.press("Escape");
    await expect(bubble).toHaveCount(0);

    // Its own, all of it.
    const here = new URL(page.url()).origin;
    const elsewhere = asked.filter((url) => !url.startsWith("data:") && new URL(url).origin !== here);
    expect(elsewhere).toEqual([]);
    expect(await page.context().cookies()).toEqual([]);
  });
}

test("German help finds the setup instructions beyond titles containing ein", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  await pickLanguage(page, "de", text("shell.settings"));
  const german = await page.request.get("/api/v1/i18n/de").then((response) => response.json());
  await page.getByRole("button", { name: german["helper.open"], exact: true }).click();
  const bubble = page.getByRole("dialog", { name: german["helper.title"] });
  await bubble.getByRole("searchbox", { name: german["helper.search"] }).fill("Einrichtung");
  const title = "WhatsApp am Lead und am Deal";
  await bubble.getByRole("button", { name: title }).click();
  await expect(bubble.getByRole("heading", { name: title })).toBeVisible();
  await expect(bubble.getByRole("heading", { name: "Einrichten", exact: true })).toBeVisible();
});
