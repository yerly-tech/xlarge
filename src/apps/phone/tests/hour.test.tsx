import { expect, test } from "nsh/test";
import { FakeSafe, FakeServer, screen } from "./fake";
import { asked, place, signIn, xl } from "./steps";

const ONE = "https://one.example.com";
const HOME = "screen:partners.list";
const BOX = "id:partners.list:at";
const DESCRIBE = "shell.describe";
const storage = { place: place(ONE, "one") };

function form(at: string, id = "at"): readonly unknown[] {
  return screen(HOME, [
    { component: "Form", submit: "visits.save", children: [id] },
    { id, component: "Field", field: "at", input: "datetime", label: "When", default: at },
  ]);
}

function visits(zone: string): FakeServer {
  const server = new FakeServer(ONE, { key: "one" });
  server.answers.set(DESCRIBE, () => ({ workspace: { timezone: zone }, reads: server.reads }));
  server.screens.set(HOME, form("2026-10-09T21:15:00Z"));
  return server;
}

test("the very first page uses the workspace hour after sign-in and on reopening", async () => {
  const server = visits("Europe/Istanbul");
  server.slow.set(DESCRIBE, 150);
  const { modules } = new FakeSafe();
  const app = await xl([server], { storage, modules });
  await signIn(app);
  await app.waitFor(BOX);
  expect(app.value(BOX)).toBe("2026-10-10T00:15");
  expect(asked(app, DESCRIBE)).toBe(1);

  server.answers.set(DESCRIBE, () => ({ workspace: { timezone: "America/New_York" } }));
  const again = await xl([server], { storage: app.storage(), modules });
  await again.waitFor(BOX);
  expect(again.value(BOX)).toBe("2026-10-09T17:15");
  expect(asked(again, DESCRIBE)).toBe(1);
});

test("a date and time go without a zone and come back as typed", async () => {
  const server = visits("Europe/Istanbul");
  // The same pair as a_typed_time_is_read_where_the_workspace_is in clock.rs.
  const typed = "2026-10-09T14:30";
  server.screens.set(HOME, form(""));
  server.writes.set("visits.save", () => {
    server.screens.set(HOME, form("2026-10-09T11:30:00Z", "saved"));
    return { id: "visit" };
  });
  const app = await xl([server], { storage });
  await signIn(app);
  await app.waitFor(BOX);
  await app.type(BOX, typed);
  await app.press("id:partners.list:root:submit");
  await app.waitFor("id:partners.list:saved");
  expect(server.did[0]?.input).toEqual({ at: typed });
  expect(app.value("id:partners.list:saved")).toBe(typed);
  expect(asked(app, DESCRIBE)).toBe(1);
});

test("signing out forgets the zone even when the next session has none", async () => {
  const server = visits("Asia/Dubai");
  const app = await xl([server], { storage });
  await signIn(app);
  await app.waitFor(BOX);
  expect(app.value(BOX)).toBe("2026-10-10T01:15");
  await app.press("id:sign-out");
  server.answers.delete(DESCRIBE);
  await signIn(app);
  await app.waitFor(BOX);
  expect(app.value(BOX)).toBe("2026-10-09T21:15:00Z");
  expect(asked(app, DESCRIBE)).toBe(2);
});

test("an unknown zone, a refusal or no answer leaves the written time and a usable page", async () => {
  for (const reply of ["unknown", "refused", "lost"]) {
    const server = visits("Unknown/City");
    if (reply === "refused") server.fails.set(DESCRIBE, { status: 503, body: { code: "db.busy" } });
    if (reply === "lost") server.slow.set(DESCRIBE, 3_600_000);
    const app = await xl([server], { storage });
    await signIn(app);
    await app.waitFor(BOX);
    expect(app.value(BOX)).toBe("2026-10-09T21:15:00Z");
    expect(app.enabled(BOX)).toBe(true);
    expect(app.shows("id:notice")).toBe(false);
    expect(asked(app, DESCRIBE)).toBe(1);
  }
});
