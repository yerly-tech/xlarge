import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { doorOffers, frontDoor, labels, pickLanguage } from "./session";

// The self-hosted page: one page at three real paths, with the words of the
// site dictionary and no competitor name or comparison on it.

test.setTimeout(120_000);

const guide = readFileSync("../../../docs/self-host.md", "utf8");
const install = guide.match(/## 1\. Install\s+```sh\n([\s\S]*?)\n```/)?.[1];
if (!install) throw new Error("Missing install commands in docs/self-host.md");
const commands = install.split("\n").slice(1);
const starts = commands.filter((line) => line.startsWith("docker compose "));
const preparation = commands.filter((line) => !starts.includes(line)).join("\n");

function prepare(cwd: string) {
  const deploy = join(cwd, "deploy");
  mkdirSync(deploy, { recursive: true });
  writeFileSync(join(deploy, ".env.example"), readFileSync("../../../deploy/.env.example", "utf8"));
  // Run the preparation between cloning the repository and starting Compose.
  execFileSync("sh", ["-e"], { cwd, input: preparation });
  const read = (file: string) => readFileSync(join(deploy, file), "utf8");
  const root = read(".env").match(/^XLARGE_DB_PASSWORD=(.*)$/m)?.[1];
  const namespace = read("secrets/db_password").trim();
  expect(root).toMatch(/^[a-f0-9]{64}$/);
  expect(namespace).toMatch(/^[a-f0-9]{64}$/);
  expect(namespace).not.toBe(root);
  expect(read("secrets/namespace.surql")).toContain(`PASSWORD '${namespace}'`);
  expect(statSync(join(deploy, ".env")).mode & 0o777).toBe(0o600);
  expect(statSync(join(deploy, "secrets")).mode & 0o777).toBe(0o700);
  return { root, namespace };
}

test("a fresh install generates separate root and namespace passwords", async ({}, info) => {
  const deployment = readFileSync("../../../deploy/README.md", "utf8");
  expect(starts).toEqual(["docker compose -f deploy/docker-compose.yml up -d --build"]);
  const first = prepare(info.outputPath("first"));
  const second = prepare(info.outputPath("second"));
  const kept = info.outputPath("kept");
  prepare(kept);
  const envFile = join(kept, "deploy", ".env");
  const smtpFile = join(kept, "deploy", "secrets", "smtp_url");
  writeFileSync(envFile, readFileSync(envFile, "utf8") + "XLARGE_MAIL_FROM=ops@example.com\n");
  writeFileSync(smtpFile, "smtps://example.com:465\n");
  const envBefore = readFileSync(envFile, "utf8");
  const smtpBefore = readFileSync(smtpFile, "utf8");
  const passwordFile = join(kept, "deploy", "secrets", "db_password");
  const passwordBefore = readFileSync(passwordFile, "utf8");
  // An older install may have left it open to other users.
  execFileSync("sh", [], { cwd: kept, input: "chmod 644 deploy/.env" });
  execFileSync("sh", ["-e"], { cwd: kept, input: preparation });
  expect(readFileSync(envFile, "utf8")).toBe(envBefore);
  expect(readFileSync(smtpFile, "utf8")).toBe(smtpBefore);
  expect(readFileSync(passwordFile, "utf8")).toBe(passwordBefore);
  expect(statSync(envFile).mode & 0o777).toBe(0o600);
  expect(first.root).not.toBe(second.root);
  expect(first.namespace).not.toBe(second.namespace);
  expect(deployment).toContain(commands.join("\n"));
});

const PATHS = [
  ["tr", "/kendi-sunucunda"],
  ["en", "/self-hosted"],
  ["de", "/selbst-hosten"],
] as const;

// Names a competitor might be called by, and the shapes a comparison takes.
// turkish-on-purpose: a competitor name that must not appear on the page.
const FORBIDDEN = [
  /\bOd+oo\b/i,
  /\bERPNext\b/i,
  /\bDolibarr\b/i,
  /\bSAP\b/i,
  /\bNetSuite\b/i,
  /\bZoho\b/i,
  /\bQuickBooks\b/i,
  /\bLogo\b/i,
  /\bMikro\b/i,
  /\bNetsis\b/i,
  /\bParaşüt\b/i,
  /\balternativ\w*/i,
  /\balternatif\w*/i,
];

async function dictionary(page: Page, language: string): Promise<(code: string) => string> {
  const response = await page.request.get(`/api/v1/i18n/${language}`);
  const words = (await response.json()) as Record<string, string>;
  return (code) => {
    const text = words[code];
    if (text === undefined) throw new Error(`${language} has no text for ${code}`);
    return text;
  };
}

test("the self-hosted page opens at its three paths with its heading and no competitor name", async ({ page }) => {
  const offers = await doorOffers(page);
  const turkish = await labels(page);
  await page.route("**/api/v1/demo", (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: frontDoor(offers) });
    return route.fulfill({ status: 400, json: { code: "demo.not_here" } });
  });
  let settings = turkish("shell.settings");
  for (const [language, path] of PATHS) {
    await page.goto(path);
    expect(new URL(page.url()).pathname).toBe(path);
    expect(new URL(page.url()).hash).toBe("");
    const words = language === "tr" ? turkish : await dictionary(page, language);
    if (language !== "tr") {
      await pickLanguage(page, language, settings);
      settings = words("shell.settings");
    }
    await expect(
      page.getByRole("heading", { level: 1, name: words("site.self_hosted.title"), exact: true }),
    ).toBeVisible();
    await expect(page.getByRole("link", { name: words("site.self_hosted.support.contact") }).first()).toBeVisible();
    const body = await page.locator("body").innerText();
    for (const pattern of FORBIDDEN) {
      expect(body, `${path} has ${pattern}`).not.toMatch(pattern);
    }
    expect(body).toContain(words("site.self_hosted.licence.title"));
    expect(body).toContain("LICENSE");
    expect(await page.locator("#install pre code").first().textContent()).toBe(install);
  }
});
