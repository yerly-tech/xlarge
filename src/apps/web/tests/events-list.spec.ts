import { expect, test } from "@playwright/test";
import { daysAfter, workspaceToday } from "./session";
import { must, openWalk } from "./web-walk";

// The public list (spec 190). Announced events that have not ended show the
// date, the place, the seats left and a link to the event's page. One that
// is still only booked stays off the list.

test("the public list links an announced event and hides one that is not", async ({ page }) => {
  const { token, text, stamp, origin, call } = await openWalk(page);
  // Days still to come, counted from today: an event that ended is not listed.
  const today = await workspaceToday(page, token);
  const day = daysAfter(today, 60);
  const later = daysAfter(today, 90);
  const title = `List day ${stamp}`;
  const place = `Hall ${stamp}`;
  const made = await must(
    await call("company_events.create", {
      title,
      startsAt: `${day}T09:30`,
      endsAt: `${day}T17:00`,
      place,
    }),
    "company_events.create",
  );
  await must(
    await call("company_events.create_ticket", {
      event: made.id,
      name: `Seat ${stamp}`,
      priceKurus: 0,
      seatLimit: 8,
    }),
    "company_events.create_ticket",
  );
  await must(
    await call("company_events.update", {
      id: made.id,
      version: made.version,
      state: "announced",
    }),
    "company_events.update",
  );
  const hidden = `Booked ${stamp}`;
  const booked = await must(
    await call("company_events.create", {
      title: hidden,
      startsAt: `${later}T09:30`,
      endsAt: `${later}T11:00`,
      place: "Back room",
    }),
    "company_events.create",
  );
  await must(
    await call("company_events.update", {
      id: booked.id,
      version: booked.version,
      state: "booked",
    }),
    "company_events.update",
  );

  await page.goto(`${origin}/events`);
  const row = page.locator("li").filter({ hasText: title });
  await expect(row).toBeVisible();
  await expect(row.getByRole("link", { name: title })).toHaveAttribute("href", `/events/${made.id}`);
  await expect(row).toContainText(text("company_events.public.date"));
  await expect(row).toContainText(day);
  await expect(row).toContainText(text("company_events.public.place"));
  await expect(row).toContainText(place);
  await expect(row).toContainText(text("company_events.public.seats"));
  await expect(row).toContainText("8");
  await expect(page.getByText(hidden)).toHaveCount(0);

  await row.getByRole("link", { name: title }).click();
  await expect(page).toHaveURL(new RegExp(`/events/${made.id}$`));
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
});
