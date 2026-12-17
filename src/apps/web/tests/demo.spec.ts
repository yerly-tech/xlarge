import { expect, test } from "@playwright/test";
import { doorOffers, frontDoor, labels, signIn, skipTour } from "./session";

// The demo's front door (ADR 0026), drawn.
//
// The server that makes sandboxes is started with `--domain`, which this suite's
// server is not; what the server does is proved in its own tests
// (`a_sandbox_is_made_at_the_front_door_and_gone_after_its_day`). What is proved
// here is the client's half: at the front door it shows one sentence and one
// button, the button sends the visitor to their workspace's own address, and
// the session handed over after the `#` is kept and taken out of the address.
//
// The workspace's address is a name under `localhost`, which a browser sends
// to this machine, and a different origin from the page the button was on — so
// the session reaches it only through the address, as it would in production.

test("the front page sends a visitor into a workspace of their own, signed in", { tag: "@path" }, async ({ page }) => {
  // A real session, standing in for the one a sandbox's owner would get: this
  // suite's server answers for one workspace at every address.
  const session = await signIn(page);
  const text = await labels(page);
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));

  const port = new URL(page.url()).port;
  const inNineMinutes = new Date(Date.now() + 9 * 60_000).toISOString();
  const offers = await doorOffers(page);
  await page.route("**/api/v1/demo", async (route) => {
    if (route.request().method() === "GET") {
      // The front page is wherever the suite's pages are; the workspace is
      // not one, and is told its clock.
      const front = new URL(route.request().url()).hostname !== "sandbox.localhost";
      return route.fulfill({
        json: front
          ? frontDoor(offers)
          : { frontDoor: false, sandbox: { expiresAt: inNineMinutes, askAt: inNineMinutes, extended: false } },
      });
    }
    return route.fulfill({ json: { host: "sandbox.localhost", session, expiresAt: inNineMinutes } });
  });

  // The previous site's front page, in this look: its title, the workspace
  // ready and no business marked "coming" (the company's decision), the
  // lifetimes said before anybody presses.
  await page.goto("/");
  await expect(page.getByRole("heading", { level: 1, name: text("demo.page.title") })).toBeVisible();
  await expect(page.getByRole("radio", { name: text("demo.sector.manufacturing") })).toBeVisible();
  await expect(page.getByText(text("demo.page.ready"), { exact: true })).toBeVisible();
  await expect(page.getByText(text("demo.page.note").replace("{first}", "10").replace("{extended}", "60"))).toBeVisible();
  // What an account of one's own adds (the company's decision): what it gives
  // today, and not a word of "coming" among it.
  const member = page.getByRole("region", { name: text("demo.page.member") });
  for (const key of ["stays", "team", "backup"]) {
    await expect(member.getByText(text(`demo.page.member.${key}`), { exact: true })).toBeVisible();
  }
  await expect(page.getByRole("link", { name: text("demo.legal.privacy") })).toHaveAttribute(
    "href",
    "https://legal.example/privacy/",
  );
  await page.getByRole("button", { name: text("demo.action.open.demo") }).click();

  // At the workspace's own address, signed in, and the session is no longer
  // in the address bar or the history; its clock says how long is left.
  await page.waitForURL(`http://sandbox.localhost:${port}/**`);
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  await skipTour(page, text);
  expect(page.url()).not.toContain("#session=");
  await expect(page.getByRole("timer")).toContainText(text("demo.bar.left").replace("{minutes}", "9"));
});

test("a demo workspace asks for an address in time and is kept for its hour with the code", async ({ page }) => {
  const session = await signIn(page);
  const text = await labels(page);
  // Two minutes left, so the question is already on the screen.
  const inTwoMinutes = new Date(Date.now() + 2 * 60_000).toISOString();
  const inAnHour = new Date(Date.now() + 60 * 60_000).toISOString();
  const sent: Record<string, unknown>[] = [];
  await page.route("**/api/v1/demo", (route) =>
    route.fulfill({
      json: {
        frontDoor: false,
        legal: "https://legal.example",
        sandbox: { expiresAt: inTwoMinutes, askAt: new Date(Date.now() - 1000).toISOString(), extended: false },
      },
    }),
  );
  await page.route("**/api/v1/demo/code", async (route) => {
    sent.push(route.request().postDataJSON());
    expect(route.request().headers().authorization).toBe(`Bearer ${session}`);
    return route.fulfill({ json: { sent: true, minutes: 10 } });
  });
  await page.route("**/api/v1/demo/extend", async (route) => {
    const { code } = route.request().postDataJSON() as { code: string };
    return code === "123456"
      ? route.fulfill({ json: { expiresAt: inAnHour } })
      : route.fulfill({ status: 400, json: { code: "demo.wrong_code", field: "code" } });
  });

  await page.goto("/");
  const asking = page.getByRole("region", { name: text("demo.ask.title") });
  await expect(asking).toBeVisible({ timeout: 15_000 });
  // The box for news starts unticked, and the privacy page is a press away.
  await expect(asking.getByRole("checkbox")).not.toBeChecked();
  const send = asking.getByRole("button", { name: text("demo.action.send_code") });
  await expect(send.locator("xpath=..").getByRole("link", { name: text("demo.legal.privacy") })).toHaveAttribute(
    "href",
    "https://legal.example/privacy/",
  );
  await asking.getByLabel(text("demo.field.email")).fill("visitor@example.com");
  await asking.getByRole("button", { name: text("demo.action.send_code") }).click();
  expect(sent).toEqual([{ email: "visitor@example.com", news: false }]);

  await asking.getByLabel(text("demo.field.code")).fill("000000");
  await asking.getByRole("button", { name: text("demo.action.keep") }).click();
  await expect(page.getByText(text("demo.wrong_code"))).toBeVisible();
  await asking.getByLabel(text("demo.field.code")).fill("123456");
  await asking.getByRole("button", { name: text("demo.action.keep") }).click();
  await expect(page.getByText(text("demo.kept"))).toBeVisible();
  await expect(asking).toHaveCount(0);
  await expect(page.getByRole("timer")).toContainText(text("demo.bar.left").replace("{minutes}", "60"));
});

