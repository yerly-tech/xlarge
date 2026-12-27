import { readFileSync } from "node:fs";
import { expect, test, type BrowserContext, type Page } from "@playwright/test";
import {
  DEVELOPER_EMAIL,
  DEVELOPER_PASSWORD,
  labels,
  press,
  revealEntry,
  showFullMenu,
  signOut as leave,
  unfold,
  unique,
} from "./session";

type Words = (code: string) => string;

async function dictionary(page: Page, language: string): Promise<Words> {
  if (language === "tr") return labels(page);
  const response = await page.request.get(`/api/v1/i18n/${language}`);
  const words: Record<string, string> = await response.json();
  return (code) => {
    const word = words[code];
    if (word === undefined) throw new Error(`the ${language} dictionary has no text for ${code}`);
    return word;
  };
}

async function useLanguage(page: Page, language: string): Promise<Words> {
  await page.evaluate((chosen) => window.localStorage.setItem("xlarge.language", chosen), language);
  await page.reload();
  return dictionary(page, language);
}

async function signInAs(page: Page, email: string, password: string, language = "tr"): Promise<void> {
  // Each caller has reached the sign-in form through a reload, sign-out or reset.
  const text = await dictionary(page, language);
  await page.getByLabel(text("auth.field.email")).fill(email);
  await page.getByLabel(text("auth.field.password")).fill(password);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 20_000,
  });
  await expect(page.getByLabel(text("auth.field.email"))).toHaveCount(0);
  await showFullMenu(page, text);
}

async function signOut(page: Page, text: Words): Promise<void> {
  // Sign-out reloads the document. A sign-in form still visible while
  // the previous home screen loads belongs to the outgoing document.
  const reloaded = page.waitForEvent("load");
  await leave(page, text);
  await reloaded;
  await expect(page.getByRole("button", { name: text("auth.action.passkey_sign_in"), exact: true })).toBeVisible();
}

/** Open a menu entry in whatever language this person reads. */
async function openEntryAs(page: Page, label: string): Promise<void> {
  const entry = page.getByRole("button", { name: label, exact: true });
  // The shell appears before its landing screen selects a menu group.
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await revealEntry(page, entry, label);
  await entry.click();
}

async function openPasskeys(page: Page, text: Words): Promise<void> {
  const add = page.getByRole("button", { name: text("auth.action.passkey_add"), exact: true });
  if ((await add.count()) === 0) {
    await openEntryAs(page, text("auth.nav.account"));
    await expect(page.getByRole("heading", { level: 1, name: text("auth.title.account"), exact: true })).toBeVisible();
    await press(page.getByRole("button", { name: text("auth.title.passkeys"), exact: true }));
  }
  await expect(page.getByRole("heading", { level: 1, name: text("auth.title.passkeys"), exact: true })).toBeVisible();
  await expect(add).toBeVisible();
}

