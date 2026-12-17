import tokens from "../../../../design/safir/tokens.json" with { type: "json" };

export const { shared, web, units } = tokens;
export const family = shared.font.split(",")[0]!.trim();

export function pixels(length: string): number {
  if (length.endsWith("rem")) return Number.parseFloat(length) * units.rem;
  if (length.endsWith("px")) return Number.parseFloat(length);
  throw new Error(`Unexpected Safir length: ${length}`);
}

export const touch = pixels(shared.touch);
export const control = pixels(shared.control);
export const listRow = pixels(web.density["list-row"]);
export const compactRow = pixels(web.density["compact-row"]);
export const compactControl = pixels(web.density["compact-control"]);
