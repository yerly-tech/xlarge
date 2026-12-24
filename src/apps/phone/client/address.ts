/** Where a server is and which of its workspaces a person means. */
export interface Place {
  /** `https://host` or `https://host:port`, never with a path. */
  readonly origin: string;
  /** The workspace's key: lower case letters, digits and `_`. */
  readonly key: string;
}

export type Address = { readonly origin: string } | { readonly refused: "address" | "https" };

/**
 * The origin in what a person typed: `erp.example.com`, `https://erp.example.com/`.
 * Only https. A name and password in the address, or a path, is refused rather
 * than dropped, because it is not the address the person thinks it is.
 */
export function readAddress(typed: string): Address {
  const text = typed.trim();
  if (text === "" || /\s/.test(text)) return { refused: "address" };
  const scheme = /^([a-z][a-z0-9+.-]*):\/\//i.exec(text)?.[1]?.toLowerCase();
  if (scheme !== undefined && scheme !== "https") {
    return { refused: scheme === "http" ? "https" : "address" };
  }
  const url = URL.parse(scheme === undefined ? `https://${text}` : text);
  if (url === null || url.hostname === "" || url.username !== "" || url.password !== "") {
    return { refused: "address" };
  }
  if (url.pathname !== "/" || url.search !== "" || url.hash !== "") return { refused: "address" };
  return { origin: `https://${url.host}` };
}

/** The key a person typed. A host carries its `_` as `-`, so both are read. */
export function readKey(typed: string): string | null {
  const key = typed.trim().toLowerCase().replaceAll("-", "_");
  return /^[a-z0-9][a-z0-9_]{0,62}$/.test(key) ? key : null;
}

/** The address a server that names its workspaces by host answers a key at. */
export function hostOf(place: Place): string {
  const url = new URL(place.origin);
  return `https://${place.key.replaceAll("_", "-")}.${url.host}`;
}
