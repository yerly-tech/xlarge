import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, press, signIn, signOut, unfold, unique } from "./session";

// A person's own second step (spec 035). On a server that keeps apps, a
// person of a company turns a code from an app on from My account: the QR
// code and its link, then the app's first code. Their next sign-in by
// password waits for the app's code, and turning it off asks for one too.
// The walk is the phone: it reads the secret from the link and works the
// codes out as an app does (RFC 6238). Walked at a phone's width and a
// laptop's, and photographed.

/** What an app reads out of the `otpauth://` link: the secret's bytes. */
function secretOf(link: string): number[] {
  const encoded = new URL(link.replace("otpauth://", "https://")).searchParams.get("secret") ?? "";
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  let bits = 0;
  let count = 0;
  const out: number[] = [];
  for (const c of encoded) {
    bits = ((bits << 5) | alphabet.indexOf(c)) & 0xffff;
    count += 5;
    if (count >= 8) {
      count -= 8;
      out.push((bits >> count) & 0xff);
    }
  }
  return out;
}

/** The code an app shows for a step (RFC 6238, HMAC-SHA-1, six digits),
 *  worked out with the browser's own cryptography. */
async function codeAt(page: Page, secret: number[], step: number): Promise<string> {
  return page.evaluate(
    async ([secret, step]) => {
      const key = await crypto.subtle.importKey(
        "raw",
        new Uint8Array(secret),
        { name: "HMAC", hash: "SHA-1" },
        false,
        ["sign"],
      );
      const message = new DataView(new ArrayBuffer(8));
      message.setUint32(0, Math.floor(step / 2 ** 32));
      message.setUint32(4, step >>> 0);
      const mac = new Uint8Array(await crypto.subtle.sign("HMAC", key, message.buffer));
      const at = (mac[mac.length - 1] ?? 0) & 0x0f;
      const number =
        (((mac[at] ?? 0) & 0x7f) << 24) |
        ((mac[at + 1] ?? 0) << 16) |
        ((mac[at + 2] ?? 0) << 8) |
        (mac[at + 3] ?? 0);
      return String(number % 1_000_000).padStart(6, "0");
    },
    [secret, step] as const,
  );
}

/** The app's next code: a code is taken once, so each is a step on from the
 *  last, and one more than a step ahead of the clock waits for it. */
function anApp(page: Page, secret: number[]) {
  let last = -1;
  return async (): Promise<string> => {
    for (;;) {
      const now = Math.floor(Date.now() / 30_000);
      const step = Math.max(last + 1, now);
      if (step <= now + 1) {
        last = step;
        return codeAt(page, secret, step);
      }
      await new Promise((done) => setTimeout(done, (step - 1) * 30_000 - Date.now() + 250));
    }
  };
}

async function menu(page: Page, label: string): Promise<void> {
  await openEntry(page, label);
}

