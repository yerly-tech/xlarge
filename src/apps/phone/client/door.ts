import type { Place } from "./address";
import { NetFault, type Ask } from "./net";
import { MEDIA_TYPE, PROTOCOL_VERSION, isObject, refusalOf, type Json, type Refusal } from "./protocol";
import { digest } from "./unresolved";
import type { Names, SessionVault } from "./vault";
import { learnt, newKey, outcomeOf, withRetryKey, type Outcome } from "../../web/src/write-key";

/** A file of the server's by its id, which is what a record holds. */
const FILE_ID = /^[\w-]+$/;
const FILES = "/api/v1/files/";

/** What is drawn as a picture. A drawing in SVG is a document, which may name
 *  other addresses, so it is none. */
const PICTURE = /^image\/(png|jpeg|gif|webp)$/;
const PICTURE_INSIDE = /^data:image\/(png|jpeg|gif|webp);base64,[a-z0-9+/=]*$/i;

/** More than a photograph of a phone's own camera takes. */
const PICTURE_BYTES = 20 * 1024 * 1024;

/** How many pictures are asked for at once, so a page of them does not fill the
 *  phone's memory with what is on its way. */
const PICTURES_AT_ONCE = 4;

/** A body of at most `most` bytes; one that goes on is let go of there. */
async function upTo(most: number, response: Response): Promise<Uint8Array | null> {
  const reader = response.body?.getReader();
  if (reader === undefined) return new Uint8Array();
  const parts: Uint8Array[] = [];
  let length = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    length += value.length;
    if (length > most) {
      void reader.cancel().catch(() => undefined);
      return null;
    }
    parts.push(value);
  }
  const whole = new Uint8Array(length);
  let at = 0;
  for (const part of parts) {
    whole.set(part, at);
    at += part.length;
  }
  return whole;
}

function base64(bytes: Uint8Array): string {
  let text = "";
  // A multiple of three, so that no part but the last one is padded.
  for (let at = 0; at < bytes.length; at += 24_576) {
    text += btoa(String.fromCharCode(...bytes.subarray(at, at + 24_576)));
  }
  return text;
}

export type Answer =
  | { readonly kind: "screen"; readonly messages: readonly unknown[] }
  | { readonly kind: "record"; readonly record: Json; readonly outcome: Outcome }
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
  /** Who sends in this session, and whether the safe has it so. */
  #names: Names = {};
  #isNoted = true;
  #pictures = 0;
  readonly #next: (() => void)[] = [];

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
    const { token = null, ...names } = kept ?? {};
    this.#begin(token, names);
    return this.signedIn ? "in" : "out";
  }

  #begin(token: string | null, names: Names = {}): void {
    this.#token = token;
    this.#names = names;
    this.#isNoted = true;
  }

  /** A session: whether it is kept for the next time the app opens. */
  async keep(token: string): Promise<boolean> {
    this.#begin(token);
    return this.#vault.keep(this.place, token);
  }

  /** The session this door has, offered to the safe again. */
  async keepAgain(): Promise<boolean> {
    return this.#token === null || this.#vault.keep(this.place, this.#token, this.#names);
  }

  get names(): Names {
    return this.#names;
  }

  /** The server has said whose the session is. Kept with it, as a digest. */
  async named(email: string): Promise<void> {
    const token = this.#token;
    const person = await digest(email);
    if (token === null || token !== this.#token || person === this.#names.person) return;
    this.#names = { ...this.#names, person };
    this.#isNoted = false;
    // Nobody waits for the safe; what it refuses is offered with the next write.
    void this.#note();
  }

  /** Who sends in this session, after the app was closed too: the person the
   *  server said last, and before it said one, the session by its own name. */
  async sender(): Promise<string> {
    if (this.#names.person === undefined && this.#names.own === undefined) {
      this.#names = { own: newKey() };
      this.#isNoted = false;
    }
    const { person, own } = this.#names;
    if (!this.#isNoted) await this.#note();
    return person ?? own!;
  }

  async #note(): Promise<void> {
    const names = this.#names;
    if (this.#token === null) return;
    const noted = await this.#vault.name(this.place, this.#token, names);
    if (names === this.#names) this.#isNoted = noted;
  }

  /** A sign-in that waits for its second step: held, never written down. */
  hold(token: string): void {
    this.#begin(token);
  }

  /** Lets go of what `hold` was given. What the safe has stays there. */
  letGo(): void {
    this.#begin(null);
  }

  async forget(): Promise<void> {
    this.#begin(null);
    await this.#vault.forget(this.place);
  }

  /** Forgets the session here, and gives it once more, to tell the server. */
  async leave(): Promise<string | null> {
    let token = this.#token;
    this.#begin(null);
    if (token === null) {
      const kept = await this.#vault.read(this.place);
      token = kept === "refused" ? null : (kept?.token ?? null);
    }
    await this.#vault.forget(this.place);
    return token;
  }

  /** Tells the server that a session is over. When nobody hears it, the
   *  session runs out there; this phone has forgotten it. */
  async over(token: string): Promise<void> {
    try {
      await this.#send({ name: "auth.sign_out", context: {} }, token);
    } catch (error) {
      if (!(error instanceof NetFault)) throw error;
    }
  }

  #headers(token = this.#token): Record<string, string> {
    return {
      "content-type": MEDIA_TYPE,
      "x-xl-language": this.#language(),
      ...(token === null ? {} : { authorization: `Bearer ${token}` }),
    };
  }

  send(sent: Sent): Promise<Answer> {
    return this.#send(sent, this.#token);
  }

  async #send(sent: Sent, token: string | null): Promise<Answer> {
    const headers = this.#headers(token);
    const ask = () => this.#ask(`${this.place.origin}/api/v1/action`, {
      method: "POST",
      headers: sent.key === undefined ? headers : withRetryKey(headers, sent.key),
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
    const response = await ask();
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
    const outcome = sent.key === undefined ? outcomeOf(response) : await learnt(response, ask);
    return { kind: "record", record: isObject(body) ? body : {}, outcome };
  }

  /**
   * A picture a screen names, as a `data:` URL, or `null` where there is none
   * to draw. Only this server is asked, with every rule of the door, and the
   * session goes only to where the server keeps its files: a picture of another
   * host would tell that host who reads which screen, and when.
   */
  async picture(source: string): Promise<string | null> {
    if (PICTURE_INSIDE.test(source)) return source;
    const url = URL.parse(FILE_ID.test(source) ? FILES + source : source, `${this.place.origin}/`);
    if (url === null || url.origin !== this.place.origin || url.username + url.password !== "") {
      return null;
    }
    const file = url.pathname.startsWith(FILES) && FILE_ID.test(url.pathname.slice(FILES.length));
    if (this.#pictures < PICTURES_AT_ONCE) this.#pictures += 1;
    else await new Promise<void>((go) => void this.#next.push(go));
    try {
      const token = file ? this.#token : null;
      const response = await this.#ask(url.href, {
        headers: token === null ? {} : { authorization: `Bearer ${token}` },
      });
      const type = (response.headers.get("content-type") ?? "").split(";")[0]!.trim().toLowerCase();
      if (!response.ok || !PICTURE.test(type)) return null;
      if (Number(response.headers.get("content-length") ?? 0) > PICTURE_BYTES) return null;
      const bytes = await upTo(PICTURE_BYTES, response);
      return bytes === null ? null : `data:${type};base64,${base64(bytes)}`;
    } catch {
      return null;
    } finally {
      const next = this.#next.shift();
      if (next === undefined) this.#pictures -= 1;
      else next();
    }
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
