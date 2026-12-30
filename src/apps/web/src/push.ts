// Ask this browser to be told when a notice is raised (spec 178, B47).
// The page asks for the signing public key, the browser subscribes, and the
// subscription is stored for the person who is signed in.

import { toServer } from "./door";
import { request } from "./request";
import { headers, token } from "./session";

export type PushAnswer = "done" | "refused" | "unsupported" | "failed";

/** Turn on Web Push for this browser, or say why it did not. */
export async function subscribeHere(): Promise<PushAnswer> {
  if (!("serviceWorker" in navigator) || !("PushManager" in window) || !("Notification" in window)) {
    return "unsupported";
  }
  const session = token();
  try {
    const permission = await Notification.requestPermission();
    if (permission !== "granted") return "refused";
    if (session !== token()) return "failed";
    const prepared = await ask("notify.prepare_push", {});
    const publicKey = prepared?.publicKey;
    if (typeof publicKey !== "string" || publicKey.length === 0) return "failed";
    const registration = await navigator.serviceWorker.register("/push-sw.js");
    const subscription = await registration.pushManager.subscribe({
      userVisibleOnly: true,
      applicationServerKey: decodeBase64Url(publicKey),
    });
    const json = subscription.toJSON();
    const endpoint = json.endpoint;
    const p256dh = json.keys?.p256dh;
    const auth = json.keys?.auth;
    if (!endpoint || !p256dh || !auth) return "failed";
    if (session !== token()) return "failed";
    const saved = await ask("notify.subscribe", { endpoint, p256dh, auth });
    return saved?.subscribed === true ? "done" : "failed";
  } catch {
    return "failed";
  }
}

async function ask(action: string, context: unknown): Promise<Record<string, unknown> | null> {
  try {
    const response = await request(toServer("/api/v1/action"), {
      method: "POST",
      headers: headers(),
      body: JSON.stringify({ surfaceId: "", action, context }),
    });
    if (!response.ok) return null;
    return (await response.json()) as Record<string, unknown>;
  } catch {
    return null;
  }
}

function decodeBase64Url(value: string): Uint8Array<ArrayBuffer> {
  const padded = value.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((value.length + 3) % 4);
  const raw = atob(padded);
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i += 1) bytes[i] = raw.charCodeAt(i);
  return bytes;
}
