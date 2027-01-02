// Writes the nsh.json of xl, plus and the tests' two apps from each build's settings.json and the
// design tokens in design/safir/tokens.json. Run it with no argument to check
// the files, or with --write to refresh them. A colour is never written in
// a screen: the screens name nsh's theme tokens, and this file fills them.
import { readFileSync, writeFileSync } from "node:fs";

const read = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), "utf8"));
const tokens = read("../../../design/safir/tokens.json");
// All names and links in nsh 0.12.0's jiff-tzdb 1.0.0 (2026f). The build
// must give the same list on every machine, whatever its own clock knows.
const timeZones = readFileSync(new URL("./time-zones.txt", import.meta.url), "utf8").trim().split(/\s+/);
const RENDERER = "../../../../target/a2ui-nsh";

function colours(palette, mode) {
  const s = tokens.surface[mode];
  const p = tokens[palette];
  const dark = mode === "dark";
  const series = Object.fromEntries(
    [1, 2, 3, 4, 5].map((n) => [`chart-${n}`, tokens.web[mode][`series-${n}`]]),
  );
  return {
    background: s.page,
    foreground: s.ink,
    card: s.card,
    "card-foreground": s.text,
    popover: s.raised,
    "popover-foreground": s.text,
    primary: p.primary,
    "primary-foreground": tokens.shared.white,
    secondary: p.tint[mode],
    "secondary-foreground": s["on-tint"],
    muted: s.field,
    "muted-foreground": s.muted,
    accent: p.hover[mode],
    "accent-foreground": s.ink,
    destructive: dark ? tokens.web.dark.danger : tokens.status.fail,
    border: s.line,
    input: s["edge-ink"],
    ring: s.focus,
    ...series,
  };
}

/** What a build may reach: its own door, or any server the person names. */
function network(door) {
  return { http: [{ host: door.own ?? "*", schemes: ["https"] }] };
}

function manifest(settings) {
  const { name, id, version, build, icon, palette, door } = settings;
  return {
    name,
    id,
    version,
    build,
    ...(icon ? { icon } : {}),
    appearance: "system",
    locales: ["tr", "de"],
    timeZones,
    theme: {
      cssVars: {
        theme: { radius: tokens.shared["control-radius"] },
        light: colours(palette, "light"),
        dark: colours(palette, "dark"),
      },
    },
    capabilities: { network: network(door) },
    android: { allowBackup: false, usesCleartextTraffic: false },
    dependencies: { "a2ui-nsh": { path: RENDERER }, "phone-safe": { path: "../safe" } },
    resolve: { alias: { "a2ui-nsh": `${RENDERER}/src/index.ts` } },
  };
}

/** The apps the tests open: Yerly XL's manifest under a name of its own. The one
 *  that walks a real server may also reach this machine without a certificate.
 *  No package is made from either. */
function forTests(live) {
  const { icon: _icon, ...xl } = manifest(read("./xl/settings.json"));
  const env = ["XL_PHONE_ORIGIN", "XL_PHONE_TLS", "XL_PHONE_SECRET", "XL_PHONE_CUSTOMERS"];
  return {
    ...xl,
    name: live ? "Phone walk" : "Phone tests",
    id: live ? "tech.yerly.phone.walk" : "tech.yerly.phone.tests",
    capabilities: live
      ? { network: { hosts: ["*"] }, process: { env } }
      : xl.capabilities,
  };
}

const manifests = {
  xl: () => manifest(read("./xl/settings.json")),
  plus: () => manifest(read("./plus/settings.json")),
  tests: () => forTests(false),
  live: () => forTests(true),
};

let stale = 0;
for (const [build, made] of Object.entries(manifests)) {
  const path = new URL(`./${build}/nsh.json`, import.meta.url);
  const text = `${JSON.stringify(made(), null, 2)}\n`;
  if (process.argv.includes("--write")) {
    writeFileSync(path, text);
    continue;
  }
  let now = "";
  try {
    now = readFileSync(path, "utf8");
  } catch {
    // Not written yet: it is out of date.
  }
  if (now !== text) {
    console.error(`src/apps/phone/${build}/nsh.json is not what its settings and the tokens say.`);
    stale = 1;
  }
}
if (stale) console.error("Run: node src/apps/phone/builds.mjs --write");
process.exit(stale);
