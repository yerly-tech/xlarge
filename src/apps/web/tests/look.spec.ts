import { compactControl, compactRow, control, family, listRow, pixels, shared, units, web } from "./safir";
import { expect, test, type Page } from "@playwright/test";
import { chooseTheme, labels, openEntry, revealEntry, signIn, unique } from "./session";

// The look of the product (spec 007), where it is behaviour rather than a
// picture: what the page asks for, the switch that turns it dark, a menu that
// folds and keeps favourites, where a person is, a dialog that goes away, and
// the workspace's own logo. The pictures themselves are `just screenshots`.

test("the checked-in Safir styles match the design tokens", async () => {
  await import(new URL("../safir.mjs", import.meta.url).href);
});

test("the product asks nothing of any other host, and draws in Inter", async ({ page }) => {
  const own = new URL(String(test.info().project.use.baseURL)).host;
  const elsewhere: string[] = [];
  page.on("request", (request) => {
    const url = new URL(request.url());
    if (url.protocol.startsWith("http") && url.host !== own) elsewhere.push(request.url());
  });
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("stock.nav.on_hand"));
  await expect(page.getByRole("heading", { name: text("stock.title.on_hand") })).toBeVisible();

  // A font service would know who opened the product and when.
  expect(elsewhere, "the page asked another host").toEqual([]);
  const inter = await page.evaluate(async (family) => {
    await document.fonts.ready;
    return [...document.fonts].some(
      (face) => face.family.replace(/"/g, "") === family && face.status === "loaded",
    );
  }, family);
  expect(inter, "the page draws in the Inter the client serves").toBe(true);
});

// Decided 2026-10-11: the product's own logo, light and dark,
// wherever the product is named; both are in the tab's `favicon.svg`, and an
// image follows the page's colour scheme.
test("the door shows the product's logo, light and dark", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/");
  const text = await labels(page);
  await expect(page.getByLabel(text("auth.field.email"))).toBeVisible();
  const logo = page.locator('img[src="/favicon.svg"]').first();
  await expect(logo).toBeVisible();
  expect(await logo.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBeGreaterThan(0);
  // No letters standing in for it.
  await expect(page.getByText(text("shell.product_mark"), { exact: true })).toHaveCount(0);
  await page.screenshot({ path: test.info().outputPath("door-light.png") });
  await page.emulateMedia({ colorScheme: "dark" });
  await expect(page.locator("html")).toHaveClass(/dark/);
  await page.screenshot({ path: test.info().outputPath("door-dark.png") });
});

// Yerly's axe-core scan of the panel (its spec 035, WCAG 2.2 AA) found the
// greys and a badge's green under 4.5:1. Every colour text is written in is
// measured here on what it is written on, light and dark: the page, a card, a
// field, its own tint, and the primary and danger buttons' words.
test("every colour text is written in reads at 4.5:1 on what it is written on", async ({ page }) => {
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto("/");
    if (scheme === "dark") await expect(page.locator("html")).toHaveClass(/dark/);
    else await expect(page.locator("html")).not.toHaveClass(/dark/);
    const short = await page.evaluate(() => {
      const style = getComputedStyle(document.documentElement);
      const colour = (name: string) => style.getPropertyValue(`--color-xl-${name}`).trim();
      // Read by the browser, not by hand: the release build writes `#fff` and
      // names where the source wrote six digits, and a hand-read `#fff` was
      // NaN, a failure about the build and not about the colour.
      const probe = document.createElement("span");
      document.body.append(probe);
      const luminance = (written: string) => {
        probe.style.color = "";
        probe.style.color = written;
        const [r, g, b] = (getComputedStyle(probe).color.match(/[\d.]+/g) ?? []).slice(0, 3).map((c) => Number(c) / 255);
        const linear = (c: number) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
        return 0.2126 * linear(r!) + 0.7152 * linear(g!) + 0.0722 * linear(b!);
      };
      const ratio = (text: string, ground: string) => {
        const [a, b] = [luminance(colour(text)), luminance(colour(ground))];
        return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
      };
      const pairs: [string, string][] = [
        ["on-blue", "blue"],
        ["on-blue", "danger"],
        ["on-primary", "primary"],
        ["on-primary", "primary-over"],
        ["blue-deep", "blue-tint"],
      ];
      // A dialog or a popover is drawn on the overlay surface (spec 213).
      for (const text of ["navy", "text", "muted", "faint", "blue", "success", "warning", "danger", "info"]) {
        for (const ground of ["bg", "card", "field", "overlay"]) pairs.push([text, ground]);
      }
      // The menu's rail and its active place (spec 213).
      for (const text of ["rail-text", "rail-muted"]) {
        for (const ground of ["rail", "rail-active"]) pairs.push([text, ground]);
      }
      for (const tone of ["blue", "success", "warning", "danger", "info", "purple", "teal", "rose", "indigo"]) {
        pairs.push([tone, `${tone}-tint`]);
      }
      for (const tone of ["success", "warning", "danger", "info", "neutral"]) {
        pairs.push([`badge-${tone}`, `badge-${tone}-tint`]);
      }
      return pairs
        .map(([text, ground]) => `${text} on ${ground}: ${ratio(text, ground).toFixed(2)}`)
        .filter((said) => !(Number(said.split(": ")[1]) >= 4.5));
    });
    expect(short, `${scheme}: text under 4.5:1`).toEqual([]);
  }
});

