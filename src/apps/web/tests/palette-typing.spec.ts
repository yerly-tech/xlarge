import { expect, test } from "@playwright/test";
import { signIn } from "./session";

// A key pressed while the palette is open and its box has no focus still goes
// into the box. What is asked then is what the box says, that key included:
// asked without it, the answers belonged to other words than the ones shown.
test("the palette asks for the words its box shows, the last letter included", async ({ page }) => {
  await signIn(page);
  const asked: string[] = [];
  page.on("request", (request) => {
    if (!request.url().endsWith("/api/v1/action")) return;
    const body = request.postDataJSON() as { action?: unknown; context?: { text?: string } } | null;
    if (body?.action === "shell.ask") asked.push(body.context?.text ?? "");
  });
  await page.keyboard.press("Control+k");
  const box = page.getByRole("dialog").getByRole("combobox");
  await expect(box).toBeFocused();
  await box.pressSequentially("custome");
  await box.blur();
  await page.keyboard.press("r");
  await expect(box).toHaveValue("customer");
  await expect.poll(() => asked.at(-1)).toBe("customer");
});
