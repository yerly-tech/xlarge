/**
 * Whether an address is our server and a key is a workspace of it, asked before
 * either is kept. Both questions are ones the door answers to a stranger; no
 * person's name, password or token goes with them.
 */

import { hostOf, type Place } from "./address";
import { NetFault, type Ask, type Fault } from "./net";
import { CATALOG_ID, MEDIA_TYPE, PROTOCOL_VERSION } from "./protocol";

export type Checked = { readonly place: Place } | { readonly refused: Fault | "key" };

type Named = "yes" | "no" | "by-host";

const text = (value: string): string => `<param><value><string>${value}</string></value></param>`;

/** `authenticate` with a key and nobody's name: `false` when the key is this
 *  address's workspace, a fault that says so when it is not. */
async function named(ask: Ask, place: Place): Promise<Named> {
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
    if (/<boolean>0<\/boolean>/.test(body)) return "yes";
    throw new NetFault("address");
  }
  if (fault === "xmlrpc.wrong_database") return "no";
  if (fault === "workspace.unknown") return "by-host";
  throw new NetFault("address");
}

/** The sign-in screen opens a surface of the catalog this app draws. */
async function isOurs(ask: Ask, origin: string): Promise<boolean> {
  const response = await ask(`${origin}/api/v1/action`, {
    method: "POST",
    headers: { "content-type": MEDIA_TYPE },
    body: JSON.stringify({
      version: PROTOCOL_VERSION,
      action: { name: "screen:auth.sign-in", surfaceId: "", context: {} },
    }),
  });
  if (!response.ok) return false;
  try {
    const messages: unknown = await response.json();
    return (
      Array.isArray(messages) &&
      messages.some(
        (message) =>
          message?.version === PROTOCOL_VERSION && message?.createSurface?.catalogId === CATALOG_ID,
      )
    );
  } catch {
    return false;
  }
}

export async function check(ask: Ask, asked: Place): Promise<Checked> {
  try {
    let place = asked;
    let answer = await named(ask, place);
    if (answer === "by-host") {
      // The server names its workspaces by host, and this address is none.
      place = { origin: hostOf(asked), key: asked.key };
      try {
        answer = await named(ask, place);
      } catch (error) {
        // The server is there; a name under it that nobody answers is no key.
        if (error instanceof NetFault && error.fault === "address") return { refused: "key" };
        throw error;
      }
    }
    if (answer !== "yes") return { refused: "key" };
    return (await isOurs(ask, place.origin)) ? { place } : { refused: "address" };
  } catch (error) {
    if (error instanceof NetFault) return { refused: error.fault };
    throw error;
  }
}
