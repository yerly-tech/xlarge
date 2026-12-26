/** Where a server is and which of its workspaces a person means. */
export interface Place {
  /** `https://host` or `https://host:port`, never with a path. */
  readonly origin: string;
  /** The workspace's key: lower case letters, digits and `_`. */
  readonly key: string;
}

export type Address = { readonly origin: string } | { readonly refused: "address" | "https" };

/** A host's name or number, and its port if it has one: nothing else. */
const PLAIN = /^([^\s/?#@\\:%[\]]+|\[[0-9a-f:.]+\])(?::(\d{1,5}))?$/i;
const LABEL = /^[a-z0-9_]([a-z0-9_-]{0,61}[a-z0-9_])?$/;
const NUMBER = /^\d+(\.\d+){3}$|^\[/;

/**
 * The origin in what a person typed: `erp.example.com`, `https://erp.example.com/`.
 * Only https. Whatever else an address may carry (a name and password, a path,
 * a question, a mark, a dot at its end) is refused rather than dropped, because
 * it is not the address the person thinks it is.
 */
export function readAddress(typed: string): Address {
  const text = typed.trim();
  const scheme = /^([a-z][a-z0-9+.-]*):\/\//i.exec(text)?.[1];
  if (scheme?.toLowerCase() === "http") return { refused: "https" };
  if (scheme !== undefined && scheme.toLowerCase() !== "https") return { refused: "address" };
  const rest = (scheme === undefined ? text : text.slice(scheme.length + 3)).replace(/\/$/, "");
  const [, host = "", port] = PLAIN.exec(rest) ?? [];
  const url = URL.parse(`https://${host}${port === undefined ? "" : `:${port}`}`);
  // `http:80` is a scheme and a port, and no server's name.
  if (host === "" || url === null || Number(port ?? 1) === 0 || /^https?$/i.test(host)) {
    return { refused: "address" };
  }
  // A number written some other way is read as an address nobody typed.
  if (NUMBER.test(url.hostname)) {
    if (!host.startsWith("[") && url.hostname !== host) return { refused: "address" };
  } else if (url.hostname.length > 253 || !url.hostname.split(".").every((each) => LABEL.test(each))) {
    return { refused: "address" };
  }
  return { origin: `https://${url.host}` };
}

/** The key a person typed. A host carries its `_` as `-`, so both are read. */
export function readKey(typed: string): string | null {
  const key = typed.trim().toLowerCase().replaceAll("-", "_");
  return /^[a-z0-9][a-z0-9_]{0,62}$/.test(key) ? key : null;
}

/** A key as a part of a host's name. */
const label = (key: string): string => key.replaceAll("_", "-");

/** The address a server that names its workspaces by host answers a key at.
 *  `null` where there is none: a number and a name of one part have no names
 *  under them, and a name has its lengths. */
export function hostOf(place: Place): string | null {
  const { hostname, host } = new URL(place.origin);
  if (NUMBER.test(hostname) || !hostname.includes(".")) return null;
  const name = label(place.key);
  if (!LABEL.test(name) || name.length + 1 + hostname.length > 253) return null;
  return `https://${name}.${host}`;
}

/** Whether an address is already the key's own under a server's name. */
export const isOwnHost = (place: Place): boolean =>
  new URL(place.origin).hostname.startsWith(`${label(place.key)}.`);
