import { expect, test, type Page, type Request } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// turkish-on-purpose: the Turkish empty-list words this walk once saw.
// A list search that does not answer must say so. Leaving the first page in
// place with nothing said reads as "not found", and the Turkish empty state
// is "Kayıt yok". The next thing typed asks again. An answer that lost the
// race is dropped, including a failure.

function asks(request: Request, action: string, query: string): boolean {
  const data = request.postData() ?? "";
  return (
    request.url().includes("/api/v1/action") &&
    data.includes(action) &&
    data.includes(`"query":${JSON.stringify(query)}`)
  );
}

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

test("a failed list search says it could not ask, and the next keystroke tries again", async ({ page }) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const act = actions(page, token);
  const stamp = unique();
  // Newest partners are first. One of ours keeps the first page from being
  // the empty state before the search is even tried.
  const staying = `Duruyor${stamp}`;
  await act("partners.create", { name: staying });

  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") }).first()).toBeVisible();
  const table = page.locator("table").first();
  const list = table.locator("..");
  const first = table.getByRole("cell").first();
  await expect(first).toBeVisible();
  const kept = (await first.innerText()).trim();

  const missed = `miss-${stamp}`;
  const down = `down-${stamp}`;
  await page.route("**/api/v1/action", async (route) => {
    const request = route.request();
    if (asks(request, "partners.list", missed)) {
      await route.fulfill({
        status: 503,
        contentType: "application/json",
        body: JSON.stringify({ code: "door.timed_out", params: { seconds: "30" } }),
      });
      return;
    }
    if (asks(request, "partners.list", down)) {
      await route.abort("timedout");
      return;
    }
    await route.continue();
  });

  const box = page.getByRole("searchbox", { name: text("list.search") });
  await box.fill(missed);
  await expect(list.getByRole("alert")).toHaveText(text("door.timed_out"));
  await expect(list.getByText(text("list.empty"))).toHaveCount(0);
  await expect(table.getByRole("cell").first()).toHaveText(kept);

  // A request that never answers is the same fact, in the list's own words.
  await box.fill(down);
  await expect(list.getByRole("alert")).toHaveText(text("list.could_not_ask"));
  await expect(list.getByText(text("list.empty"))).toHaveCount(0);
  await expect(table.getByRole("cell").first()).toHaveText(kept);

  // The next thing typed asks again. Nothing matched is then the empty state,
  // and the failure is gone.
  const nobody = `nobody-${stamp}`;
  await box.fill(nobody);
  await expect(list.getByRole("alert")).toHaveCount(0);
  await expect(page.getByText(text("list.empty"))).toBeVisible();
  await expect(table.getByRole("cell", { name: staying, exact: true })).toHaveCount(0);
});

test("an older list search never replaces a newer one", async ({ page }) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const act = actions(page, token);
  const stamp = unique();
  const keptName = `Kept${stamp}a`;
  const staleName = `Stale${stamp}b`;
  await act("partners.create", { name: keptName });
  await act("partners.create", { name: staleName });

  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") }).first()).toBeVisible();

  let release = () => {};
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/api/v1/action", async (route) => {
    if (asks(route.request(), "partners.list", staleName)) {
      await gate;
    }
    await route.continue();
  });

  const box = page.getByRole("searchbox", { name: text("list.search") });
  const staleAsked = page.waitForRequest((request) => asks(request, "partners.list", staleName));
  await box.fill(staleName);
  await staleAsked;

  const keptAnswer = page.waitForResponse((response) => asks(response.request(), "partners.list", keptName));
  await box.fill(keptName);
  expect((await keptAnswer).ok()).toBeTruthy();
  await expect(page.getByRole("cell", { name: keptName, exact: true })).toBeVisible();

  const staleAnswer = page.waitForResponse((response) => asks(response.request(), "partners.list", staleName));
  release();
  await staleAnswer;
  // The late rows are dropped after they arrive. Checking at once would pass
  // before they had been drawn.
  await page.waitForTimeout(400);
  expect(await page.getByRole("cell", { name: staleName, exact: true }).count()).toBe(0);
  await expect(page.getByRole("cell", { name: keptName, exact: true })).toBeVisible();
});

test("an older failed search does not cover a newer answer", async ({ page }) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const act = actions(page, token);
  const stamp = unique();
  const keptName = `Kept${stamp}c`;
  const slow = `slow-${stamp}`;
  await act("partners.create", { name: keptName });

  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") }).first()).toBeVisible();

  let release = () => {};
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/api/v1/action", async (route) => {
    if (asks(route.request(), "partners.list", slow)) {
      await gate;
      await route.fulfill({
        status: 503,
        contentType: "application/json",
        body: JSON.stringify({ code: "door.timed_out", params: { seconds: "30" } }),
      });
      return;
    }
    await route.continue();
  });

  const box = page.getByRole("searchbox", { name: text("list.search") });
  const slowAsked = page.waitForRequest((request) => asks(request, "partners.list", slow));
  await box.fill(slow);
  await slowAsked;

  const keptAnswer = page.waitForResponse((response) => asks(response.request(), "partners.list", keptName));
  await box.fill(keptName);
  expect((await keptAnswer).ok()).toBeTruthy();
  await expect(page.getByRole("cell", { name: keptName, exact: true })).toBeVisible();

  const slowAnswer = page.waitForResponse((response) => asks(response.request(), "partners.list", slow));
  release();
  await slowAnswer;
  await page.waitForTimeout(400);
  expect(await page.getByRole("alert", { name: text("door.timed_out") }).count()).toBe(0);
  await expect(page.getByRole("cell", { name: keptName, exact: true })).toBeVisible();
});

