/**
 * A server that stands in for a real one. What it answers was written down
 * from a real server (`just phone-walk 210 --capture` writes the fixtures
 * again); it holds the state a test needs: sessions, a second step, customers.
 */

import type { StubRequest, StubResponse } from "nsh/test";
import listScreen from "./fixtures/list.json";
import recordScreen from "./fixtures/record.json";
import secondStepScreen from "./fixtures/second-step.json";
import signInScreen from "./fixtures/sign-in.json";
import words from "./fixtures/i18n/words.json";

export const EMAIL = "ayla@example.com";
export const PASSWORD = "a password for a test";
export const CODE = "123456";

export interface FakeOptions {
  /** The workspace at this address. */
  readonly key: string;
  readonly customers?: number;
  /** How many of them it sends at a time. */
  readonly page?: number;
  readonly secondStep?: boolean;
  /** The host this server names its workspaces under. */
  readonly domain?: string;
}

const fault = (code: string): string =>
  '<?xml version="1.0"?><methodResponse><fault><value><struct><member><name>faultCode</name>' +
  `<value><int>400</int></value></member><member><name>faultString</name><value><string>${code}` +
  "</string></value></member></struct></value></fault></methodResponse>";
const FALSE =
  '<?xml version="1.0"?><methodResponse><params><param><value><boolean>0</boolean></value></param></params></methodResponse>';

type Row = Record<string, unknown>;

export class FakeServer {
  readonly origin: string;
  readonly options: FakeOptions;
  readonly rows: Row[];
  /** Set to make every request fail as the platform says it. */
  down: string | null = null;
  /** Screens beside the captured ones, by `screen:` name. */
  readonly screens = new Map<string, readonly unknown[]>();
  /** Its files, by path. */
  readonly files = new Map<string, StubResponse>();
  /** Reads beside the captured ones: what each answers its input with. */
  readonly answers = new Map<string, (input: Row) => Row>();
  /** Writes beside the captured ones: what each does with its input. */
  readonly writes = new Map<string, (input: Row) => Row>();
  /** What an action is refused with, by its name. */
  readonly fails = new Map<string, StubResponse>();
  /** How long an action's answer takes, in milliseconds, by its name. */
  readonly slow = new Map<string, number>();
  /** Whether `shell.describe` says which actions only read, and who asks. */
  describes: "reads" | "nothing" = "reads";
  /** What was done, each time it was: a write and its input. */
  readonly did: { readonly name: string; readonly input: Row }[] = [];
  /** The actions that only read, as `shell.describe` names them. */
  readonly reads = ["partners.list", "shell.describe"];
  /** Set to make a write be done and its answer be lost: a proxy answers for
   *  the server, or nobody does. */
  loses: "nothing" | "to a proxy" | "for good" = "nothing";
  /** What becomes of a write: done, or asked for and then what was decided. */
  becomes: "done" | "waiting" | "refused" = "done";
  /** How many of the next answers lose what the door said of them. */
  unsaid = 0;
  readonly #keys = new Map<string, unknown>();
  /** The sessions this server gave and still honours. */
  readonly sessions = new Set<string>();
  /** Whose sessions they are. */
  email = EMAIL;
  readonly #waiting = new Set<string>();
  readonly #page: number;
  #given = 0;

  constructor(origin: string, options: FakeOptions) {
    this.origin = origin;
    this.options = options;
    this.#page = options.page ?? 200;
    const shape = this.#modelOf(listScreen)["partners"] as Row[];
    this.rows = Array.from({ length: options.customers ?? 3 }, (_, n) => ({
      ...shape[0],
      id: `${options.key}-${n + 1}`,
      code: `C-${n + 1}`,
      name: `Customer ${n + 1} of ${options.key}`,
      email: `customer${n + 1}@${options.key}.example`,
    }));
  }

