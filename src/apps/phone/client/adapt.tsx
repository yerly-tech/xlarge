/**
 * What a phone changes in how the server's screens are laid out.
 */

import { ErrorBoundary, Scroll, Text, View, fontScale, windowSize } from "nsh";
import {
  unwrapBinding,
  unwrapOptionalString,
  type A2uiComponentProps,
  type A2uiComponentRenderer,
  type ComponentRegistry,
} from "a2ui-nsh";
import { say } from "./words";
import { Code } from "./Code";
import { Picture, type PictureParts } from "./Picture";
import { RowList, onlyRows } from "./RowList";
import { CATALOG_ID, isObject, type Json } from "./protocol";

/** Under this many points a table's columns do not fit side by side. */
export const NARROW = 640;

/** A row that opens its record needs only to be told from the others: its main
 *  column, and one more value under it by the catalog's own `below`. */
function twoLines(component: Json): Json {
  const columns = component["columns"];
  if (component["rowAction"] === undefined || !Array.isArray(columns) || columns.length < 2) {
    return component;
  }
  const all = columns.filter(isObject);
  const main = all.find((column) => column["grow"] === true) ?? all[0];
  if (main === undefined) return component;
  // The line below is drawn as the row holds it, so a value that needs a
  // format or a translation cannot go there.
  const second = all.find(
    (column) =>
      column !== main && column["format"] === undefined && column["enumPrefix"] === undefined,
  );
  const below = main["below"] ?? second?.["field"];
  return {
    ...component,
    columns: [{ ...main, grow: true, ...(below === undefined ? {} : { below }) }],
  };
}

function table(component: Json, width: number): Json {
  if (component["component"] !== "Table") return component;
  // The renderer's own "more" asks for the first page again: it does not read
  // where `/_more` says the list stopped. The shell does, so it pages.
  const { listAction: _action, listInput: _input, ...rest } = component;
  // Drop incomplete actions before the catalog checks the whole table.
  if (Array.isArray(rest["buttons"])) {
    const buttons = rest["buttons"].filter((button) =>
      isObject(button) && typeof button["action"] === "string" && typeof button["label"] === "string" &&
      typeof button["field"] === "string" && isObject(button["input"]),
    );
    return { ...rest, buttons };
  }
  return width < NARROW ? twoLines(rest) : rest;
}

/** A card keeps its heading and its state on one line that does not wrap, and a
 *  company's name alone is wider than a phone. The name goes on a line of its
 *  own under them, in a card with no frame. */
function card(component: Json): readonly Json[] {
  const { heading, headingPrefix, subtitle, ...rest } = component;
  const children = component["children"];
  if (heading === undefined || component["state"] === undefined || !Array.isArray(children)) {
    return [component];
  }
  const named = `${String(component["id"])}__named`;
  return [
    { ...rest, children: [named, ...children] },
    {
      id: named,
      component: "Card",
      plain: true,
      children: [],
      heading,
      ...(headingPrefix === undefined ? {} : { headingPrefix }),
      ...(subtitle === undefined ? {} : { subtitle }),
    },
  ];
}

function laidOut(component: unknown, width: number, registry?: ComponentRegistry): readonly unknown[] {
  if (!isObject(component)) return [component];
  const type = component["component"];
  const catalog = component["@catalogId"] ?? component["catalogId"] ?? CATALOG_ID;
  // The resolver drops bindings on unknown types. Give the line the original
  // place and guards before resolution, so even a hidden parent stays quiet.
  if (registry && (catalog !== CATALOG_ID || typeof type !== "string" || !registry.has(CATALOG_ID, type))) {
    const { id, when, unless } = component;
    return [{
      id, component: "Text", text: say("part.missing"), tone: "muted",
      ...(when !== undefined && { when }),
      ...(unless !== undefined && { unless }),
    }];
  }
  if (type === "Card" && width < NARROW) return card(component);
  // The renderer understands data bindings, but the saved filter also
  // names the company to send when the person asks again.
  const fallback = component["default"];
  if (type === "Field" && isObject(fallback)) {
    if (typeof fallback["saved"] === "string" && typeof fallback["company"] === "string") {
      return [{ ...component, default: { "@path": fallback["saved"] }, savedCompany: fallback["company"] }];
    }
    if (typeof fallback["yearStartOf"] === "string" && typeof fallback["path"] === "string") {
      return [{ ...component, default: { "@path": fallback["path"] }, serverStart: true }];
    }
  }
  return [table(component, width)];
}

