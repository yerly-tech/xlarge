import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import { must, openWalk } from "./web-walk";

// A published course on the public site (spec 178, website_slides): an outside
// learner signs up, takes the course's quiz and, having passed, holds a
// certificate. The code on it opens a page that says only the name, the course
// and the day, and the PDF is the same page as a file.

/** The code mailed to this address, which a development server writes to its log. */
async function mailedCode(email: string): Promise<string> {
  let code = "";
  await expect
    .poll(() => {
      const log = readFileSync("../../../target/tmp/passkey-server.log", "utf8").replace(
        /\x1b\[[0-?]*[ -/]*[@-~]/g,
        "",
      );
      const line = log
        .split("\n")
        .filter((one) => one.includes(email) && one.includes("code="))
        .at(-1);
      code = /code="?(\d{6})/.exec(line ?? "")?.[1] ?? "";
      return code !== "";
    })
    .toBe(true);
  return code;
}

test("an outside learner passes the quiz and verifies the certificate", async ({ page }) => {
  test.setTimeout(120_000);
  const { token, text, stamp, origin, call } = await openWalk(page);

  const title = `Slides ${stamp}`;
  const code = `s${stamp}`.toUpperCase();
  const drafted = await must(
    await call("trainings.course_draft", { code, title }),
    "trainings.course_draft",
  );
  const course = (drafted.rows as { id: string; code: string }[]).find(
    (row) => row.code === code,
  );
  expect(course, JSON.stringify(drafted)).toBeTruthy();
  for (let n = 1; n <= 5; n += 1) {
    await must(
      await call("trainings.question_save", {
        course: course!.id,
        prompt: `Question ${n} ${stamp}`,
        choices: "Yes\nNo",
        correct: 0,
      }),
      "trainings.question_save",
    );
  }
  const editor = await must(await call("trainings.course_editor", {}), "trainings.course_editor");
  const ready = (editor.rows as { id: string; code: string; version: number }[]).find(
    (row) => row.id === course!.id,
  );
  expect(ready, JSON.stringify(editor)).toBeTruthy();
  await must(
    await call("trainings.course_publish", { id: ready!.id, version: ready!.version }),
    "trainings.course_publish",
  );
  await must(await call("trainings.offer_outside", { course: ready!.id }), "trainings.offer_outside");

  const learner = `Ada ${stamp}`;
  const email = `slides-${stamp}@example.com`;
  await page.goto(`${origin}/learn/${ready!.code}`);
  await page.locator('input[name="name"]').fill(learner);
  await page.locator('input[name="email"]').fill(email);
  await page.getByRole("button", { name: text("trainings.outside.sign") }).click();

  // Nobody is signed in until the code mailed to that address comes back.
  await expect(page.getByText(text("trainings.outside.code_sent"))).toBeVisible();
  await expect(page.getByText(`Question 1 ${stamp}`)).toHaveCount(0);
  await page.locator('input[name="one_time_code"]').fill(await mailedCode(email));
  await page.getByRole("button", { name: text("trainings.outside.code_confirm") }).click();

  // The free course opens at once, so the quiz is on the same page.
  await expect(page.getByText(`Question 1 ${stamp}`)).toBeVisible();
  for (let n = 0; n <= 4; n += 1) {
    await page.locator(`input[name="q${n}"][value="0"]`).check();
  }
  await page.getByRole("button", { name: text("trainings.outside.quiz_send") }).click();
  await expect(page.getByText(/100/).first()).toBeVisible();

  const verify = page.locator('a[href^="/verify/"]').first();
  await expect(verify).toBeVisible();
  const href = await verify.getAttribute("href");
  expect(href, "the verification link").toBeTruthy();
  const certificateCode = href!.split("/").filter(Boolean).at(-1)!;

  await page.goto(`${origin}${href}`);
  await expect(page.getByText(learner, { exact: true })).toBeVisible();
  await expect(page.getByText(title, { exact: true })).toBeVisible();
  await expect(page.locator("body")).not.toContainText(email);
  await page.screenshot({ path: test.info().outputPath("certificate.png"), fullPage: true });

  // The browser resolves the site's .localhost name, including on Linux.
  const pdf = await page.evaluate(async (code) => {
    const response = await fetch(`/certificate/${code}`);
    const signature = await (await response.blob()).slice(0, 4).text();
    return { ok: response.ok, status: response.status, type: response.headers.get("content-type"), signature };
  }, certificateCode);
  expect(pdf.ok, String(pdf.status)).toBeTruthy();
  expect(pdf.type).toContain("application/pdf");
  expect(pdf.signature).toBe("%PDF");

  // The same code with no certificate behind it is not a page.
  const missing = await page.evaluate(async () => (await fetch("/verify/nothingmatchesatall")).status);
  expect(missing).toBe(404);
  void token;
});
