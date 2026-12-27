import { expect, test, type Page } from "@playwright/test";
import { revealEntry, WALK_TRANSFER_IBAN } from "./session";
import { must, openWalk } from "./web-walk";

// The event page. A free ticket is confirmed on the page, and its code opens
// a ticket with a QR. Desktop and phone are the two widths the walks use.
//
// A paid ticket uses transfer, the same way the shop checkout does. Plans
// stay off on this server, so demo is refused (`payment.demo_live`) and is
// not used. The seat stays pending and the QR stays hidden until the
// transfer is done, which is a person's later step. No legal text is drawn.

// turkish-on-purpose: the legal text this walk proves absent, in the words a Turkish buyer reads.
const LEGAL = /cayma|withdrawal|widerruf|mesafeli|preliminary|ön bilgilendirme|on bilgilendirme/i;

test("a visitor registers for a free ticket and opens its QR", async ({ page }) => {
  const { text, stamp, origin, call } = await openWalk(page);
  const title = `Walk day ${stamp}`;
  const made = await must(
    await call("company_events.create", { title, startsAt: "2026-12-01T09:30" }),
    "company_events.create",
  );
  const freeName = `Walk free ${stamp}`;
  const paidName = `Walk paid ${stamp}`;
  const free = await must(
    await call("company_events.create_ticket", {
      event: made.id,
      name: freeName,
      priceKurus: 0,
      seatLimit: 5,
    }),
    "company_events.create_ticket",
  );
  await must(
    await call("company_events.create_ticket", {
      event: made.id,
      name: paidName,
      priceKurus: 2500,
      seatLimit: 5,
    }),
    "company_events.create_ticket",
  );

  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await page.goto(`${origin}/events/${made.id}`);
    await expect(page.getByRole("heading", { name: title })).toBeVisible();
    await expect(page.locator(`select[name="ticket"] option[value="${free.id}"]`)).toHaveCount(1);
    await expect(page.locator("select[name='provider']")).toBeVisible();
    await expect(page.locator("body")).not.toContainText(LEGAL);

    await page.locator('input[name="name"]').fill(`Ada ${width}`);
    await page.locator('input[name="email"]').fill(`ada-${width}-${stamp}@example.com`);
    await page.locator('select[name="ticket"]').selectOption(free.id);
    await page.locator('select[name="provider"]').selectOption("demo");
    await page.getByRole("button", { name: text("website.event.register") }).click();

    await expect(page.getByText(text("website.event.confirmed"))).toBeVisible();
    await expect(page.locator("body")).not.toContainText(LEGAL);
    await page.getByRole("link", { name: text("website.event.see") }).click();
    await expect(page.locator("svg")).toBeVisible();
    await expect(page.getByText(`Ada ${width}`)).toBeVisible();
    await expect(page.locator("body")).not.toContainText(LEGAL);
  }
});

test("a paid ticket stays pending on transfer and shows no QR", async ({ page }) => {
  const { text, stamp, origin, call } = await openWalk(page);
  test.setTimeout(120_000);
  const banked = await call("bank.add_account", {
    name: `Walk bank ${stamp}`,
    bank: "Walk Bank",
    iban: WALK_TRANSFER_IBAN,
    currency: "TRY",
    ledgerAccount: "102",
  });
  if (!banked.ok && !banked.raw.includes("bank.iban_taken")) {
    await must(banked, "bank.add_account");
  }
  // Another walk may have saved the same transfer already: then it is there.
  const transfer = await call("payment.save", {
    kind: "transfer",
    enabled: true,
    iban: WALK_TRANSFER_IBAN,
    currency: "TRY",
    version: 0,
  });
  if (!transfer.ok && !transfer.raw.includes("payment.stale")) {
    await must(transfer, "payment.save");
  }
  const title = `Walk paid day ${stamp}`;
  const made = await must(
    await call("company_events.create", { title, startsAt: "2026-12-01T09:30" }),
    "company_events.create",
  );
  const paid = await must(
    await call("company_events.create_ticket", {
      event: made.id,
      name: `Walk seat ${stamp}`,
      priceKurus: 2500,
      seatLimit: 5,
    }),
    "company_events.create_ticket",
  );

  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await page.goto(`${origin}/events/${made.id}`);
    await expect(page.getByRole("heading", { name: title })).toBeVisible();
    await page.locator('input[name="name"]').fill(`Ada ${width}`);
    await page.locator('input[name="email"]').fill(`pay-${width}-${stamp}@example.com`);
    await page.locator('select[name="ticket"]').selectOption(paid.id);
    await page.locator('select[name="provider"]').selectOption("transfer");
    await page.getByRole("button", { name: text("website.event.register") }).click();

    await expect(page.getByText(text("website.event.pending"))).toBeVisible();
    await expect(page.getByRole("link", { name: text("website.event.see") })).toHaveCount(0);
    await expect(page.locator("svg")).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText(LEGAL);
  }
});

