/**
 * The catalog's `QrCode`. The renderer draws it, and is given no address: it
 * would hand one to the phone, which asks whoever is there. A picture comes by
 * the app's own door, and a drawing the server sent is looked through first.
 */

import { computed, signal, type JSX } from "nsh";
import { unwrapBinding, type A2uiComponentProps, type A2uiComponentRenderer } from "a2ui-nsh";
import type { PictureParts } from "./Picture";

/** What a code is drawn with, by src/platform/src/report/print.rs. */
const SHAPES = new Set(["svg", "g", "path", "rect"]);
const ATTRIBUTES = new Set([
  "xmlns",
  "version",
  "width",
  "height",
  "viewBox",
  "shape-rendering",
  "x",
  "y",
  "fill",
  "d",
]);

/** A tag with its attributes, whose values call nothing and escape nothing. */
const TAG = /^\/?([\w-]+)((?:\s+[\w:-]+="[^"\\()&]*")*)\s*\/?$/;

/** The largest side drawn, in pixels: the server's largest code has 1480, and a
 *  drawing takes memory for each of them. */
const LARGEST = 2_000;

/** Whether what says how large something is says a number it can be drawn at. */
const isDrawable = (name: string, value: string): boolean =>
  !["width", "height", "viewBox"].includes(name) ||
  value.split(/[\s,]+/).every((each) => /^\d+(\.\d+)?$/.test(each) && Number(each) <= LARGEST);

/** Whether a drawing is shapes alone, with nothing on them but what a code
 *  has. SVG is a document: a picture, a style or an entity in it may name an
 *  address, and then it is not drawn. */
function onlyShapes(drawing: string): boolean {
  const body = drawing.replace(/^<\?xml[^<>]*\?>\s*/, "");
  if (!body.startsWith("<svg") || body.replace(/<[^<>]*>/g, "").trim() !== "") return false;
  return [...body.matchAll(/<([^<>]*)>/g)].every(([, inside]) => {
    const [, name, attributes] = TAG.exec(inside ?? "") ?? [];
    if (name === undefined || !SHAPES.has(name)) return false;
    return [...(attributes ?? "").matchAll(/([\w:-]+)="([^"]*)"/g)].every(
      ([, each = "", value = ""]) => ATTRIBUTES.has(each) && isDrawable(each, value),
    );
  });
}

function One(props: {
  source: string;
  part: A2uiComponentProps;
  parts: PictureParts;
  draw: A2uiComponentRenderer;
}): JSX.Element {
  const { source, part } = props;
  const drawing = source.includes("<svg");
  // Without one the renderer draws the code itself, from its `link`.
  const src = signal<string | undefined>(drawing && onlyShapes(source) ? source : undefined);
  if (!drawing && source !== "") {
    void props.parts.picture(source).then((found) => src.set(found ?? undefined));
  }
  const bridge = {
    prop: (name: string) => (name === "src" ? src : part.bridge.prop(name)),
  } as unknown as A2uiComponentProps["bridge"];
  return props.draw({
    node: part.node,
    bridge,
    store: part.store,
    renderNode: part.renderNode,
    testId: part.testId,
    onAccessibilitySnapshot: part.onAccessibilitySnapshot,
  });
}

export function Code(props: {
  part: A2uiComponentProps;
  parts: PictureParts;
  draw: A2uiComponentRenderer;
}): JSX.Element {
  const source = computed(() => {
    const value = unwrapBinding(props.part.bridge.prop("src")());
    return typeof value === "string" ? value.trim() : "";
  });
  return (
    <Each of={[source()]} key={(each) => each}>
      {(each) => <One source={each()} part={props.part} parts={props.parts} draw={props.draw} />}
    </Each>
  );
}
