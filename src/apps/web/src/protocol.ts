// The wire, typed once.
//
// These types mirror the Rust ones in src/catalog. They are written by hand for
// now and checked by a test that sends a real message from the server through
// them; generating them is a phase-1 decision. The previous system kept three
// hand-copied type files that silently drifted, so this one stays small.

/** A2UI stamps a protocol version on every message. The published
 *  specification is 1.0, and the string on the wire is `1.0` (not `v1.0`).
 *  It is pinned here and in src/catalog/src/lib.rs, nowhere else. What this
 *  product sends is checked against A2UI's own schema by
 *  src/catalog/tests/conformance.rs. */
export const PROTOCOL_VERSION = "1.0";

/** The media type of an A2UI message, since v0.9.1 and still in 1.0. The same
 *  words as `xlarge_catalog::MEDIA_TYPE`. A request that is not an A2UI
 *  message sets its own type. */
export const MEDIA_TYPE = "application/a2ui+json";

export const CATALOG_ID = "tech.yerly.xlarge/v1";

/** Where a screen says a list has more rows than it sent: `/_more/<rows key>`
 *  holds the action, its input and the cursor. The same word as
 *  `xlarge_catalog::MORE`; src/catalog/tests/the_client_speaks_the_catalogs_words.rs
 *  keeps the two from drifting. */
export const MORE = "_more";

/** Where a screen that follows its record says what to follow (spec 032):
 *  `/_follow` holds the record, as `table:id`, and the read the screen reads it
 *  with. The same word as `xlarge_catalog::FOLLOW`, kept so by the same test. */
export const FOLLOW = "_follow";

/** Where a screen read for a period says which (spec 038): its preset, its
 *  days, and the days before. The same word as `xlarge_catalog::PERIOD`,
 *  kept so by the same test. */
export const PERIOD = "_period";

/** An `after` that goes back to the screen this one was opened from (spec
 *  080). The same word as `xlarge_catalog::BACK`, kept so by the same test. */
export const BACK = "back";

/** The checks a `Field` may declare, as the catalog lists them
 *  (`xlarge_catalog::check::ALL`); `checks.ts` has a rule for each, and
 *  src/catalog/tests/the_client_speaks_the_catalogs_words.rs keeps the two lists
 *  the same. */
export const CHECKS = ["required", "email"] as const;

/** The icons a menu entry or a component may name, as the catalog lists them
 *  (`xlarge_catalog::icon::ALL`); `icons.tsx` has a drawing for each, and
 *  src/catalog/tests/the_client_speaks_the_catalogs_words.rs keeps the two
 *  lists the same (spec 007). */
export const ICONS = ["alarm-clock", "ban", "bell", "book-open", "book-user", "briefcase", "building", "calendar", "calendar-clock", "check", "check-circle", "chevron-down", "chevron-right", "chevron-up", "circle", "clipboard-list", "cpu", "dashboard", "download", "droplet", "file-text", "flask", "gauge", "grip-vertical", "history", "house", "id-card", "inbox", "key", "layers", "link", "list-checks", "lock", "log-out", "map-pin", "menu", "message-circle", "microscope", "monitor", "moon", "move", "network", "notebook", "package", "package-minus", "panels", "plus", "printer", "ruler", "scale", "scissors", "search", "settings", "shield-check", "stamp", "star", "sun", "test-tube", "trash", "upload", "user-check", "user-x", "users", "warehouse", "wrench", "x"] as const;

/** A menu group's colour, and a tile's: the catalog's `accent::ALL`. Kept the
 *  same by src/catalog/tests/the_client_speaks_the_catalogs_words.rs. */
export const ACCENTS = ["blue", "teal", "rose", "indigo", "purple", "info", "slate"] as const;

/** How a state is drawn: the catalog's `tone::ALL`. A surface maps each value
 *  of a state to one of these; kept the same by the same test. */
export const TONES = ["neutral", "info", "success", "warning", "danger"] as const;

/** What a `Chart` draws, and which way a `Metric`'s change is good (spec
 *  038): the catalog's `chart::ALL` and `better::ALL`, kept the same by the
 *  same test. */
export const CHARTS = ["line", "bars", "donut", "sparkline"] as const;
export const BETTER = ["up", "down"] as const;

/** What a password manager may fill a `Field` with: the catalog's
 *  `autofill::ALL`, drawn as the box's `autocomplete`. Kept the same by the
 *  same test. */
export const AUTOFILL = ["username", "current-password", "new-password", "one-time-code"] as const;

/** A component as A2UI 1.0 sends it (spec 208): its type under `component`,
 *  its properties beside its id, the ids of its children listed on it, and a
 *  property that reads the data model as `{"@path": ...}`. */
export type WireComponent = {
  id: string;
  component: string;
  children?: string[];
  [property: string]: unknown;
};

/** A component as this renderer draws it: its type, its properties in one
 *  bag, and the parent it hangs from. Made from the wire by `fromWire`, in
 *  one place, so the drawing code reads one shape whatever the wire's is. */
