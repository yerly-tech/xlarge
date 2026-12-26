/**
 * Whether an address is our server and a key is a workspace of it, asked before
 * either is kept. Whose server it is comes first: the key says who somebody
 * works for, and goes to nobody else. Both questions are ones the door answers
 * to a stranger; no person's name, password or token goes with them.
 */

import { hostOf, isOwnHost, type Place } from "./address";
import { NetFault, type Ask, type Fault } from "./net";
import { CATALOG_ID, MEDIA_TYPE, PROTOCOL_VERSION, refusalOf } from "./protocol";

export type Checked =
  | { readonly place: Place }
  /** `by_name`: our server, which knows its workspaces by host, at an address
   *  that has no names under it. */
  | { readonly refused: Fault | "key" | "by_name" };

const text = (value: string): string => `<param><value><string>${value}</string></value></param>`;

/** Whether a key is this address's workspace: `authenticate` with it and nobody's
 *  name is answered `false` when it is, and with a fault when it is not. */
async function named(ask: Ask, place: Place): Promise<boolean> {
  const response = await ask(`${place.origin}/xmlrpc/2/common`, {
    method: "POST",
    headers: { "content-type": "text/xml" },
    body:
      '<?xml version="1.0"?><methodCall><methodName>authenticate</methodName>' +
      `<params>${text(place.key)}${text("")}${text("")}</params></methodCall>`,
  });
  if (response.status === 429 || response.status === 503) throw new NetFault("busy");
  const body = await response.text();
  if (!response.ok || !body.includes("<methodResponse>")) throw new NetFault("address");
  const fault = /<name>faultString<\/name><value><string>([^<]*)</.exec(body)?.[1];
  if (fault === undefined) {
    if (/<boolean>0<\/boolean>/.test(body)) return true;
    throw new NetFault("address");
  }
  if (fault === "xmlrpc.wrong_database" || fault === "workspace.unknown") return false;
  throw new NetFault("address");
}

/** Whose server is at an address: ours when its sign-in screen opens a surface
 *  of the catalog this app draws, ours by host when it says that it has no
 *  workspace of this name. */
async function whose(ask: Ask, origin: string): Promise<"ours" | "ours by host" | "another's"> {
  const response = await ask(`${origin}/api/v1/action`, {
    method: "POST",
    headers: { "content-type": MEDIA_TYPE },
    body: JSON.stringify({
      version: PROTOCOL_VERSION,
      action: { name: "screen:auth.sign-in", surfaceId: "", context: {} },
    }),
  });
  if (response.status === 429 || response.status === 503) throw new NetFault("busy");
  let body: unknown;
  try {
    body = await response.json();
  } catch {
    return "another's";
  }
  if (!response.ok) {
    return refusalOf(body)?.code === "workspace.unknown" ? "ours by host" : "another's";
  }
  return Array.isArray(body) &&
    body.some(
      (message) =>
        message?.version === PROTOCOL_VERSION && message?.createSurface?.catalogId === CATALOG_ID,
    )
    ? "ours"
    : "another's";
}

/** The address of a key under the name of a server that is ours. */
async function byHost(ask: Ask, asked: Place): Promise<Checked> {
  if (isOwnHost(asked)) return { refused: "key" };
  const origin = hostOf(asked);
  if (origin === null) return { refused: "by_name" };
  try {
    return (await whose(ask, origin)) === "ours"
      ? { place: { origin, key: asked.key } }
      : { refused: "key" };
  } catch (error) {
    // The server is there; a name under it that nobody answers is no key.
    if (error instanceof NetFault && error.fault === "address") return { refused: "key" };
    throw error;
  }
}

export async function check(ask: Ask, asked: Place): Promise<Checked> {
  try {
    const found = await whose(ask, asked.origin);
    if (found === "another's") return { refused: "address" };
    const at = found === "ours" ? { place: asked } : await byHost(ask, asked);
    if ("place" in at && !(await named(ask, at.place))) return { refused: "key" };
    return at;
  } catch (error) {
    if (error instanceof NetFault) return { refused: error.fault };
    throw error;
  }
}