async function addPasskey(page: Page, text: Words, name: string): Promise<void> {
  await openPasskeys(page, text);
  await press(page.getByRole("button", { name: text("auth.action.passkey_add"), exact: true }));
  const dialog = page.getByRole("dialog", { name: text("auth.action.passkey_add"), exact: true });
  await dialog.getByLabel(text("auth.field.passkey_name")).fill(name);
  await dialog.getByRole("button", { name: text("auth.action.passkey_add"), exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("cell", { name, exact: true })).toBeVisible({ timeout: 20_000 });
}

async function openAdminPasskeys(page: Page, text: Words, email: string): Promise<void> {
  await openEntryAs(page, text("identity.nav.people"));
  await page.getByPlaceholder(text("list.search")).fill(email);
  await page.getByRole("cell", { name: email, exact: true }).click();
  const opened = page.waitForResponse(
    (response) =>
      response.request().method() === "POST" &&
      (response.request().postData() ?? "").includes("identity.person-passkeys"),
  );
  // This account has no second step to reset, so Passkeys is the
  // first action. The list's More toggle disappears as the record opens.
  await page.getByRole("button", { name: text("auth.title.passkeys"), exact: true }).click();
  const response = await opened;
  expect(response.ok(), `${response.status()} ${await response.text()}`).toBeTruthy();
}

async function passkeySignIn(page: Page, text: Words): Promise<void> {
  await page.getByRole("button", { name: text("auth.action.passkey_sign_in"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 20_000,
  });
  await expect(page.getByLabel(text("auth.field.email"))).toHaveCount(0);
}

async function revoke(page: Page, text: Words, name: string): Promise<void> {
  await press(page.getByRole("button", { name: text("auth.action.passkey_revoke"), exact: true }));
  const dialog = page.getByRole("dialog", { name: text("auth.action.passkey_revoke"), exact: true });
  await dialog.getByLabel(text("auth.field.passkey"), { exact: true }).selectOption({ label: name });
  await dialog.getByRole("button", { name: text("auth.action.passkey_revoke"), exact: true }).click();
  await page
    .getByRole("alertdialog")
    .getByRole("button", { name: text("action.yes_go_ahead"), exact: true })
    .click();
}

async function addAuthenticator(context: BrowserContext, page: Page, transport: "internal" | "usb" = "internal") {
  const cdp = await context.newCDPSession(page);
  await cdp.send("WebAuthn.enable");
  const { authenticatorId } = await cdp.send("WebAuthn.addVirtualAuthenticator", {
    options: {
      protocol: "ctap2",
      transport,
      hasResidentKey: true,
      hasUserVerification: true,
      isUserVerified: true,
      automaticPresenceSimulation: true,
    },
  });
  return { cdp, authenticatorId };
}

async function checkSignInWords(page: Page, text: Words): Promise<void> {
  await expect(page.getByRole("button", { name: text("auth.action.passkey_sign_in"), exact: true })).toBeVisible();
  await expect(page.getByLabel(text("auth.field.email"))).toBeVisible();
  await expect(page.getByLabel(text("auth.field.password"))).toBeVisible();
  await expect(page.getByRole("button", { name: text("auth.action.have_a_code"), exact: true })).toBeVisible();
}

async function checkAccountWords(page: Page, text: Words): Promise<void> {
  await expect(page.getByRole("heading", { name: text("auth.title.passkeys"), exact: true }).first()).toBeVisible();
  await expect(page.getByText(text("auth.text.passkeys"), { exact: true })).toBeVisible();
  await expect(await unfold(page.getByRole("button", { name: text("auth.action.passkey_add"), exact: true }))).toBeVisible();
  await expect(await unfold(page.getByRole("button", { name: text("auth.action.passkey_rename"), exact: true }))).toBeVisible();
  await expect(await unfold(page.getByRole("button", { name: text("auth.action.passkey_revoke"), exact: true }))).toBeVisible();
  await expect(page.getByRole("columnheader", { name: text("auth.field.passkey_created"), exact: true })).toBeVisible();
  await expect(page.getByRole("columnheader", { name: text("auth.field.last_used"), exact: true })).toBeVisible();
}

async function checkAdminWords(page: Page, text: Words): Promise<void> {
  await expect(
    page.getByRole("heading", { name: text("identity.title.person_passkeys"), exact: true }).first(),
  ).toBeVisible();
  await expect(page.getByText(text("identity.text.person_passkeys"), { exact: true })).toBeVisible();
  await expect(await unfold(page.getByRole("button", { name: text("auth.action.passkey_revoke"), exact: true }))).toBeVisible();
}

async function checkRecoveryWords(page: Page, text: Words): Promise<void> {
  await expect(page.getByRole("heading", { name: text("auth.title.reset_password"), exact: true }).first()).toBeVisible();
  await expect(page.getByLabel(text("auth.field.email"))).toBeVisible();
  await expect(page.getByLabel(text("auth.field.reset_token"))).toBeVisible();
  await expect(page.getByLabel(text("auth.field.new_password"))).toBeVisible();
  await expect(page.getByRole("button", { name: text("auth.action.send_reset"), exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: text("auth.action.set_new_password"), exact: true })).toBeVisible();
}

async function recoveryToken(): Promise<string> {
  let token = "";
  await expect
    .poll(() => {
      const log = readFileSync("../../../target/tmp/passkey-server.log", "utf8").replace(
        /\u001b\[[0-?]*[ -/]*[@-~]/g,
        "",
      );
      const matches = [...log.matchAll(/token="([a-f0-9]{64})"/g)];
      token = matches.at(-1)?.[1] ?? "";
      return token !== "";
    })
    .toBe(true);
  return token;
}

for (const [width, height, size] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`passkeys register, sign in, revoke and recover (${size})`, async ({ page, context }) => {
    // Five sign-ins and four sign-outs, each sign-out now through the
    // person's menu (spec 213, 1C): more than the default thirty seconds.
    test.setTimeout(180_000);
    await page.setViewportSize({ width, height });
    const firstAuthenticator = await addAuthenticator(context, page);
    const ownerAnswer = await page.request.post("/api/v1/action", {
      data: {
        surfaceId: "",
        action: "auth.sign_in",
        context: { email: DEVELOPER_EMAIL, password: DEVELOPER_PASSWORD },
      },
    });
    expect(ownerAnswer.ok()).toBeTruthy();
    const owner = (await ownerAnswer.json()).token as string;
    const email = `passkey-${size}-${unique()}@example.com`;
    const password = "a first password for the passkey walk";
    for (const [action, values] of [
      ["identity.invite", { email, name: `Passkey ${size}`, role: "staff" }],
      ["identity.set_password", { email, password }],
    ] as const) {
      const answer = await page.request.post("/api/v1/action", {
        headers: { authorization: `Bearer ${owner}` },
        data: { surfaceId: "", action, context: values },
      });
      expect(answer.ok(), action).toBeTruthy();
    }

    await page.goto("/");
    for (const language of ["tr", "en", "de"]) {
      const text = await useLanguage(page, language);
      await checkSignInWords(page, text);
    }
    let text = await useLanguage(page, "tr");
    await signInAs(page, email, password);
    await addPasskey(page, text, "Phone key");
    await page.screenshot({ path: test.info().outputPath(`passkey-registration-${size}.png`), fullPage: true });

    await signOut(page, text);
    await page.screenshot({ path: test.info().outputPath(`passkey-sign-in-${size}.png`), fullPage: true });
    await passkeySignIn(page, text);
    await signOut(page, text);

    await signInAs(page, email, password);
    const secondAuthenticator = await addAuthenticator(context, page, "usb");
    await addPasskey(page, text, "Laptop key");
    for (const language of ["en", "de", "tr"]) {
      text = await useLanguage(page, language);
      await openPasskeys(page, text);
      await checkAccountWords(page, text);
      await expect(page.getByRole("cell", { name: "Phone key", exact: true })).toBeVisible();
      await expect(page.getByRole("cell", { name: "Laptop key", exact: true })).toBeVisible();
    }
    await page.screenshot({ path: test.info().outputPath(`passkey-account-${size}.png`), fullPage: true });

    await firstAuthenticator.cdp.send("WebAuthn.removeVirtualAuthenticator", {
      authenticatorId: firstAuthenticator.authenticatorId,
    });
    await signOut(page, text);
    await passkeySignIn(page, text);
    await openPasskeys(page, text);
    await press(page.getByRole("button", { name: text("auth.action.passkey_rename"), exact: true }));
    const rename = page.getByRole("dialog", { name: text("auth.action.passkey_rename"), exact: true });
    await rename.getByLabel(text("auth.field.passkey"), { exact: true }).selectOption({ label: "Laptop key" });
    await rename.getByLabel(text("auth.field.passkey_new_name")).fill("Work laptop");
    await rename.getByRole("button", { name: text("auth.action.passkey_rename"), exact: true }).click();
    await expect(page.getByRole("cell", { name: "Work laptop", exact: true })).toBeVisible();
    await revoke(page, text, "Phone key");
    await expect(page.getByRole("cell", { name: "Phone key", exact: true })).toHaveCount(0);
    await expect(page.getByRole("cell", { name: "Work laptop", exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible();

    await signOut(page, text);
    await signInAs(page, DEVELOPER_EMAIL, DEVELOPER_PASSWORD);
    await openAdminPasskeys(page, text, email);
    for (const language of ["en", "de", "tr"]) {
      text = await useLanguage(page, language);
      await openAdminPasskeys(page, text, email);
      await checkAdminWords(page, text);
      await expect(page.getByRole("cell", { name: "Work laptop", exact: true })).toBeVisible();
    }
    await page.screenshot({ path: test.info().outputPath(`passkey-admin-${size}.png`), fullPage: true });
    await revoke(page, text, "Work laptop");
    await expect(page.getByText(text("auth.text.no_passkeys"), { exact: true })).toBeVisible();

    await signOut(page, text);
    for (const language of ["en", "de", "tr"]) {
      text = await useLanguage(page, language);
      await page.getByRole("button", { name: text("auth.action.forgot_password"), exact: true }).click();
      await checkRecoveryWords(page, text);
    }
    await page.screenshot({ path: test.info().outputPath(`passkey-recovery-${size}.png`), fullPage: true });
    await page.getByLabel(text("auth.field.email")).fill(email);
    await page.getByRole("button", { name: text("auth.action.send_reset"), exact: true }).click();
    await expect(page.getByRole("status").filter({ hasText: text("auth.reset_sent") })).toBeVisible();
    const token = await recoveryToken();
    const recoveredPassword = "a recovered password for the passkey walk";
    await page.getByLabel(text("auth.field.reset_token")).fill(token);
    await page.getByLabel(text("auth.field.new_password")).fill(recoveredPassword);
    const reset = page.waitForResponse(
      (response) =>
        response.request().method() === "POST" &&
        (response.request().postData() ?? "").includes("auth.reset_password"),
    );
    await page.getByRole("button", { name: text("auth.action.set_new_password"), exact: true }).click();
    expect((await reset).ok()).toBeTruthy();
    await expect(page.getByLabel(text("auth.field.password"))).toBeVisible();
    await signInAs(page, email, recoveredPassword);
    await addPasskey(page, text, "Replacement key");
    await signOut(page, text);
    await passkeySignIn(page, text);
    await openPasskeys(page, text);
    await expect(page.getByRole("cell", { name: "Replacement key", exact: true })).toBeVisible();
    await expect(page.getByRole("cell", { name: "Work laptop", exact: true })).toHaveCount(0);
    await secondAuthenticator.cdp.send("WebAuthn.removeVirtualAuthenticator", {
      authenticatorId: secondAuthenticator.authenticatorId,
    });
  });

  test(`an unsupported browser keeps password and code sign-in (${size})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await page.addInitScript(() => {
      Object.defineProperty(window, "PublicKeyCredential", { value: undefined });
      Object.defineProperty(navigator, "credentials", { value: undefined });
    });
    await page.goto("/");
    const text = await labels(page);
    await page.getByRole("button", { name: text("auth.action.passkey_sign_in"), exact: true }).click();
    await expect(page.getByText(text("passkey.unsupported"), { exact: true })).toBeVisible();
    await page.getByRole("button", { name: text("auth.action.have_a_code"), exact: true }).click();
    await expect(page.getByLabel(text("auth.field.code"), { exact: true })).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`passkey-fallback-${size}.png`), fullPage: true });
    await page.getByRole("button", { name: text("auth.action.use_password"), exact: true }).click();
    await expect(page.getByLabel(text("auth.field.password"))).toBeVisible();
    await page.getByLabel(text("auth.field.email")).fill(DEVELOPER_EMAIL);
    await page.getByLabel(text("auth.field.password")).fill(DEVELOPER_PASSWORD);
    await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
    await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
      timeout: 20_000,
    });
  });
}