export type Component = {
  id: string;
  componentType: string;
  properties?: Record<string, unknown>;
};

/** A2UI names a message by its key rather than by a `type` field. 1.0 allows
 *  components and a data model on `createSurface`. This client still creates
 *  a surface empty: what is on it arrives in `updateComponents`, and what it
 *  is bound to in `updateDataModel`. `value` there is required. */
export type ServerMessage = { version?: string } & (
  | { createSurface: { surfaceId: string; catalogId: string } }
  | { updateComponents: { surfaceId: string; components: WireComponent[] } }
  | { updateDataModel: { surfaceId: string; path: string; value: unknown } }
  | { deleteSurface: { surfaceId: string } });

/** What a screen sends back. A2UI requires the component that was pressed and
 *  the moment it happened; the server reads neither yet and both are sent
 *  because a protocol one side trims is not a protocol. */
export type ClientAction = {
  name: string;
  surfaceId: string;
  sourceComponentId?: string;
  timestamp?: string;
  context?: unknown;
};

export type ClientMessage = { version: string; action: ClientAction };

/** The error contract: a code, its parameters, and the field it belongs to. */
export type AppError = {
  code: string;
  params?: Record<string, string>;
  field?: string;
  /** Put on by the client: it came after the person was free to go elsewhere,
   *  so it marks its box and does not take the cursor from where they are. */
  late?: true;
};

type Answered = { ok: boolean; status: number; json(): Promise<unknown> };

/** What a write answered. A proxy's HTML page, or a request that never came
 *  back, is `shell.failed` — the same notice `ask` already shows. A JSON
 *  `null` is an answer (an action that did its work and has nothing to say),
 *  not a failure. */
export async function askedBody<A extends Answered>(
  send: () => Promise<A>,
): Promise<{ response: A; body: unknown } | { failed: "shell.failed" }> {
  try {
    const response = await send();
    return { response, body: await response.json() };
  } catch {
    return { failed: "shell.failed" };
  }
}

function dottedCode(code: string): boolean {
  return code.includes(".") && code.split(".").every((part) => /^[a-z][a-z0-9_]*$/.test(part));
}

/** A refusal read from an answer. A body that names a code is that refusal.
 *  Anything else — a door that did not answer, a body with no code — is that
 *  the list could not be asked. */
export function errorOf(body: unknown): AppError {
  if (body !== null && typeof body === "object") {
    const record = body as { code?: unknown; params?: unknown; field?: unknown };
    if (typeof record.code === "string" && dottedCode(record.code)) {
      const params: Record<string, string> = {};
      if (record.params !== null && typeof record.params === "object") {
        for (const [key, value] of Object.entries(record.params as Record<string, unknown>)) {
          if (typeof value === "string") params[key] = value;
        }
      }
      return {
        code: record.code,
        ...(Object.keys(params).length > 0 ? { params } : {}),
        ...(typeof record.field === "string" ? { field: record.field } : {}),
      };
    }
  }
  return { code: "list.could_not_ask" };
}

/** Resolve a JSON Pointer against the data model (RFC 6901, the subset A2UI uses). */
export function atPath(model: unknown, path: string): unknown {
  if (!path || path === "/") return model;
  let current: unknown = model;
  for (const rawSegment of path.replace(/^\//, "").split("/")) {
    if (current === null || typeof current !== "object") return undefined;
    const segment = rawSegment.replace(/~1/g, "/").replace(/~0/g, "~");
    current = (current as Record<string, unknown>)[segment];
  }
  return current;
}

/** A binding, as A2UI 1.0 writes one: `{"@path": "/deals"}`. */
function pathOf(value: unknown): string | undefined {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return undefined;
  const keys = Object.keys(value);
  const path = (value as Record<string, unknown>)["@path"];
  return keys.length === 1 && typeof path === "string" ? path : undefined;
}

/** The components of a surface, from A2UI's shape into the one this renderer
 *  draws: each child learns its parent from the list its parent carries, and a
 *  binding becomes the pointer the drawing code resolves (`value`, `atPath`)
 *  as it always has. The whole surface is read at once, because a parent and
 *  its child may arrive in different `updateComponents` messages. The order
 *  of the list is kept: it is the order children are drawn in. */
export function fromWire(wire: readonly WireComponent[]): Component[] {
  const parentOf = new Map<string, string>();
  for (const component of wire) {
    if (!Array.isArray(component.children)) continue;
    for (const child of component.children) {
      if (typeof child === "string") parentOf.set(child, component.id);
    }
  }
  return wire.map((component) => {
    const properties: Record<string, unknown> = {};
    for (const [key, value] of Object.entries(component)) {
      if (key === "id" || key === "component" || key === "children" || key.startsWith("@")) continue;
      properties[key] = pathOf(value) ?? value;
    }
    const parent = parentOf.get(component.id);
    if (parent !== undefined) properties.parent = parent;
    return {
      id: component.id,
      componentType: component.component,
      ...(Object.keys(properties).length > 0 ? { properties } : {}),
    };
  });
}