/** The tokens as the browser resolves them, each as red, green and blue from 0 to 1. */
async function resolved(page: Page, names: string[]): Promise<Record<string, [number, number, number]>> {
  return page.evaluate((names) => {
    const style = getComputedStyle(document.documentElement);
    const probe = document.createElement("span");
    document.body.append(probe);
    const out: Record<string, [number, number, number]> = {};
    for (const name of names) {
      probe.style.color = "";
      probe.style.color = style.getPropertyValue(`--color-xl-${name}`).trim();
      const [r, g, b] = (getComputedStyle(probe).color.match(/[\d.]+/g) ?? []).slice(0, 3).map((c) => Number(c) / 255);
      out[name] = [r!, g!, b!];
    }
    probe.remove();
    return out;
  }, names);
}

const linear = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
const luminanceOf = ([r, g, b]: [number, number, number]) =>
  0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
const contrast = (a: [number, number, number], b: [number, number, number]) => {
  const [x, y] = [luminanceOf(a), luminanceOf(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
};

// Protanopia and deuteranopia at full severity (Machado, Oliveira and
// Fernandes 2009), on linear RGB.
const MACHADO = {
  protan: [
    [0.152286, 1.052583, -0.204868],
    [0.114503, 0.786281, 0.099216],
    [-0.003882, -0.048116, 1.051998],
  ],
  deutan: [
    [0.367322, 0.860646, -0.227968],
    [0.280085, 0.672501, 0.047413],
    [-0.01182, 0.04294, 0.968881],
  ],
} as const;

/** OKLab of a linear RGB colour. */
function oklab([r, g, b]: number[]): [number, number, number] {
  const l = Math.cbrt(0.4122214708 * r! + 0.5363325363 * g! + 0.0514459929 * b!);
  const m = Math.cbrt(0.2119034982 * r! + 0.6806995451 * g! + 0.1073969566 * b!);
  const s = Math.cbrt(0.0883024619 * r! + 0.2817188376 * g! + 0.6299787005 * b!);
  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ];
}

/** How far apart two colours look, as OKLab distance times 100, for full
 *  colour vision or under one colour blindness. */
function apart(a: [number, number, number], b: [number, number, number], kind?: keyof typeof MACHADO): number {
  const seen = (colour: [number, number, number]) => {
    const flat = colour.map(linear);
    if (!kind) return oklab(flat);
    return oklab(MACHADO[kind].map((row) => Math.max(0, Math.min(1, row[0] * flat[0]! + row[1] * flat[1]! + row[2] * flat[2]!))));
  };
  const [x, y] = [seen(a), seen(b)];
  return 100 * Math.hypot(x[0] - y[0], x[1] - y[1], x[2] - y[2]);
}

// The tokens of spec 213 (1A) that are not words: the focus ring, the chart
// series, and the sizes the density sets. Measured from what the browser
// resolves, in both themes.
test("the focus ring and the chart series read on every surface, light and dark", async ({ page }) => {
  const surfaces = ["bg", "card", "field", "overlay", "blue-tint", "rail", "rail-active"];
  const series = [1, 2, 3, 4, 5, 6, 7].map((at) => `series-${at}`);
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto("/");
    if (scheme === "dark") await expect(page.locator("html")).toHaveClass(/dark/);
    else await expect(page.locator("html")).not.toHaveClass(/dark/);
    const colour = await resolved(page, ["focus", "rail-focus", "edge", ...surfaces, ...series]);
    for (const [name, value] of Object.entries(colour)) {
      expect(value.every(Number.isFinite), `${scheme}: --color-xl-${name} is a colour`).toBe(true);
    }

    // A ring sits outside its control, on the surface: 3:1 (WCAG 2.2 1.4.11).
    const ring = surfaces
      .map((ground) => {
        const focus = ground.startsWith("rail") ? "rail-focus" : "focus";
        return [ground, contrast(colour[focus]!, colour[ground]!)] as const;
      })
      .filter(([, ratio]) => !(ratio >= 3))
      .map(([ground, ratio]) => `focus on ${ground}: ${ratio.toFixed(2)}`);
    expect(ring, `${scheme}: the focus ring under 3:1`).toEqual([]);

    expect(contrast(colour.edge!, colour.field!), "a field's edge").toBeGreaterThanOrEqual(3);

    // A chart's marks, 3:1 on the card it is drawn on and on the page.
    const marks = series
      .flatMap((name) => ["card", "bg"].map((ground) => [name, ground, contrast(colour[name]!, colour[ground]!)] as const))
      .filter(([, , ratio]) => !(ratio >= 3))
      .map(([name, ground, ratio]) => `${name} on ${ground}: ${ratio.toFixed(2)}`);
    expect(marks, `${scheme}: a series under 3:1`).toEqual([]);

    // Neighbours in the order a chart takes them stay apart: 8 under
    // protanopia and deuteranopia, 15 for full colour vision.
    const close: string[] = [];
    for (let at = 1; at < series.length; at += 1) {
      const [a, b] = [colour[series[at - 1]!]!, colour[series[at]!]!];
      for (const [kind, floor] of [["protan", 8], ["deutan", 8], [undefined, 15]] as const) {
        const distance = apart(a, b, kind);
        if (!(distance >= floor)) close.push(`${series[at - 1]} and ${series[at]} ${kind ?? "normal"}: ${distance.toFixed(1)}`);
      }
    }
    expect(close, `${scheme}: series told apart`).toEqual([]);
  }
});

