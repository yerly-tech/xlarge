import { expect, test } from "@playwright/test";
import { doorOffers, frontDoor, labels, signIn } from "./session";

// Starting free with a personal address (spec 084), the client's half, walked
// at a phone's width and a laptop's and photographed: the front page draws the
// form when the server takes sign-ups, the workspace's address follows the
// company's name, a domain without mail is refused in words before any code,
// the code step follows a personal address, and the code brought back opens the
// new workspace at its own address, signed in.
//
// This suite's server takes no sign-up (it has no domain), so its answers are
// stood in for here, as the demo's are in demo.spec.ts. What the server does
// with them is proved in its own tests and by `just rehearse sign-up`.

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a company signs up on the front page and is in its new workspace (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    // A real session, standing in for the one a new workspace's owner gets:
    // this suite's server answers for one workspace at every address.
    const session = await signIn(page);
    const text = await labels(page);
    await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
    const port = new URL(page.url()).port;
    const workspace = "kuzey-kafe.localhost";

    const offers = await doorOffers(page);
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
            kinds: ["cafe", "shop"],
            full: false,
            minutes: 10,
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
      const body = route.request().postDataJSON() as Record<string, unknown>;
      asked.push(body);
      const domain = String(body.email).split("@")[1] ?? "";
      return domain === "missing.test"
        ? route.fulfill({ status: 422, json: { code: "sign_up.no_mail", field: "email", params: { domain } } })
        : body.acceptNoTrial
          ? route.fulfill({ json: { sent: true, minutes: 10 } })
          : route.fulfill({ status: 422, json: { code: "sign_up.no_trial" } });
    });

    await page.goto("/");
    const form = page.getByRole("region", { name: text("sign_up.page.title") });
    await expect(form).toBeVisible({ timeout: 15_000 });
    await form.getByLabel(text("sign_up.field.email"), { exact: true }).fill("ayse@missing.test");
    await form.getByLabel(text("sign_up.field.country")).selectOption("other");
    await expect(form.getByLabel(text("sign_up.field.vat"))).toBeVisible();
    await form.getByLabel(text("sign_up.field.country")).selectOption("tr");
    await form.getByLabel(text("sign_up.field.tax")).fill("0010000009");
    await form.getByLabel(text("sign_up.field.name"), { exact: true }).fill("Ayse Kuzey");
    await form.getByLabel(text("sign_up.field.company"), { exact: true }).fill("Kuzey Kafe");
    // The address follows the company until the person writes one.
    await expect(form.getByLabel(text("sign_up.field.workspace"))).toHaveValue("kuzey-kafe");
    await expect(form.getByText(".xl.example", { exact: true })).toBeVisible();
    await form.getByLabel(text("sign_up.field.kind")).selectOption("cafe");
    await form.getByRole("checkbox").check();
    await expect(form.getByRole("link", { name: text("demo.legal.terms") })).toHaveAttribute(
      "href",
      "https://legal.example/terms/",
    );
    const codeButton = form.getByRole("button", { name: text("sign_up.action.code") });
    await expect(codeButton.locator("xpath=..").getByRole("link", { name: text("demo.legal.privacy") })).toHaveAttribute(
      "href",
      "https://legal.example/privacy/",
    );
    // Nothing reaches past the screen's edge at either width.
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`sign-up-${name}.png`), fullPage: true });

    // A domain without mail is refused in words, and no code goes.
    await form.getByRole("button", { name: text("sign_up.action.code") }).click();
    await expect(form.getByText(text("sign_up.no_mail").replace("{domain}", "missing.test"))).toBeVisible();
    await expect(form.getByLabel(text("sign_up.field.code"), { exact: true })).toHaveCount(0);
    expect(asked[0]).toMatchObject({
      taxNumber: "0010000009",
      company: "Kuzey Kafe",
      workspace: "kuzey-kafe",
      kind: "cafe",
      terms: "2026-10",
    });

    // A personal address can continue after the trial notice.
    await form.getByLabel(text("sign_up.field.email"), { exact: true }).fill("ayse@gmail.com");
    await form.getByRole("button", { name: text("sign_up.action.code") }).click();
    await expect(form.getByText(text("sign_up.no_trial"))).toBeVisible();
    await expect(form.getByRole("link", { name: text("sign_up.contact") })).toHaveAttribute(
      "href",
      "https://legal.example/iletisim/",
    );
    await expect(form.getByLabel(text("sign_up.field.code"), { exact: true })).toHaveCount(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await form.getByRole("button", { name: text("sign_up.action.continue") }).click();
    await expect(
      form.getByText(
        text("sign_up.page.sent").replace("{email}", "ayse@gmail.com").replace("{minutes}", "10"),
      ),
    ).toBeVisible();
    const code = form.getByLabel(text("sign_up.field.code"), { exact: true });
    await expect(code).toHaveAttribute("autocomplete", "one-time-code");
    await page.screenshot({ path: test.info().outputPath(`sign-up-code-${name}.png`), fullPage: true });
    await code.fill("000000");
    await form.getByRole("button", { name: text("sign_up.action.open") }).click();
    await expect(form.getByText(text("sign_up.wrong_code"))).toBeVisible();

    // The right code opens the workspace at its own address, signed in, and
    // the session is no longer in the address bar.
    await code.fill("123456");
    await form.getByRole("button", { name: text("sign_up.action.open") }).click();
    await page.waitForURL(`http://${workspace}:${port}/**`);
    await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
      timeout: 15_000,
    });
    expect(page.url()).not.toContain("#session=");
  });
}