async function menu(page: Page, label: string): Promise<void> {
  const entry = page.getByRole("button", { name: label, exact: true });
  // The shell draws its menu after the page loads; this waits for it.
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await revealEntry(page, entry, label);
  await entry.click();
}

test("the door checks a ticket in once and refuses a cancelled one", async ({ page }) => {
  const { text, stamp, origin, call } = await openWalk(page);
  test.setTimeout(180_000);
  const title = `Walk door ${stamp}`;
  const made = await must(
    await call("company_events.create", { title, startsAt: "2026-12-01T09:30" }),
    "company_events.create",
  );
  const free = await must(
    await call("company_events.create_ticket", {
      event: made.id,
      name: `Walk door free ${stamp}`,
      priceKurus: 0,
      seatLimit: 8,
    }),
    "company_events.create_ticket",
  );

  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    const name = `Ada ${width}`;
    const email = `door-${width}-${stamp}@example.com`;
    await page.goto(`${origin}/events/${made.id}`);
    await page.locator('input[name="name"]').fill(name);
    await page.locator('input[name="email"]').fill(email);
    await page.locator('select[name="ticket"]').selectOption(free.id);
    await page.getByRole("button", { name: text("website.event.register") }).click();
    await page.getByRole("link", { name: text("website.event.see") }).click();
    const code = new URL(page.url()).pathname.split("/").pop() ?? "";
    expect(code.length).toBeGreaterThan(8);

    await page.goto("/");
    await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible();
    await menu(page, text("company_events.nav.door"));
    await page.getByLabel(text("company_events.field.ticket_code"), { exact: true }).fill(code);
    await page.getByRole("button", { name: text("company_events.action.check_in"), exact: true }).click();
    const checked = text("company_events.checked_in").replace("{name}", name);
    await expect(page.getByRole("status").filter({ hasText: name })).toContainText(checked);

    await page.getByLabel(text("company_events.field.ticket_code"), { exact: true }).fill(code);
    await page.getByRole("button", { name: text("company_events.action.check_in"), exact: true }).click();
    const again = text("company_events.already_checked_in").split("{when}")[1] ?? "";
    await expect(page.getByRole("status").filter({ hasText: name })).toContainText(again.trim());

    const dropped = `Bea ${width}`;
    const droppedMail = `drop-${width}-${stamp}@example.com`;
    await page.goto(`${origin}/events/${made.id}`);
    await page.locator('input[name="name"]').fill(dropped);
    await page.locator('input[name="email"]').fill(droppedMail);
    await page.locator('select[name="ticket"]').selectOption(free.id);
    await page.getByRole("button", { name: text("website.event.register") }).click();
    await page.getByRole("link", { name: text("website.event.see") }).click();
    const droppedCode = new URL(page.url()).pathname.split("/").pop() ?? "";
    const listed = await call("company_events.list_registrations", { event: made.id });
    expect(listed.ok, listed.raw).toBeTruthy();
    const rows = Array.isArray(listed.body) ? (listed.body as { id: string; email: string }[]) : [];
    const row = rows.find((one) => one.email === droppedMail);
    if (!row) throw new Error("the cancelled registration was not listed");
    await must(
      await call("company_events.cancel_registration", { id: row.id }),
      "company_events.cancel_registration",
    );

    await page.goto("/");
    await menu(page, text("company_events.nav.door"));
    await page.getByLabel(text("company_events.field.ticket_code"), { exact: true }).fill(droppedCode);
    await page.getByRole("button", { name: text("company_events.action.check_in"), exact: true }).click();
    await expect(page.getByRole("alert")).toContainText(text("company_events.ticket_cancelled"));
  }
});

test("the public page shows the agenda", async ({ page }) => {
  const { text, stamp, origin, call } = await openWalk(page);
  const title = `Walk agenda ${stamp}`;
  const made = await must(
    await call("company_events.create", { title, startsAt: "2026-12-01T09:00" }),
    "company_events.create",
  );
  const talk = `Opening ${stamp}`;
  await must(
    await call("company_events.add_session", {
      id: made.id,
      title: talk,
      startsAt: "2026-12-01T09:30",
      endsAt: "2026-12-01T10:15",
      room: "Hall A",
      speakers: "Ada, Can",
      bios: "Wrote the notes\n---\nLeads the lab",
      photos: "https://cdn.example/ada.png, https://cdn.example/can.png",
      tags: "Safety, Opening",
      quiz: "safety",
      live: "https://meet.example/room",
    }),
    "company_events.add_session",
  );

  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await page.goto(`${origin}/events/${made.id}`);
    await expect(page.getByRole("heading", { name: title })).toBeVisible();
    await expect(page.getByRole("heading", { name: text("website.event.agenda") })).toBeVisible();
    await expect(page.getByRole("listitem").filter({ hasText: talk })).toBeVisible();
    await expect(page.getByText("Hall A")).toBeVisible();
    await expect(page.getByText("Ada, Can")).toBeVisible();
    await expect(page.getByText("Wrote the notes")).toBeVisible();
    await expect(page.getByText("Leads the lab")).toBeVisible();
    await expect(page.locator("img[alt='Ada']")).toHaveAttribute(
      "src",
      "https://cdn.example/ada.png",
    );
    await expect(page.getByText("Safety, Opening")).toBeVisible();
    await expect(page.getByRole("link", { name: text("website.event.quiz") })).toHaveAttribute(
      "href",
      "/learn/SAFETY",
    );
    await expect(page.getByRole("link", { name: text("website.event.live") })).toHaveAttribute(
      "href",
      "https://meet.example/room",
    );
    await expect(page.locator("iframe, video")).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText(LEGAL);
  }
});