test("a demo workspace whose time is up says so and offers a new one", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  await page.route("**/api/v1/demo", (route) =>
    route.fulfill({
      json: {
        frontDoor: false,
        sandbox: { expiresAt: new Date(Date.now() - 1000).toISOString(), askAt: null, extended: true },
      },
    }),
  );
  await page.goto("/");
  await expect(page.getByText(text("demo.over.title"))).toBeVisible({ timeout: 15_000 });
  await expect(page.getByRole("link", { name: text("demo.action.again") })).toBeVisible();
});

// Spec 132, at a phone's width and a laptop's: the front page offers every
// kind of business the server says, the one chosen goes with the press, and
// in the sandbox the visitor looks as another role and ends the demo. What
// the server does with them is `a_cafe_s_sandbox_switches_roles_and_ends_at_once`.
for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a sector is chosen, a role looked as and the demo ended (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    const session = await signIn(page);
    const text = await labels(page);
    await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
    const port = new URL(page.url()).port;
    const inNineMinutes = new Date(Date.now() + 9 * 60_000).toISOString();
    const offers = await doorOffers(page);
    const asked: unknown[] = [];
    await page.route("**/api/v1/demo", async (route) => {
      if (route.request().method() === "GET") {
        const front = new URL(route.request().url()).hostname !== "sandbox.localhost";
        return route.fulfill({
          json: front
            ? frontDoor(offers, { sectors: ["manufacturing", "cafe", "workshop", "general"] })
            : { frontDoor: false, sandbox: { expiresAt: inNineMinutes, askAt: null, extended: false } },
        });
      }
      asked.push(route.request().postDataJSON());
      return route.fulfill({ json: { host: "sandbox.localhost", session, expiresAt: inNineMinutes } });
    });
    const switched: unknown[] = [];
    await page.route("**/api/v1/demo/switch", async (route) => {
      switched.push(route.request().postDataJSON());
      return route.fulfill({ json: { session, role: "staff" } });
    });
    let ended = false;
    await page.route("**/api/v1/demo/end", async (route) => {
      ended = true;
      return route.fulfill({ json: { ended: true } });
    });

    await page.goto("/");
    for (const key of ["manufacturing", "cafe", "workshop", "general"]) {
      await expect(page.getByRole("radio", { name: text(`demo.sector.${key}`) })).toBeVisible();
    }
    await page.getByRole("radio", { name: text("demo.sector.cafe") }).click();
    await expect(page.getByRole("radio", { name: text("demo.sector.cafe") })).toHaveAttribute("aria-checked", "true");
    await page.screenshot({ path: test.info().outputPath(`sectors-${name}.png`), fullPage: true });
    await page.getByRole("button", { name: text("demo.action.open.cafe") }).first().click();
    await page.waitForURL(`http://sandbox.localhost:${port}/**`);
    expect(asked).toEqual([{ kind: "cafe", language: "tr" }]);
    await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
      timeout: 15_000,
    });
    await skipTour(page, text);

    // In the sandbox: look as staff, then end it. The demo stays on the short
    // menu; the bar is not a screen in it.
    const lookAs = page.getByLabel(text("demo.bar.look_as"));
    await expect(lookAs).toBeVisible({ timeout: 15_000 });
    await lookAs.selectOption("staff");
    await expect.poll(() => switched).toEqual([{ role: "staff" }]);
    await expect(page.getByRole("button", { name: text("demo.action.end") })).toBeVisible({ timeout: 15_000 });
    await page.screenshot({ path: test.info().outputPath(`sandbox-bar-${name}.png`), fullPage: true });
    await page.getByRole("button", { name: text("demo.action.end") }).click();
    await expect.poll(() => ended).toBe(true);
    await page.waitForURL(`http://localhost:${port}/**`);
  });
}