/** The server's messages, laid out for `width` points. */
export function adapted(
  messages: readonly unknown[], width: number, registry?: ComponentRegistry,
): readonly unknown[] {
  return messages.map((message) => {
    if (!isObject(message)) return message;
    const key = "createSurface" in message ? "createSurface" : "updateComponents";
    const update = message[key];
    if (!isObject(update) || !Array.isArray(update["components"])) return message;
    return {
      ...message,
      [key]: {
        ...update,
        components: update["components"].flatMap((component: unknown) =>
          laidOut(component, width, registry),
        ),
      },
    };
  });
}

/** How wide a part's content needs to be, about; 0 when it always fits. */
type Need = (props: A2uiComponentProps) => number;

/** About how wide a line of the body text is: a little over its average. */
const lineWidth = (text: string): number => text.length * 8 * fontScale();

/** What the page and a card around a part take from the screen's width. */
const AROUND = 66;

/** Draws a part as it is where it fits, and lets it move sideways where it does
 *  not, so that nothing of it is out of reach. */
function sideways(draw: A2uiComponentRenderer, need: Need): A2uiComponentRenderer {
  return (props) => (
    <If when={need(props) > windowSize().width - AROUND} else={draw(props)}>
      <Scroll horizontal testID={`${props.testId}:sideways`}>
        <View style={{ width: need(props) }}>{draw(props)}</View>
      </Scroll>
    </If>
  );
}

/** The parts that hold what somebody typed until the part itself sends it. */
const HOLDS_TYPING = ["Arrange", "Conversation", "Detail", "Form", "Table", "Wizard"];

/** Whether the renderer draws a part at all, by its own rule of `when` and
 *  `unless`. One it does not draw takes no room, nor does the view around it. */
function isDrawn(props: A2uiComponentProps): boolean {
  const holds = (guard: unknown): boolean => {
    const value = unwrapBinding(guard);
    return Array.isArray(value) ? value.length > 0 : Boolean(value);
  };
  const when = props.bridge.prop("when")();
  const unless = props.bridge.prop("unless")();
  return (when === undefined || holds(when)) && (unless === undefined || !holds(unless));
}

/** Closes a part while what it sent is on its way: the renderer empties it once
 *  that was done, with whatever was added meanwhile. Nothing in a disabled view
 *  takes input. No box in it says so, so to a screen reader the part is one
 *  element for as long, and says it for all of them. */
function closing(
  draw: A2uiComponentRenderer,
  words: PartWords,
): A2uiComponentRenderer {
  return (props) => {
    const isClosed = (): boolean => words.isClosed(props.node.componentId);
    return (
      <View
        disabled={isClosed()}
        accessible={isClosed()}
        accessibilityLabel={isClosed() ? words.sendingLabel : undefined}
        accessibilityState={isClosed() ? { disabled: true, busy: true } : undefined}
        class="disabled:opacity-60"
        style={isDrawn(props) ? undefined : { display: "none" }}
      >
        <View
          accessibilityElementsHidden={isClosed()}
          importantForAccessibility={isClosed() ? "no-hide-descendants" : "auto"}
        >
          {draw(props)}
        </View>
      </View>
    );
  };
}

/** A table left to the renderer keeps its columns, and its longest value. */
const tableNeeds: Need = (props) => {
  const columns = props.bridge.prop("columns")();
  if (!Array.isArray(columns)) return 0;
  if (columns.length > 1) return columns.length * 160;
  const rows = unwrapBinding(props.bridge.prop("rows")());
  const main: unknown = columns[0];
  if (!Array.isArray(rows) || !isObject(main)) return 0;
  const values = rows.filter(isObject).map((row) => String(row[String(main["field"])] ?? ""));
  return values.reduce((most, value) => Math.max(most, 32 + lineWidth(value)), 0);
};

/** The renderer keeps a button's label and a record's value on one line. */
const buttonNeeds =
  (translate: (code: string) => string): Need =>
  (props) =>
    64 + lineWidth(translate(unwrapOptionalString(props.bridge.prop("label")()) ?? ""));

