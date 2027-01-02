/** The wire's own words, as src/catalog/src/lib.rs has them. */
export const PROTOCOL_VERSION = "1.0";
export const MEDIA_TYPE = "application/a2ui+json";
/** Our catalog, whatever its version. */
export const CATALOG = "tech.yerly.xlarge/";
export const CATALOG_ID = `${CATALOG}v1`;
/** `/_more/<rows key>` holds the action, its input and the cursor of a list
 *  that has more rows than it sent. */
export const MORE = "_more";

/** A refusal: a code, never a sentence. */
export interface Refusal {
  readonly code: string;
  readonly params?: Readonly<Record<string, string>>;
}

export type Json = Readonly<Record<string, unknown>>;

export function isObject(value: unknown): value is Json {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function refusalOf(body: unknown): Refusal | null {
  if (!isObject(body) || typeof body["code"] !== "string") return null;
  const params: Record<string, string> = {};
  if (isObject(body["params"])) {
    for (const [name, value] of Object.entries(body["params"])) {
      if (typeof value === "string") params[name] = value;
    }
  }
  return { code: body["code"], params };
}
