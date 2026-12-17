import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

function actions(page: Page, token: string) {
  return async (action: string, context: Record<string, unknown>) => {
    const answer = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
    return answer.json();
  };
}

// A screen that follows its record (spec 032) is read again when the follow
// stream says the record changed, without a reload.
//
// xlarge itself follows no record yet; Yerly's table does. So this walk says
// that the partner's screen follows its partner, the way a module's screen
// would (`follows = true` puts `/_follow` in its data), and gives the stream's
// message itself, at the moment it chooses. What is tested is the client: that
// it opens the stream for what the screen says, reads the screen again when
// told, and shows what changed meanwhile. The server's half is proved through
// the door's second product (`src/door/tests/a_second_product.rs`).
test("a screen that follows its record is read again when it changes", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const act = actions(page, token);

  const stamp = unique();
  const made = await act("partners.create", { name: `Followed ${stamp}` });
  const record = `partner:${made.id}`;

  await page.route("**/api/v1/action", async (route) => {
    const sent = route.request().postDataJSON() as { action?: { name?: string } } | null;
    if (sent?.action?.name !== "screen:partners.partner") return route.continue();
    const response = await route.fetch();
    const messages = (await response.json()) as Record<string, any>[];
    for (const message of messages) {
      if (message.updateDataModel?.path === "/") {
        message.updateDataModel.value._follow = { record, read: "partners.get" };
      }
    }
    await route.fulfill({ response, json: messages });
  });

  let tell: () => void = () => {};
  const changed = new Promise<void>((resolve) => (tell = resolve));
  const followed: string[] = [];
  await page.route("**/api/v1/follow**", async (route) => {
    followed.push(route.request().url());
    await changed;
    await route.fulfill({
      status: 200,
      headers: { "content-type": "text/event-stream" },
      body: `event: changed\ndata: ${JSON.stringify({ record })}\n\n`,
    });
  });

  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  await page.getByPlaceholder(text("list.search")).fill(stamp);
  await page.getByRole("row", { name: new RegExp(stamp) }).click();
  await expect(page.getByRole("heading", { name: `Followed ${stamp}` })).toBeVisible();

  // The client asked to follow what the screen said, with a ticket and never
  // the session in the address.
  await expect.poll(() => followed.length).toBeGreaterThan(0);
  const asked = new URL(followed[0] ?? "");
  expect(asked.searchParams.get("record")).toBe(record);
  expect(asked.searchParams.get("read")).toBe("partners.get");
  expect(asked.searchParams.get("ticket")).not.toBe(token);

  // Somebody else renames it; the stream says so; the screen shows it.
  await act("partners.update", { id: made.id, version: made.version, name: `Renamed ${stamp}` });
  tell();
  await expect(page.getByRole("heading", { name: `Renamed ${stamp}` })).toBeVisible();
  await page.unrouteAll({ behavior: "wait" });
});