test("keyboard focus uses the rail and field rings in both themes", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page);
  const place = page.locator("#xl-menu-rail button").first();
  const search = page.locator(".xl-menu-search");
  await expect(place).toBeVisible();
  await page.keyboard.press("Tab");
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await expect(page.locator("html")).toHaveCSS("color-scheme", scheme);
    const colours = await resolved(page, ["rail-focus", "focus"]);
    for (const [target, frame, token] of [
      [place, place, "rail-focus"],
      [search.getByRole("searchbox"), search, "focus"],
    ] as const) {
      await target.focus();
      await expect(target).toBeFocused();
      await expect(frame).toHaveCSS("outline-width", web.density["focus-width"]);
      const rgb = colours[token]!.map((channel) => Math.round(channel * 255));
      await expect(frame).toHaveCSS("outline-color", `rgb(${rgb.join(", ")})`);
    }
  }
});

test("the density sets a row, a control and a table's text, and the type scale is whole", async ({ page }) => {
  await page.goto("/");
  const measure = () =>
    page.evaluate(() => {
      const box = document.createElement("div");
      box.style.cssText = "position:absolute;height:var(--xl-row);width:var(--xl-control);font-size:var(--xl-table-text);line-height:var(--xl-table-leading)";
      document.body.append(box);
      const style = getComputedStyle(box);
      const sizes = { row: box.offsetHeight, control: box.offsetWidth, text: style.fontSize, leading: style.lineHeight };
      box.remove();
      return sizes;
    });
  expect(await measure(), "comfortable").toEqual({
    row: listRow, control, text: `${pixels(shared.body)}px`, leading: `${pixels(web.leading[14])}px`,
  });
  await page.evaluate(() => document.documentElement.classList.add("compact"));
  expect(await measure(), "compact").toEqual({
    row: compactRow, control: compactControl, text: `${pixels(shared.small)}px`, leading: `${pixels(web.leading[13])}px`,
  });

  const sizes = {
    12: shared.caption, 13: shared.small, 14: shared.body, 15: web.type[15], 16: shared.label,
    20: web.type[20], 24: web.type[24], 30: shared.headline,
  };
  const scale = await page.evaluate((names) => {
    const style = getComputedStyle(document.documentElement);
    return names.map((name) => ({
      name,
      size: style.getPropertyValue(`--text-xl-${name}`).trim(),
      leading: style.getPropertyValue(`--text-xl-${name}--line-height`).trim(),
    }));
  }, Object.keys(sizes));
  for (const { name, size, leading } of scale) {
    const key = Number(name) as keyof typeof sizes;
    expect(size.endsWith("rem") && Number.parseFloat(size) * units.rem, name).toBe(pixels(sizes[key]));
    expect(pixels(leading)).toBe(pixels(web.leading[key]));
    expect(pixels(leading)).toBeGreaterThan(pixels(size));
  }
});

