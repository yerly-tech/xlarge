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

/** Whether a drawing is shapes alone. SVG is a document: a picture, a style or
 *  an entity in it may name an address, and then it is not drawn. */
function onlyShapes(drawing: string): boolean {
  const body = drawing.replace(/^<\?xml[^<>]*\?>\s*/, "");
  if (!body.startsWith("<svg") || /&|<[!?]|url\s*\(|href|style/i.test(body)) return false;
  return [...body.matchAll(/<\/?([^\s/>]*)/g)].every(([, name]) => SHAPES.has(name ?? ""));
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
