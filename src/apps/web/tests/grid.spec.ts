import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// The measurement A2UI was chosen against.
//
// The protocol's own catalog was designed for conversation: cards, text,
// buttons. An ERP list is a thousand rows with sorting and paging, and the
// honest question for phase 0 was whether a screen delivered as data can carry
// that. If this is slow, the bet was wrong, and it is cheaper to know now.
//
// The gate: a full page of rows arrives, renders and scrolls without the page
// becoming unresponsive.

const PAGE_SIZE = 200; // the platform's maximum page

async function seed(page: Page, token: string, count: number): Promise<void> {
  // Seeded through the same action a person's button calls, carrying the same
  // session a person would carry. There is no test back door into the database
  // and no way past the door, which is part of what is being proven.
  // A few at a time. Two hundred opens at once fill the accept queue and the
  // proxy reports 502, which is not a refused write.
  const refused = [];
  for (let start = 0; start < count; start += 8) {
    const requests = [];
    for (let index = start; index < Math.min(count, start + 8); index += 1) {
      requests.push(
        page.request.post("/api/v1/action", {
          headers: { authorization: `Bearer ${token}` },
          data: {
            surfaceId: "partners.form",
            action: "partners.create",
            context: { name: `Bulk partner ${String(index).padStart(4, "0")}` },
          },
        }),
      );
    }
    const answers = await Promise.all(requests);
    refused.push(...answers.filter((answer) => !answer.ok()));
  }
  // Every answer is looked at. Thrown away, a refused write shows up two
  // assertions later as a row count that is short by one, which reads like a
  // paging bug and is not one.
  const first = refused[0];
  if (first) {
    throw new Error(
      `seeding ${count} partners: ${refused.length} were refused, the first with ${first.status()} ${await first.text()}`,
    );
  }
}

test("a full page of rows renders and stays responsive", async ({ page }) => {
  // Writing the rows takes a slow machine more than the usual 90 seconds.
  // What is measured below is the page, and its limits stay as they are.
  test.setTimeout(240_000);
  const token = await signIn(page);
  const text = await labels(page);
  await seed(page, token, PAGE_SIZE);

  // Opened from the menu rather than by loading the page: which screen this
  // client opens on is the server's to say, and what is measured here is a
  // full page of rows arriving and drawing.
  const started = Date.now();
  await openEntry(page, text("partners.nav.partners"));

  // The page the screen declared, and a header. More than fifty used to be
  // enough to pass, and fifty is what a list returns when nobody asks for a
  // size, so a screen that lost its page size would have been measured at a
  // quarter of the load this test exists to measure.
  const rows = page.getByRole("row");
  await expect(rows).toHaveCount(PAGE_SIZE + 1);
  // The header alone can be visible while the list is still loading.
  await expect(rows.nth(1)).toBeVisible();
  const firstPaint = Date.now() - started;

  // Scroll to the end and back, then check the page still answers a click.
  const scrollStarted = Date.now();
  await page.mouse.wheel(0, 20_000);
  await page.mouse.wheel(0, -20_000);
  const scrolled = Date.now() - scrollStarted;

  const clickStarted = Date.now();
  await page.getByRole("button", { name: text("partners.action.create") }).click();
  await expect(page.getByLabel(text("partners.field.name"))).toBeVisible();
  const responded = Date.now() - clickStarted;

  console.log(
    `grid: ${PAGE_SIZE + 1} rows, first paint ${firstPaint} ms, scroll ${scrolled} ms, click answered in ${responded} ms`,
  );

  // The gate is responsiveness, not a stopwatch record: a click after the
  // scroll must still be answered promptly.
  expect(responded).toBeLessThan(2000);
});

// A list is longer than one page.
//
// The server had sent a cursor since phase 1 and no line of the client read it,
// so every list was exactly one page long however many rows it had: a
// workspace with sixty departments showed fifty and gave no sign of the rest.
// The screen now says where the next page starts, and a button asks for it.
test("a second page arrives when the first one ends", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);

  // Other tests share this server, so the total is counted rather than assumed:
  // at least one page and a bit, and exactly what the list action says.
  const stamp = unique();
  for (let n = 0; n < 55; n += 1) {
    const answer = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: {
        surfaceId: "",
        action: "departments.create",
        context: { code: `G${stamp}-${n}`.slice(-24), name: `Paged ${n}` },
      },
    });
    expect(answer.ok(), await answer.text()).toBe(true);
  }
  let total = 0;
  let cursor: string | undefined;
  do {
    const answer = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action: "departments.list", context: { limit: 200, ...(cursor ? { cursor } : {}) } },
    });
    const body = (await answer.json()) as { rows: unknown[]; nextCursor?: string };
    total += body.rows.length;
    cursor = body.nextCursor;
  } while (cursor);
  expect(total).toBeGreaterThan(50);

  await openEntry(page, text("departments.nav.departments"));
  const rows = page.getByRole("row");
  const more = page.getByRole("button", { name: text("list.more"), exact: true });

  // The screen's own page of fifty, and a way to the rest.
  await expect(rows).toHaveCount(50 + 1);
  await expect(more).toBeVisible();

  // Pressed twice before the first answer arrives: the second press must not
  // fetch the same page again, or the list shows the same rows twice.
  await more.dblclick();
  await expect(rows).toHaveCount(Math.min(total, 100) + 1);

  // Until there is nothing left, and then the button goes.
  while (await more.isVisible()) {
    const before = await rows.count();
    await more.click();
    await expect(rows).not.toHaveCount(before);
  }
  await expect(rows).toHaveCount(total + 1);

  // Every row once. A cursor handed back wrongly shows as a row twice, which a
  // count alone would read as a longer list.
  const codes = await page.locator("tbody tr td:first-child").allTextContents();
  expect(new Set(codes).size, "a row appeared on two pages").toBe(codes.length);
});