// The same scan: a list wider than the screen scrolls sideways, and a keyboard
// could not reach it to scroll. While it is wider, its box takes the focus
// and has a name; at a laptop's width it is not one more stop for Tab. Under
// 640 px a list is cards and never wider (spec 213, 2A), so this is a
// tablet's width, where the table keeps its own.
test("a list wider than the screen can be scrolled from the keyboard", async ({ page }) => {
  await page.setViewportSize({ width: 700, height: 844 });
  await signIn(page);
  const text = await labels(page);
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible();
  const entry = page.getByRole("button", { name: text("stock.nav.on_hand") });
  // A phone's drawer, or at a desk its group's panel (spec 213).
  if (!(await entry.isVisible())) await revealEntry(page, entry);
  await entry.click();
  await expect(page.getByRole("heading", { name: text("stock.title.on_hand") })).toBeVisible();
  const box = page.locator("div.overflow-x-auto").filter({ has: page.locator("table") }).first();
  await expect(box).toHaveAttribute("tabindex", "0");
  await expect(box).toHaveAttribute("role", "region");
  expect(await box.getAttribute("aria-label")).toBeTruthy();
  await box.focus();
  await page.keyboard.press("ArrowRight");
  await expect.poll(() => box.evaluate((element) => element.scrollLeft)).toBeGreaterThan(0);

  await page.setViewportSize({ width: 1280, height: 800 });
  await expect(box).not.toHaveAttribute("tabindex");
  await expect(box).not.toHaveAttribute("role");
});

test("the theme is the computer's, light or dark, chosen in Settings and kept", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "light" });
  await signIn(page);
  const text = await labels(page);
  const page_ = page.locator("html");
  const choose = (name: string) => chooseTheme(page, text("shell.settings"), text(`shell.theme.${name}`));

  // Following a computer that is light.
  await expect(page_).not.toHaveClass(/dark/);
  await choose("light");
  await expect(page_).not.toHaveClass(/dark/);
  await choose("dark");
  await expect(page_).toHaveClass(/dark/);

  // Kept, and dark before the client has run: the page is not drawn light
  // first and then turned.
  await page.reload({ waitUntil: "domcontentloaded" });
  expect(await page.evaluate(() => document.documentElement.classList.contains("dark"))).toBe(true);

  await choose("system"); // the computer's again
  await expect(page_).not.toHaveClass(/dark/);
  // And following it means following it when it changes.
  await page.emulateMedia({ colorScheme: "dark" });
  await expect(page_).toHaveClass(/dark/);
});

