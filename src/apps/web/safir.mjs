// Run node safir.mjs to check the snapshot, or add --write to refresh it.
// The client and its builds only need index.css. Keep the seven chart series,
// category accents, compact sizes and dark text tones owned by the renderer.
import { readFileSync, writeFileSync } from "node:fs";

const { shared, surface, status, calm, responsive } = JSON.parse(
  readFileSync(new URL("../../../design/safir/tokens.json", import.meta.url), "utf8"),
);
const path = new URL("./src/index.css", import.meta.url);
const original = readFileSync(path, "utf8");

function colours(mode) {
  const s = surface[mode];
  return {
    bg: s.page, card: s.card, overlay: s.raised, field: s.field, stroke: s.line,
    grid: s.grid, edge: s["edge-ink"], navy: s.ink, text: s.text, muted: s.muted,
    focus: s.focus, blue: calm.link[mode], "blue-deep": s["on-tint"],
    "blue-tint": calm.tint[mode], "on-blue": mode === "light" ? shared.white : s.page,
    hover: calm.hover[mode],
  };
}

const common = {
  primary: calm.primary, "primary-over": calm["primary-over"], "on-primary": shared.white,
  rail: calm.rail, "rail-active": shared["rail-over"], "rail-text": shared["rail-text"],
  "rail-muted": shared["rail-text-low"], "rail-focus": shared["rail-focus"], veil: shared.veil,
};
for (const [tone, key] of Object.entries({
  success: "pass", warning: "wait", danger: "fail", info: "info", neutral: "neutral",
})) {
  common[`badge-${tone}`] = status[key];
  common[`badge-${tone}-tint`] = status[`${key}-bg`];
}

function properties(prefix, values, indent = "  ") {
  return Object.entries(values).map(([name, value]) => {
    if (!value) throw new Error(`Missing Safir value for ${name}`);
    return `${indent}--${prefix}${name}: ${value};`;
  }).join("\n");
}

const sizes = ["space", "gap", "inset", "edge", "radius", "control-radius", "control",
  "row", "touch", "side", "side-folded", "bar", "motion", "depth", "headline"];
const layout = (source) => Object.fromEntries(sizes.filter((key) => key in source).map((key) => [key, source[key]]));
const blocks = {
  light: properties("color-xl-", { ...colours("light"), ...common }),
  type: properties("", {
    "font-sans": shared.font, "text-xl-12": shared.caption, "text-xl-13": shared.small,
    "text-xl-14": shared.body, "text-xl-16": shared.label, "text-xl-30": shared.headline,
  }),
  dark: properties("color-xl-", colours("dark")),
  layout: [
    `:root {\n${properties("safir-", layout(shared))}\n}`,
    ...responsive.map(({ maxWidth, set }) =>
      `@media (max-width: ${maxWidth}px) {\n  :root {\n${properties("safir-", layout(set), "    ")}\n  }\n}`),
  ].join("\n"),
};

let next = original;
for (const [name, body] of Object.entries(blocks)) {
  const start = `/* Safir ${name} (safir.mjs) */\n`;
  const end = "/* End Safir */";
  const at = next.indexOf(start);
  const until = next.indexOf(end, at);
  if (at < 0 || until < 0) throw new Error(`Missing Safir block for ${name}`);
  next = next.slice(0, at + start.length) + body + "\n" + (name === "layout" ? "" : "  ") + next.slice(until);
}
if (process.argv.includes("--write")) writeFileSync(path, next);
else if (next !== original) throw new Error("Safir tokens changed. Run node safir.mjs --write");
