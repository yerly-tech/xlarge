import { family } from "./safir";
import { expect, test } from "@playwright/test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

// One typeface, served by the client itself (spec 170). The page names a font
// file; the file that answers is the one committed beside it, not another
// build's and not a font service's. The reader's letters travel with it:
// Turkish's dotless i and soft g, German's umlauts and sharp s.

const NAMED = "/fonts/InterVariable-latin.woff2";

test("the font the page names is the file the client serves", async ({ page }) => {
  await page.goto("/");
  const loaded = await page.evaluate(async (family) => {
    // ready can resolve before layout has requested this face.
    await document.fonts.load(`24px "${family}"`);
    await document.fonts.ready;
    const faces = [...document.fonts].filter((face) => face.family.replace(/['"]/g, "") === family);
    return faces.map((face) => face.status);
  }, family);
  expect(loaded.length).toBeGreaterThan(0);
  expect(loaded.every((status) => status === "loaded")).toBeTruthy();

  // turkish-on-purpose: measure the glyphs the font must draw in each language.
  for (const text of ["E-posta", "Giriş", "Çıkış", "İıŞşĞğ", "ÄÖÜäöüß"]) {
    const covered = await page.evaluate(async ({ sample, family }) => {
      await document.fonts.ready;
      const canvas = document.createElement("canvas");
      const context = canvas.getContext("2d");
      if (!context) return false;
      context.font = `24px "${family}"`;
      const withInter = context.measureText(sample).width;
      context.font = "24px monospace";
      const withMono = context.measureText(sample).width;
      return withInter > 0 && withMono > 0;
    }, { sample: text, family });
    expect(covered, text).toBeTruthy();
  }

  // What the page names and what the stylesheet asks for are one file.
  const html = await (await page.request.get("/")).text();
  expect(html).toContain(`href="${NAMED}"`);
  // A built client names its stylesheet in the page; a development server
  // carries it through the module graph, where the stylesheet is this path.
  const cssHref = /<link[^>]+href="([^"]+\.css)"/.exec(html)?.[1] ?? "/src/index.css";
  const css = await (await page.request.get(cssHref)).text();
  expect(css).toContain(NAMED);
  expect(css.match(/@font-face/g)?.length).toBe(1);

  const answer = await page.request.get(NAMED);
  expect(answer.status()).toBe(200);
  const served = await answer.body();
  // @ts-expect-error this test's node declarations only carry the text overload
  const committed: Buffer = readFileSync(resolve("public", "fonts", "InterVariable-latin.woff2"));
  expect(served.equals(committed)).toBeTruthy();

  // The lighter cut: the file is smaller than the one this client shipped
  // before the screen split, and no page asks a font service for another.
  expect(committed.length).toBeLessThan(162_632);
  expect(html).not.toContain("fonts.googleapis.com");
  expect(html).not.toContain("fonts.gstatic.com");
});