  #modelOf(screen: readonly unknown[]): Row {
    for (const message of screen as { updateDataModel?: { value: Row } }[]) {
      if (message.updateDataModel) return message.updateDataModel.value;
    }
    return {};
  }

  #with(screen: readonly unknown[], change: (model: Row) => Row): unknown[] {
    return (screen as { updateDataModel?: { value: Row } }[]).map((message) =>
      message.updateDataModel
        ? { ...message, updateDataModel: { ...message.updateDataModel, value: change(message.updateDataModel.value) } }
        : message,
    );
  }

  /** One page of the customers a question names, as `partners.list` answers. */
  page(input: Row): { rows: Row[]; nextCursor: string | null } {
    const query = String(input["query"] ?? "").toLowerCase();
    const found = this.rows.filter((row) => String(row["name"]).toLowerCase().includes(query));
    const from = Number(input["cursor"] ?? 0);
    const to = from + this.#page;
    return { rows: found.slice(from, to), nextCursor: to < found.length ? String(to) : null };
  }

  #refused(status: number, code: string): StubResponse {
    return { status, body: { code } };
  }

  /** A write, once for each person and retry key, as src/platform/src/once.rs
   *  does it: a key of one person is a new one when another sends it. */
  #write(name: string, input: Row, sent: string | undefined, work: () => Row): StubResponse {
    const key = sent === undefined ? undefined : `${this.email}\0${sent}`;
    let body: Row;
    const repeat = key !== undefined && this.#keys.has(key);
    if (repeat) {
      body = { id: this.becomes === "done" ? this.#keys.get(key) : null, repeated: true };
    } else if (this.becomes !== "done") {
      // Asked for, and nothing is written. The answer calls its own fields as
      // the door calls an outcome, which says nothing to anybody.
      body = { id: "request-1", approved: true };
      if (key !== undefined) this.#keys.set(key, null);
    } else {
      body = work();
      this.did.push({ name, input });
      if (key !== undefined) this.#keys.set(key, body["id"] ?? null);
    }
    if (this.loses === "to a proxy") {
      return { status: 502, headers: { "content-type": "text/html" }, body: "<html>Bad Gateway</html>" };
    }
    if (this.loses === "for good") return { delay: 3_600_000 };
    // A request is refused after it was asked for, so on a repeat alone.
    const became = this.becomes === "refused" && !repeat ? "waiting" : this.becomes;
    return { headers: { "x-xl-outcome": repeat ? `${became}; repeat` : became }, body };
  }

  answer(request: StubRequest): StubResponse {
    const answer = this.#outcomeOf(request, this.#answer(request));
    const { action } = (request.body?.startsWith("{") === true ? JSON.parse(request.body) : {}) as {
      action?: { name: string };
    };
    const delay = this.slow.get(action?.name ?? "");
    return delay === undefined ? answer : { ...answer, delay };
  }

  /** The door says what became of whatever was sent with a key, a read too
   *  (src/door/src/http/dispatch.rs), unless something on the way drops it. */
  #outcomeOf(request: StubRequest, answer: StubResponse): StubResponse {
    if (request.headers["idempotency-key"] === undefined || !("body" in answer)) return answer;
    if ("status" in answer && Number(answer.status ?? 200) >= 400) return answer;
    const { "x-xl-outcome": said = "done", ...headers } = { ...answer.headers } as Record<string, string>;
    if (this.unsaid > 0) {
      this.unsaid -= 1;
      return { ...answer, headers };
    }
    return { ...answer, headers: { ...headers, "x-xl-outcome": said } };
  }

  #answer(request: StubRequest): StubResponse {
    if (this.down !== null) return { error: this.down };
    const url = new URL(request.url);
    const label = this.options.key.replaceAll("_", "-");
    const named =
      this.options.domain === undefined || url.host === `${label}.${this.options.domain}`;
    if (url.pathname === "/xmlrpc/2/common") {
      const key = /<string>([^<]*)</.exec(request.body ?? "")?.[1];
      const says = !named
        ? fault("workspace.unknown")
        : key === this.options.key
          ? FALSE
          : fault("xmlrpc.wrong_database");
      return { headers: { "content-type": "text/xml" }, body: says };
    }
    if (url.pathname.startsWith("/api/v1/i18n/")) {
      const language = url.pathname.split("/").at(-1) as keyof typeof words;
      return { headers: { "x-xl-screens": "*" }, body: words[language] };
    }
    const kept = this.files.get(url.pathname);
    if (kept !== undefined) return kept;
    if (url.pathname !== "/api/v1/action") return this.#refused(404, "http.not_found");
    if (!named) return this.#refused(404, "workspace.unknown");

    const { action } = JSON.parse(request.body ?? "{}") as {
      action: { name: string; context: Row };
    };
    const token = (request.headers["authorization"] ?? "").replace("Bearer ", "");
    const context = action.context;
    const drawn = this.screens.get(action.name);
    if (drawn !== undefined) return { body: drawn };
    const fails = this.fails.get(action.name);
    if (fails !== undefined) return fails;
    switch (action.name) {
      case "screen:auth.sign-in":
        return { body: signInScreen };
      case "auth.sign_in": {
        if (context["email"] !== this.email || context["password"] !== PASSWORD) {
          return this.#refused(401, "identity.bad_credentials");
        }
        const next = `${this.options.key}-token-${++this.#given}`;
        if (this.options.secondStep === true) {
          this.#waiting.add(next);
          return { body: { token: next, next: "auth.second-step" } };
        }
        this.sessions.add(next);
        return { body: { token: next, user: { email: this.email } } };
      }
      case "screen:auth.second-step":
        return this.#waiting.has(token)
          ? { body: secondStepScreen }
          : this.#refused(401, "identity.no_session");
      case "auth.second_step": {
        if (!this.#waiting.has(token)) return this.#refused(401, "identity.no_session");
        if (context["code"] !== CODE) return this.#refused(401, "identity.wrong_second_step_code");
        const session = `${this.options.key}-token-${++this.#given}`;
        this.sessions.add(session);
        return { body: { token: session, user: { email: this.email } } };
      }
    }
    if (!this.sessions.has(token)) return this.#refused(401, "identity.no_session");
    const key = request.headers["idempotency-key"];
    const answers = this.answers.get(action.name);
    if (answers !== undefined) return { body: answers(context) };
    const write = this.writes.get(action.name);
    if (write !== undefined) return this.#write(action.name, context, key, () => write(context));
    switch (action.name) {
      case "shell.describe":
        return {
          body: {
            person: { email: this.email, role: "owner" },
            ...(context["reads"] === true && this.describes === "reads"
              ? { reads: [...this.reads, ...this.answers.keys()] }
              : {}),
          },
        };
      case "auth.sign_out":
        this.sessions.delete(token);
        return { body: null };
      case "screen:partners.list": {
        const { rows, nextCursor } = this.page({});
        const more =
          nextCursor === null
            ? {}
            : { _more: { partners: { action: "partners.list", input: { limit: this.#page }, cursor: nextCursor } } };
        return { body: this.#with(listScreen, () => ({ partners: rows, ...more })) };
      }
      case "partners.list":
        return { body: this.page(context) };
      case "screen:partners.partner": {
        const row = this.rows.find((each) => each["id"] === context["id"]);
        if (row === undefined) return this.#refused(404, "partners.not_found");
        return { body: this.#with(recordScreen, (model) => ({ ...model, partner: row })) };
      }
      case "partners.archive": {
        const row = this.rows.find((each) => each["id"] === context["id"]);
        if (row === undefined) return this.#refused(400, "action.bad_input");
        return this.#write(action.name, context, key, () => {
          row["archived"] = true;
          return row;
        });
      }
    }
    return this.#refused(404, "action.unknown");
  }
}

/** A screen with these parts, the first of them its root, over this data. */
export function screen(name: string, parts: readonly Row[], model: Row = {}): readonly unknown[] {
  const surfaceId = name.slice("screen:".length);
  return [
    { version: "1.0", createSurface: { surfaceId, catalogId: "tech.yerly.xlarge/v1" } },
    {
      version: "1.0",
      updateComponents: {
        surfaceId,
        components: parts.map((part, n) => (n === 0 ? { ...part, id: "root" } : part)),
      },
    },
    { version: "1.0", updateDataModel: { surfaceId, path: "/", value: model } },
  ];
}

/** The phone's safe, standing in for the Keychain and the Keystore. It outlives
 *  an app that is opened again, and an app that is removed. */
export class FakeSafe {
  readonly items = new Map<string, string>();
  /** How often something was put in. */
  kept = 0;
  /** How often the app's window was asked to be left out of the open apps. */
  secured = 0;
  /** What it answers instead of doing what it is asked. It quotes what it was
   *  given, which is the worst a safe could do. */
  refuses: "nothing" | "to read" | "to keep" | "to remove" | "everything" = "nothing";

  readonly #does = <T>(asked: readonly unknown[], how: string, work: () => T): T => {
    if (this.refuses === "everything" || this.refuses === how) {
      throw new Error(`the safe refused ${asked.join(" ")}`);
    }
    return work();
  };

  /** `open`'s `modules`: this safe in the place of the native one. */
  readonly modules = {
    "phone-safe": {
      "Safe.read": (name: string) => this.#does([name], "to read", () => this.items.get(name) ?? null),
      "Safe.keep": (name: string, value: string) =>
        this.#does([name, value], "to keep", () => {
          this.kept += 1;
          this.items.set(name, value);
        }),
      "Safe.remove": (name: string) =>
        this.#does([name], "to remove", () => void this.items.delete(name)),
      "Safe.clear": () => this.#does([], "to remove", () => this.items.clear()),
      "Safe.leaveOutOfBackup": () => undefined,
      "Safe.leaveOutOfRecents": () => {
        this.secured += 1;
      },
    },
  };
}

/** The network a test's app has: these servers, and nobody else. */
export function network(
  ...servers: readonly FakeServer[]
): Record<string, (request: StubRequest) => StubResponse> {
  const answer = (request: StubRequest): StubResponse => {
    const { origin, hostname } = new URL(request.url);
    const server = servers.find(
      (each) =>
        each.origin === origin ||
        (each.options.domain !== undefined && hostname.endsWith(`.${each.options.domain}`)),
    );
    return (
      server?.answer(request) ?? {
        error: "io: failed to lookup address information: nodename nor servname provided, or not known",
      }
    );
  };
  return { "GET *": answer, "POST *": answer };
}