test("the public page embeds the stream while the session is on", async ({ page }) => {
  const { text, stamp, origin, call } = await openWalk(page);
  const title = `Walk live ${stamp}`;
  const made = await must(
    await call("company_events.create", { title, startsAt: "2026-12-01T09:00" }),
    "company_events.create",
  );
  const talk = `Live ${stamp}`;
  const start = new Date(Date.now() - 5 * 60 * 1000).toISOString();
  const end = new Date(Date.now() + 20 * 60 * 1000).toISOString();
  await must(
    await call("company_events.add_session", {
      id: made.id,
      title: talk,
      startsAt: start,
      endsAt: end,
      live: "https://meet.example/live",
    }),
    "company_events.add_session",
  );

  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await page.goto(`${origin}/events/${made.id}`);
    await expect(page.getByRole("listitem").filter({ hasText: talk })).toBeVisible();
    await expect(page.getByText(text("website.event.live_now"))).toBeVisible();
    await expect(page.locator("iframe")).toHaveAttribute("src", "https://meet.example/live");
    await expect(page.locator("video")).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText(LEGAL);
  }
});

test("the public page counts attendance after the session quiz", async ({ page }) => {
  const { text, stamp, origin, call } = await openWalk(page);
  const code = `W${stamp}`.replace(/[^A-Za-z0-9]/g, "").slice(0, 20);
  const drafted = await must(
    await call("trainings.course_draft", {
      code,
      title: `Walk quiz ${stamp}`,
      passMark: 80,
    }),
    "trainings.course_draft",
  );
  const course = (drafted.rows as { id: string; code: string; version: number }[]).find(
    (row) => row.code === code,
  );
  if (!course) throw new Error("the course was not drafted");
  for (let n = 1; n <= 5; n += 1) {
    await must(
      await call("trainings.question_save", {
        course: course.id,
        prompt: n === 1 ? `Walk question ${stamp}` : `Walk question ${n} ${stamp}`,
        choices: "Yes\nNo",
        correct: 0,
      }),
      "trainings.question_save",
    );
  }
  await must(
    await call("trainings.course_publish", { id: course.id, version: course.version }),
    "trainings.course_publish",
  );
  const title = `Walk quiz ${stamp}`;
  const made = await must(
    await call("company_events.create", { title, startsAt: "2026-12-01T09:00" }),
    "company_events.create",
  );
  const talk = `Quiz ${stamp}`;
  const start = new Date(Date.now() - 2 * 60 * 60 * 1000).toISOString();
  const end = new Date(Date.now() - 60 * 60 * 1000).toISOString();
  await must(
    await call("company_events.add_session", {
      id: made.id,
      title: talk,
      startsAt: start,
      endsAt: end,
      quiz: code,
    }),
    "company_events.add_session",
  );

  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await page.goto(`${origin}/events/${made.id}`);
    await expect(page.getByRole("listitem").filter({ hasText: talk })).toBeVisible();
    await expect(page.getByText(`Walk question ${stamp}`)).toBeVisible();
    await expect(page.getByText("Yes").first()).toBeVisible();
    await expect(page.locator("input[name='quizSession']")).toHaveCount(1);
    await expect(page.locator("iframe, video")).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText(LEGAL);
  }
  const form = page.locator("form").filter({ has: page.locator("input[name='quizSession']") });
  const mail = `ada-${stamp}@example.com`;
  await form.locator("input[name='name']").fill("Ada");
  await form.locator("input[name='email']").fill(mail);
  await form.getByRole("button", { name: text("website.event.count_me") }).click();
  await expect(page.getByText(text("website.event.counted"))).toBeVisible();
  await expect(page.getByText(`${text("website.event.attendance")} 1`)).toBeVisible();
  await form.locator("input[name='name']").fill("Ada");
  await form.locator("input[name='email']").fill(mail);
  await form.getByRole("button", { name: text("website.event.count_me") }).click();
  await expect(page.getByText(`${text("website.event.attendance")} 1`)).toBeVisible();
  await expect(page.getByText(`${text("website.event.attendance")} 2`)).toHaveCount(0);
});
