import { expect, test, type Page } from "@playwright/test";
import { DEVELOPER_EMAIL, daysAfter, labels, signIn, unique, workspaceToday } from "./session";

// Points and a badge (spec 178). A challenge counts this person's to-dos
// while today sits inside its period. Nothing measured is zero. One to-do
// that matches is a point, and the badge is given once the target is met.

async function call(
  page: Page,
  token: string,
  action: string,
  context: Record<string, unknown>,
): Promise<Record<string, unknown>> {
  const response = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action, context },
  });
  expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
  return response.json();
}

function rowsOf(body: Record<string, unknown>): Record<string, unknown>[] {
  if (!Array.isArray(body.rows)) return [];
  return body.rows.filter(
    (row): row is Record<string, unknown> => row !== null && typeof row === "object",
  );
}

test("a challenge scores a point and gives a badge", async ({ page }) => {
  const token = await signIn(page);
  await labels(page);
  const stamp = unique();
  const badge = `Closer ${stamp}`.slice(0, 40);

  const people = await call(page, token, "identity.list", { limit: 50 });
  const me = rowsOf(people).find((row) => row.email === DEVELOPER_EMAIL);
  expect(typeof me?.id).toBe("string");
  const person = String(me?.id);

  // A challenge that is over is not counted again, so this one is under way
  // whichever day the walk runs.
  const today = await workspaceToday(page, token);
  const saved = await call(page, token, "gamification.put", {
    goal: {
      name: `Closed ${stamp}`,
      model: "activity",
      measure: "count",
      whoField: "assignee",
      whoRecord: true,
      onField: "due_on",
      filterField: "summary",
      filterEquals: stamp,
      target: 1,
    },
    challenge: {
      name: `Under way ${stamp}`,
      starts: daysAfter(today, -30),
      ends: daysAfter(today, 30),
      members: [person],
      badge,
    },
  });
  expect(typeof saved.challenge).toBe("string");
  const challenge = String(saved.challenge);

  await call(page, token, "gamification.compute", {});
  const quiet = await call(page, token, "gamification.board", { challenge });
  const before = rowsOf(quiet).find((row) => row.person === person);
  expect(before?.value).toBe(0);
  expect(Array.isArray(quiet.badges) ? quiet.badges : []).toHaveLength(0);

  await call(page, token, "activities.schedule", {
    type: "todo",
    summary: stamp,
    dueOn: today,
    assignee: person,
  });
  await call(page, token, "gamification.compute", {});
  const board = await call(page, token, "gamification.board", { challenge });
  const after = rowsOf(board).find((row) => row.person === person);
  expect(after?.value).toBeGreaterThanOrEqual(1);
  const badges = Array.isArray(board.badges) ? board.badges : [];
  expect(
    badges.some(
      (row) =>
        row !== null &&
        typeof row === "object" &&
        (row as { name?: unknown }).name === badge &&
        (row as { person?: unknown }).person === person,
    ),
  ).toBeTruthy();
});