test("the menu is in the old panel's groups, folds, and keeps favourites", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  const menu = page.getByRole("navigation", { name: text("shell.menu") });
  const rail = page.getByRole("toolbar", { name: text("shell.menu_groups") });

  // The groups this workspace has, in the old panel's order, as places on the
  // rail (spec 213).
  const groups = await rail
    .getByRole("button")
    .evaluateAll((buttons) => buttons.map((button) => button.getAttribute("aria-label") ?? ""));
  const order = ["daily_work", "quality", "commercial", "organisation", "system", "account"]
    .map((key) => text(`shell.group.${key}`))
    .filter((name) => groups.includes(name));
  expect(groups.filter((name) => order.includes(name))).toEqual(order);
  expect(groups[0]).toBe(text("shell.group.daily_work"));

  // A group's place shows its screens in the panel beside the rail.
  const partnerButton = page.getByRole("button", { name: text("partners.nav.partners"), exact: true });
  const partners = menu.locator("[data-menu-row]").filter({ has: partnerButton });
  await rail.getByRole("button", { name: text("shell.group.commercial"), exact: true }).click();
  await expect(partners).toBeVisible();

  // The panel folds away, and stays folded after a reload.
  await page.getByRole("button", { name: text("shell.menu_fold"), exact: true }).click();
  await expect(menu).toBeHidden();
  await page.reload();
  await expect(rail.getByRole("button", { name: text("shell.group.daily_work"), exact: true })).toBeVisible();
  await expect(menu).toBeHidden();
  await page.getByRole("button", { name: text("shell.menu_unfold"), exact: true }).click();
  await expect(menu).toBeVisible();

  // A star pins an entry on top, and the palette offers it first.
  // The star is this browser's for the check. It is not sent: the walks share
  // one account, and a star left on it makes the same entry two buttons.
  await page.route("**/api/v1/action", async (route) => {
    if ((route.request().postData() ?? "").includes("shell.set_stars")) {
      await route.fulfill({ status: 200, contentType: "application/json", body: "{}" });
      return;
    }
    await route.continue();
  });
  // Let the landing screen select its group before choosing another.
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await rail.getByRole("button", { name: text("shell.group.commercial"), exact: true }).click();
  await partners.hover();
  await partners.getByRole("button", { name: text("shell.favourite.add") }).click();
  const favourites = rail.getByRole("button", { name: text("shell.favourites"), exact: true });
  await expect(favourites).toBeVisible();
  await favourites.click();
  await expect(partners).toHaveCount(1);
  await page.keyboard.press("ControlOrMeta+k");
  const palette = page.getByRole("dialog", { name: text("shell.palette") });
  await expect(palette.getByRole("option").first()).toContainText(text("partners.nav.partners"));
  await page.keyboard.press("Escape");
  await expect(palette).toBeHidden();
  await partners.hover();
  await partners.getByRole("button", { name: text("shell.favourite.remove") }).click();
  await expect(favourites).toHaveCount(0);
});

test("a record screen says where it is, and its dialogs go away", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const what = "A partner " + unique();
  const partner = await page.request.post("/api/v1/action", {
    headers: { authorization: "Bearer " + token },
    data: { surfaceId: "", action: "partners.create", context: { name: what, kind: "customer" } },
  });
  expect(partner.ok(), await partner.text()).toBeTruthy();

  await openEntry(page, text("partners.nav.partners"));
  await page.getByRole("cell", { name: what }).click();
  await expect(page.getByRole("heading", { level: 1, name: what })).toBeVisible({ timeout: 15_000 });

  // Group, the entry it was reached from, and the record.
  const trail = page.getByRole("navigation", { name: text("shell.breadcrumb") });
  await expect(trail).toContainText(text("shell.group.commercial"));
  await expect(trail).toContainText(text("partners.nav.partners"));
  await expect(trail).toContainText(what);

  // A form in a dialog: cancelled, it goes; opened again, Escape closes it.
  const moving = page.getByRole("dialog", { name: text("erasure.action.ask") });
  await page.getByRole("button", { name: text("erasure.action.ask") }).click();
  await expect(moving).toBeVisible();
  await moving.getByRole("button", { name: text("action.cancel") }).click();
  await expect(moving).toHaveCount(0);
  await page.getByRole("button", { name: text("erasure.action.ask") }).click();
  await expect(moving).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(moving).toHaveCount(0);

  // And the entry it belongs to is the one the menu shows as open.
  await expect(
    page
      .getByRole("navigation", { name: text("shell.menu") })
      .getByRole("button", { name: text("partners.nav.partners"), exact: true }),
  ).toHaveAttribute("aria-current", "page");
});

test("the workspace's logo, the one on its reports, is at the top of the menu", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  // The walks share one workspace and another one gives it a logo too, so
  // whether it starts with one is not this walk's to say; its initials, when
  // it has none, are in `just screenshots`.
  // The rail's side of the menu comes first; the phone's drawer is the other.
  const aside = page.locator("aside").first();

  // Given on its own screen, as a workspace gives it for its reports.
  await openEntry(page, text("branding.nav.branding"));
  await page.getByLabel(text("branding.field.logo")).setInputFiles("tests/fixtures/logo.png");
  await expect(page.getByText("logo.png")).toBeVisible();
  await page.getByRole("button", { name: text("branding.action.save") }).click();
  // The save opens Today when it has been kept. Reloading before that drops
  // the request, and the menu comes back with the initials.
  await expect(page.getByRole("heading", { level: 1, name: text("shell.title.dashboard") })).toBeVisible();

  await page.reload();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible();
  await expect(aside.locator("img")).toBeVisible();
  const drawn = await aside
    .locator("img")
    .evaluate((image) => (image as HTMLImageElement).complete && (image as HTMLImageElement).naturalWidth > 0);
  expect(drawn, "the logo is a picture that loaded").toBe(true);
});