/** So does a form its own button's, and a tick box's beside it. */
const formNeeds =
  (translate: (code: string) => string): Need =>
  (props) => {
    const labels = [
      unwrapOptionalString(props.bridge.prop("submitLabel")()) ?? "action.save",
      props.bridge.prop("dialog")() === true
        ? unwrapOptionalString(props.bridge.prop("title")())
        : undefined,
    ];
    const children = props.bridge.prop("children")();
    for (const child of Array.isArray(children) ? children : []) {
      const field = isObject(child) && isObject(child["props"]) ? child["props"] : {};
      if (field["input"] === "flag") labels.push(unwrapOptionalString(field["label"]));
    }
    return 64 + Math.max(...labels.map((code) => (code === undefined ? 0 : lineWidth(translate(code)))));
  };

const detailNeeds =
  (translate: (code: string) => string): Need =>
  (props) => {
    const record = unwrapBinding(props.bridge.prop("record")());
    const rows = unwrapBinding(props.bridge.prop("rows")());
    if (!isObject(record) || !Array.isArray(rows)) return 0;
    let longest = 0;
    for (const row of rows.filter(isObject)) {
      const value = record[String(row["field"])];
      if (row["edit"] === undefined || typeof value !== "string") continue;
      const prefix = row["enumPrefix"];
      const text = typeof prefix === "string" ? translate(prefix + value) : value;
      longest = Math.max(longest, lineWidth(text));
    }
    return 200 + longest;
  };

function hasRows(props: A2uiComponentProps): boolean {
  const rows = unwrapBinding(props.bridge.prop("rows")());
  return Array.isArray(rows) && rows.length > 0;
}

/** What a drawn part needs that no screen carries. */
export interface PartWords extends PictureParts {
  readonly searchLabel: string;
  readonly emptyLabel: string;
  readonly pending: (id: string) => boolean;
  /** Whether what this part sent is still on its way. */
  readonly isClosed: (componentId: string) => boolean;
  readonly sendingLabel: string;
}

/** The catalog's renderers, with those that overrun a narrow screen given a way
 *  to move, and a list of records drawn for one. */
export function reachable(registry: ComponentRegistry, words: PartWords): ComponentRegistry {
  const needs: Readonly<Record<string, Need>> = {
    Table: tableNeeds,
    Button: buttonNeeds(words.translate),
    Form: formNeeds(words.translate),
    Detail: detailNeeds(words.translate),
  };
  for (const [type, need] of Object.entries(needs)) {
    const draw = registry.resolve(CATALOG_ID, type);
    if (draw !== undefined) registry.register(CATALOG_ID, type, sideways(draw, need));
  }
  // This button needs a browser. Leave it out before drawing its wrapper.
  const button = registry.resolve(CATALOG_ID, "Button");
  if (button !== undefined) {
    registry.register(CATALOG_ID, "Button", (props) => (
      <If when={unwrapOptionalString(props.bridge.prop("action")()) !== "auth.passkey_start"}>
        {button(props)}
      </If>
    ));
  }
  registry.register(CATALOG_ID, "Image", (props) => <Picture part={props} parts={words} />);
  const code = registry.resolve(CATALOG_ID, "QrCode");
  if (code !== undefined) {
    registry.register(CATALOG_ID, "QrCode", (props) => <Code part={props} parts={words} draw={code} />);
  }
  const table = registry.resolve(CATALOG_ID, "Table");
  if (table !== undefined) {
    registry.register(CATALOG_ID, "Table", (props) => (
      <If when={Array.isArray(props.bridge.prop("buttons")()) || (windowSize().width < NARROW && onlyRows(props))} else={
        <View>
          {table(props)}
          <If when={!words.pending(props.node.componentId) && !hasRows(props)}>
            <Text class="px-3 py-2 text-sm text-muted-foreground">{words.emptyLabel}</Text>
          </If>
        </View>
      }>
        <RowList part={props} {...words} />
      </If>
    ));
  }
  for (const type of HOLDS_TYPING) {
    const draw = registry.resolve(CATALOG_ID, type);
    if (draw !== undefined) registry.register(CATALOG_ID, type, closing(draw, words));
  }
  // A child the server never supplied has no renderer to replace. Show
  // the line only when its parent actually asks to draw it.
  const missing = () => <Text class="text-sm text-muted-foreground">{say("part.missing")}</Text>;
  for (const type of registry.componentTypes(CATALOG_ID)) {
    const draw = registry.resolve(CATALOG_ID, type)!;
    registry.register(CATALOG_ID, type, (props) => (
      <ErrorBoundary fallback={missing}>
        {draw({
          ...props,
          renderNode: (child) => child.state === "resolved" ? props.renderNode(child) : missing(),
        })}
      </ErrorBoundary>
    ));
  }
  return registry;
}