test("a palette search that fails says so instead of nothing found", async ({ page }) => {
  test.setTimeout(90_000);
  await signIn(page);
  const text = await labels(page);
  // Letters alone: a record another walk made may carry the same digits.
  const stamp = String(unique()).replace(/\d/g, (digit) => "qwxjvzkyhf".charAt(Number(digit)));
  const missed = `zz${stamp}`;
  const again = `zz${stamp}q`;

  await page.route("**/api/v1/action", async (route) => {
    if (asks(route.request(), "shell.search", missed)) {
      await route.abort("timedout");
      return;
    }
    await route.continue();
  });

  await page.keyboard.press("ControlOrMeta+k");
  const palette = page.getByRole("dialog", { name: text("shell.palette") });
  await expect(palette).toBeVisible();
  await palette.getByPlaceholder(text("shell.palette")).fill(missed);
  await expect(palette.getByRole("alert")).toHaveText(text("list.could_not_ask"));
  await expect(palette.getByText(text("list.empty"))).toHaveCount(0);

  await palette.getByPlaceholder(text("shell.palette")).fill(again);
  await expect(palette.getByRole("alert")).toHaveCount(0);
  await expect(palette.getByText(text("list.empty"))).toBeVisible();
});

for (const width of [1280, 390]) {
  for (const palette of [false, true]) {
    test(`empty pages continue in the ${palette ? "palette" : "list"} (${width})`, async ({ page }) => {
      await page.setViewportSize({ width, height: 844 });
      await signIn(page);
      const text = await labels(page);
      if (palette) await page.keyboard.press("Control+k");
      else await openEntry(page, text("partners.nav.partners"));
      const scope = palette ? page.getByRole("dialog") : page.locator("body");
      const box = palette ? scope.getByRole("combobox") : page.getByPlaceholder(text("list.search"));
      const calls: number[] = [];
      let release = () => {};
      const gate = new Promise<void>((resolve) => { release = resolve; });
      const later = "zzlater240";
      const absent = "zzabsent1100";
      await page.route("**/api/v1/action", async (route) => {
        const request = route.request();
        if (request.postDataJSON()?.action === "shell.ask") return route.fulfill({ json: {} });
        const action = palette ? "shell.search" : "partners.list";
        const body = request.postDataJSON();
        const input = body.action?.context ?? body.context;
        if (!input || !asks(request, action, input.query) || ![later, absent].includes(input.query))
          return route.continue();
        const index = Number(input.cursor ?? "0");
        calls.push(index);
        if (index === 1 && input.query === later) await gate;
        const hit = input.query === later && index === 2;
        const row = palette
          ? { title: later, screen: "screen:partners.partner", list: "partners.title.list", icon: "book" }
          : { id: "240", name: later, code: "C240" };
        await route.fulfill({ json: {
          rows: hit ? [row] : [],
          nextCursor: hit || index === 10 ? null : String(index + 1),
        } });
      });
      await box.fill(later);
      try {
        await expect.poll(() => calls.length).toBe(2);
        await expect(scope.getByRole("status").filter({ hasText: text("list.looking") })).toBeVisible();
      } finally {
        release();
      }
      await expect(scope.getByRole(palette ? "option" : "row", { name: new RegExp(later) })).toBeVisible();
      expect(calls.splice(0)).toEqual([0, 1, 2]);
      await box.fill(absent);
      const more = scope.getByRole("button", { name: text("list.more"), exact: true });
      await expect(more).toBeVisible();
      expect(calls).toEqual([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
      await expect(scope.getByText(text("list.empty"), { exact: true })).toHaveCount(0);
      await more.click();
      await expect(scope.getByText(text("list.empty"), { exact: true })).toBeVisible();
      expect(calls.at(-1)).toBe(10);
      await expect(more).toHaveCount(0);
    });
  }
}

for (const width of [1280, 390]) {
  test(`the palette keeps early results through a later error (${width})`, async ({ page }) => {
    await page.setViewportSize({ width, height: 844 });
    await signIn(page);
    const text = await labels(page);
    let release = () => {};
    const gate = new Promise<void>((resolve) => { release = resolve; });
    let waiting = false;
    await page.route("**/api/v1/action", async (route) => {
      const body = route.request().postDataJSON();
      if (body.action === "shell.ask") return route.fulfill({ json: {} });
      if (body.action !== "shell.search") return route.continue();
      if (body.context.cursor) {
        waiting = true;
        await gate;
        return route.abort("timedout");
      }
      await route.fulfill({ json: {
        rows: [{ title: "Early result", screen: "screen:partners.partner", list: "partners.title.list", icon: "book" }],
        nextCursor: "pending",
      } });
    });
    await page.keyboard.press("Control+k");
    const palette = page.getByRole("dialog");
    await palette.getByRole("combobox").fill("zzearly");
    const hit = palette.getByRole("option", { name: /Early result/ });
    try {
      await expect.poll(() => waiting).toBe(true);
      await expect(palette.getByRole("status")).toHaveText(text("list.looking"));
      await expect(hit).toBeVisible();
    } finally {
      release();
    }
    await expect(palette.getByRole("alert")).toHaveText(text("list.could_not_ask"));
    await expect(hit).toBeVisible();
    await expect(palette.getByRole("status")).toHaveCount(0);
  });
}
