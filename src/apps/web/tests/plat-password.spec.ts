import { expect, test } from "@playwright/test";
import { DEVELOPER_EMAIL, labels, unique } from "./session";

// Forgotten password (spec 178). Asking is answered the same way on the
// screen whether or not the address has an account. The walk stays signed out.

test("forgotten password gives the same answer for any address", async ({ page }) => {
  await page.goto("/");
  const text = await labels(page);
  const sentence = text("auth.reset_no_mail");

  await page.getByRole("button", { name: text("auth.action.forgot_password"), exact: true }).click();
  await expect(page.getByRole("heading", { name: text("auth.title.reset_password") })).toBeVisible();

  const send = text("auth.action.send_reset");
  const email = text("auth.field.email");

  async function askFor(address: string): Promise<void> {
    await page.getByLabel(email).fill(address);
    const pending = page.waitForResponse(
      (response) =>
        response.request().method() === "POST" &&
        (response.request().postData() ?? "").includes("auth.request_password_reset"),
    );
    await page.getByRole("button", { name: send, exact: true }).click();
    const response = await pending;
    expect(response.ok(), `${response.status()} ${await response.text()}`).toBeTruthy();
    await expect(page.getByRole("status").filter({ hasText: sentence })).toHaveText(sentence);
  }

  await askFor(DEVELOPER_EMAIL);
  const first = await page.getByRole("status").filter({ hasText: sentence }).innerText();
  await askFor(`nobody-${unique()}@example.com`);
  const second = await page.getByRole("status").filter({ hasText: sentence }).innerText();
  expect(second).toBe(first);
});
