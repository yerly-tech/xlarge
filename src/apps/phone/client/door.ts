import type { Place } from "./address";
import { NetFault, type Ask } from "./net";
import { MEDIA_TYPE, PROTOCOL_VERSION, isObject, refusalOf, type Json, type Refusal } from "./protocol";
import type { SessionVault } from "./vault";
import { withRetryKey } from "../../web/src/write-key";

export type Answer =
  | { readonly kind: "screen"; readonly messages: readonly unknown[] }
  | { readonly kind: "record"; readonly record: Json }
  | { readonly kind: "refused"; readonly status: number; readonly refusal: Refusal };

export interface Sent {
  readonly name: string;
  readonly context: Json;
  readonly surfaceId?: string;
  readonly source?: string;
  /** A write's retry key: the server does what one key names once. */
  readonly key?: string;
}

/**
 * One server, and the session it gave. Every request goes to `place.origin`,
 * which is fixed for the life of the object, so a token cannot reach another
 * server: a second server is a second `Door`.
 */
export class Door {
  readonly place: Place;
  readonly #ask: Ask;
  readonly #vault: SessionVault;
  readonly #language: () => string;
  #token: string | null = null;

  constructor(place: Place, ask: Ask, vault: SessionVault, language: () => string) {
    this.place = place;
    this.#ask = ask;
    this.#vault = vault;
    this.#language = language;
  }

  get signedIn(): boolean {
    return this.#token !== null;
  }

  /** The session of before: whether there is one, or that the safe refused. */
  async resume(): Promise<"in" | "out" | "refused"> {
    const kept = await this.#vault.read(this.place);
    if (kept === "refused") return "refused";
    this.#token = kept?.token ?? null;
    return this.signedIn ? "in" : "out";
  }

  /** A session: whether it is kept for the next time the app opens. */
  async keep(token: string): Promise<boolean> {
    this.#token = token;
    return this.#vault.keep(this.place, token);
  }

  /** The session this door has, offered to the safe again. */
  async keepAgain(): Promise<boolean> {
    return this.#token === null || this.#vault.keep(this.place, this.#token);
  }

  /** A sign-in that waits for its second step: held, never written down. */
  hold(token: string): void {
    this.#token = token;
  }

  /** Lets go of what `hold` was given. What the safe has stays there. */
  letGo(): void {
    this.#token = null;
  }

  async forget(): Promise<void> {
    this.#token = null;
    await this.#vault.forget(this.place);
  }

  #headers(): Record<string, string> {
    return {
      "content-type": MEDIA_TYPE,
      "x-xl-language": this.#language(),
      ...(this.#token === null ? {} : { authorization: `Bearer ${this.#token}` }),
    };
  }

  async send(sent: Sent): Promise<Answer> {
    const response = await this.#ask(`${this.place.origin}/api/v1/action`, {
      method: "POST",
      headers: sent.key === undefined ? this.#headers() : withRetryKey(this.#headers(), sent.key),
      body: JSON.stringify({
        version: PROTOCOL_VERSION,
        action: {
          name: sent.name,
          surfaceId: sent.surfaceId ?? "",
          sourceComponentId: sent.source ?? "",
          timestamp: new Date().toISOString(),
          context: sent.context,
        },
      }),
    });
    let body: unknown;
    try {
      body = await response.json();
    } catch {
      // A page where an answer belongs: something else stands at the address.
      throw new NetFault(response.status >= 500 ? "off" : "address");
    }
    if (!response.ok) {
      const refusal = refusalOf(body);
      if (refusal !== null) return { kind: "refused", status: response.status, refusal };
      throw new NetFault(response.status === 429 || response.status === 503 ? "busy" : "off");
    }
    if (Array.isArray(body)) return { kind: "screen", messages: body };
    return { kind: "record", record: isObject(body) ? body : {} };
  }

  /** The words a screen is written in, by code, and the screens they cover. */
  async words(screen: string): Promise<{
    readonly words: Readonly<Record<string, string>>;
    readonly covers: readonly string[];
  }> {
    const response = await this.#ask(
      `${this.place.origin}/api/v1/i18n/${this.#language()}?screen=${encodeURIComponent(screen)}`,
      { headers: this.#headers() },
    );
    if (!response.ok) throw new NetFault(response.status === 429 ? "busy" : "off");
    try {
      return {
        words: (await response.json()) as Record<string, string>,
        covers: (response.headers.get("x-xl-screens") ?? "").split(",").map((name) => name.trim()),
      };
    } catch {
      throw new NetFault("address");
    }
  }
}
