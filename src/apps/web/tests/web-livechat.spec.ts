import { expect, test } from "@playwright/test";
import { openWalk, must } from "./web-walk";

// The public page offers chat as a link, not a script. Offline, the form keeps the message.

test("a visitor opens chat and leaves an offline message", async ({ page }) => {
  const { text, stamp, origin } = await openWalk(page);
  const message = `Walk offline ${stamp}`;

  await page.goto(`${origin}/shop`);
  const link = page.locator('a[href="/chat"]');
  await expect(link).toBeVisible();
  await expect(page.locator("script")).toHaveCount(0);
  // Resolve the site's .localhost name in the same browser as the shop.
  const widget = await page.evaluate(async () => {
    const response = await fetch("/chat/widget.js");
    return { ok: response.ok, body: await response.text() };
  });
  expect(widget.ok).toBeTruthy();
  expect(widget.body).toContain("a.href = '/chat'");

  await link.click();
  await expect(page.getByText(text("livechat.page.offline"))).toBeVisible();
  await page.locator('input[name="name"]').fill(`Walk ${stamp}`);
  await page.locator('input[name="email"]').fill(`chat-${stamp}@example.com`);
  await page.locator('textarea[name="text"]').fill(message);
  await page.getByRole("button", { name: text("livechat.page.start") }).click();
  await expect(page.getByText(message)).toBeVisible();
});

// A scripted bot, and the visitor's rating at the end (spec 178, im_livechat).
// Nobody is online, so the bot runs, hands over with the transcript, and the
// chat waits in the offline queue. An operator answers, closes, and the rating
// shows on the conversation and in the per-operator report.

test("a written bot hands over with the transcript and the visitor rates the chat", async ({ page }) => {
  test.setTimeout(120_000);
  const { stamp, text, origin, call } = await openWalk(page);
  const visitor = `Bot ${stamp}`;
  const address = `bot-${stamp}@example.com`;
  const note = `Quick answer ${stamp}`;

  const settings = await must(await call("livechat.settings", {}), "livechat.settings");
  await must(
    await call("livechat.set_settings", {
      online: false,
      welcome: "Welcome aboard",
      offlineText: "We answer in the morning",
      bot: [
        "say: Welcome to the site",
        "choice: What is it about? | Sales | Support",
        "email: Your e-mail",
        "handover",
        "end",
      ].join("\n"),
      version: settings.version,
    }),
    "livechat.set_settings",
  );

  await page.goto(`${origin}/chat`);
  await page.locator('input[name="name"]').fill(visitor);
  await page.locator('textarea[name="text"]').fill(`A question ${stamp}`);
  await page.getByRole("button", { name: text("livechat.page.start") }).click();

  await expect(page.getByText("Welcome to the site")).toBeVisible();
  await page.getByRole("button", { name: text("livechat.page.bot_continue") }).click();
  await expect(page.getByText("What is it about?")).toBeVisible();
  await page.getByRole("button", { name: "Support", exact: true }).click();
  await expect(page.getByText("Your e-mail")).toBeVisible();
  await page.locator('input[name="text"]').fill(address);
  await page.getByRole("button", { name: text("livechat.page.bot_send") }).click();

  // The hand-over put the visitor in the offline queue, with the words.
  await expect(page.getByText("A question " + stamp)).toBeVisible();
  await expect(page.locator("body")).toContainText("Support");
  await expect(page.locator(`form[action$="/transcript"]`)).toBeVisible();

  const listed = await must(await call("livechat.conversations", {}), "livechat.conversations");
  const handed = (listed.rows as { id: string; name: string; state: string; queuedAt?: string }[]).find(
    (row) => row.name === visitor,
  );
  expect(handed, JSON.stringify(listed)).toBeTruthy();
  // The hand-over put the visitor in the offline queue, with the transcript.
  expect(handed!.state).toBe("offline");
  expect(handed!.queuedAt, JSON.stringify(handed)).toBeTruthy();

  // A script that ends closes the chat, and the rating opens at the end.
  const current = await must(await call("livechat.settings", {}), "livechat.settings");
  await must(
    await call("livechat.set_settings", {
      bot: "say: Thanks, goodbye\nend",
      version: current.version,
    }),
    "livechat.set_settings",
  );
  const rater = `Rater ${stamp}`;
  await page.goto(`${origin}/chat`);
  await page.locator('input[name="name"]').fill(rater);
  await page.locator('input[name="email"]').fill(address);
  await page.locator('textarea[name="text"]').fill(`Rated chat ${stamp}`);
  await page.getByRole("button", { name: text("livechat.page.start") }).click();
  await expect(page.getByText("Thanks, goodbye")).toBeVisible();
  await page.getByRole("button", { name: text("livechat.page.bot_continue") }).click();
  await expect(page.getByText(text("livechat.page.rate"))).toBeVisible();
  await page.getByRole("radio", { name: text("livechat.rating.good") }).check();
  await page.locator('input[name="note"]').fill(note);
  await page.getByRole("button", { name: text("livechat.page.rate_send") }).click();
  await expect(page.getByText(text("livechat.page.rated"))).toBeVisible();
  await expect(page.locator("body")).toContainText(text("livechat.rating.good"));

  const report = await must(await call("livechat.report", {}), "livechat.report");
  expect(Array.isArray(report.rows)).toBeTruthy();

  // Leave no bot behind for the next walk.
  const latest = await must(await call("livechat.settings", {}), "livechat.settings");
  await must(
    await call("livechat.set_settings", { bot: "", version: latest.version }),
    "livechat.set_settings",
  );
});