async function theFirstStep(page: Page, email: string, password: string): Promise<void> {
  const text = await labels(page);
  await page.getByLabel(text("auth.field.email")).fill(email);
  await page.getByLabel(text("auth.field.password")).fill(password);
  await press(page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }));
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a person turns a code from an app on, signs in with it, and turns it off (${name})`, async ({
    page,
  }) => {
    // Three codes, each a step on from the last: up to a minute of waiting.
    test.setTimeout(150_000);
    await page.setViewportSize({ width, height });
    const owner = await signIn(page);
    const text = await labels(page);

    // An accountant of the company, with a password of their own.
    const email = `step-${unique()}@example.com`;
    const password = "a long enough password for anyone";
    for (const [action, context] of [
      ["identity.invite", { email, name: "Ayse", role: "accountant" }],
      ["identity.set_password", { email, password }],
    ] as const) {
      const done = await page.request.post("/api/v1/action", {
        headers: { authorization: `Bearer ${owner}` },
        data: { surfaceId: "", action, context },
      });
      expect(done.ok(), `${action}: ${await done.text()}`).toBeTruthy();
    }
    await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
    await page.goto("/");
    await theFirstStep(page, email, password);

    // My account offers it.
    await menu(page, text("auth.nav.account"));
    await expect(page.getByText(text("auth.text.own_second_step_off"))).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`own-second-step-off-${name}.png`) });
    await press(page.getByRole("button", { name: text("auth.action.own_second_step_on"), exact: true }));

    // The QR code and its link; the walk scans it.
    const link = page.getByRole("link", { name: text("auth.action.open_in_app") });
    await expect(link).toBeVisible();
    await expect(page.getByRole("img", { name: text("auth.field.second_step_qr") })).toBeVisible();
    const app = anApp(page, secretOf((await link.getAttribute("href")) ?? ""));
    await page.screenshot({ path: test.info().outputPath(`own-second-step-setup-${name}.png`) });
    await page.getByLabel(text("auth.field.second_step_first_code")).fill(await app());
    await press(page.getByRole("button", { name: text("auth.action.own_second_step_keep"), exact: true }));
    await expect(page.getByText(text("auth.text.own_second_step_on"))).toBeVisible();
    await expect(
      page.getByRole("button", { name: text("auth.action.own_second_step_off"), exact: true }),
    ).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`own-second-step-on-${name}.png`) });

    // Signing in again: the password, then the app's code.
    await signOut(page, text);
    await theFirstStep(page, email, password);
    // A password manager that keeps the authenticator offers its code here.
    const code = page.getByLabel(text("auth.field.second_step_code"));
    await expect(code).toHaveAttribute("autocomplete", "one-time-code");
    await expect(code).toHaveAttribute("inputmode", "numeric");
    await code.fill(await app());
    await press(page.getByRole("button", { name: text("auth.action.second_step"), exact: true }));
    await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
      timeout: 15_000,
    });

    // Turning it off asks for a code, and asks first.
    await menu(page, text("auth.nav.account"));
    await press(page.getByRole("button", { name: text("auth.action.own_second_step_off"), exact: true }));
    await page.getByLabel(text("auth.field.second_step_code")).fill(await app());
    await press(page.getByRole("button", { name: text("auth.action.own_second_step_off"), exact: true }));
    await page
      .getByRole("alertdialog")
      .getByRole("button", { name: text("action.yes_go_ahead"), exact: true })
      .click();
    await expect(page.getByText(text("auth.text.own_second_step_off"))).toBeVisible();
  });
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`an owner resets a lost phone and cannot require the app before having their own (${name})`, async ({
    page,
  }) => {
    test.setTimeout(90_000);
    await page.setViewportSize({ width, height });
    const owner = await signIn(page);
    const text = await labels(page);
    const act = async (token: string, action: string, context: Record<string, unknown>) => {
      const answer = await page.request.post("/api/v1/action", {
        headers: { authorization: `Bearer ${token}` },
        data: { surfaceId: "", action, context },
      });
      expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
      return answer.json();
    };

    // Somebody who set an app up, by the API, as their phone would.
    const email = `phone-${unique()}@example.com`;
    const password = "a long enough password for anyone";
    await act(owner, "identity.invite", { email, name: `Lost phone ${unique()}`, role: "staff" });
    await act(owner, "identity.set_password", { email, password });
    const session = (await act("", "auth.sign_in", { email, password })).token as string;
    const setup = await act(session, "auth.second_step_setup", {});
    const app = anApp(page, secretOf(setup.link as string));
    await act(session, "auth.second_step_on", { appCode: await app() });

    // The owner finds them among the people, and resets their app.
    await menu(page, text("identity.nav.people"));
    await page.getByPlaceholder(text("list.search")).fill(email);
    await page.getByRole("cell", { name: email, exact: true }).click();
    const reset = page.getByRole("button", { name: text("identity.action.second_step_reset"), exact: true });
    await expect(await unfold(reset)).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`person-${name}.png`) });
    await reset.click();
    await page
      .getByRole("alertdialog")
      .getByRole("button", { name: text("action.yes_go_ahead"), exact: true })
      .click();
    await expect(page.getByRole("heading", { name: text("identity.title.people") }).first()).toBeVisible();
    // Their session is over, and they sign in with one step again.
    const ended = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${session}` },
      data: { surfaceId: "", action: "auth.second_step", context: {} },
    });
    expect(ended.status()).toBe(401);
    expect((await act("", "auth.sign_in", { email, password })).next).toBeUndefined();

    // Requiring it of everybody waits for the owner's own app.
    await press(page.getByRole("button", { name: text("identity.title.second_step"), exact: true }));
    await expect(page.getByText(text("identity.text.second_step"))).toBeVisible();
    const field = text("identity.field.second_step_required");
    await page.getByTitle(text("detail.correct").replace("{field}", field)).click();
    await page.getByRole("checkbox", { name: field }).check();
    await page.keyboard.press("Enter");
    await expect(page.getByText(text("identity.second_step_own_first"))).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`second-step-requirement-${name}.png`) });
  });
}
