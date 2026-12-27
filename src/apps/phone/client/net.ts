/** Why a request got no usable answer, as the person is told it. */
export type Fault =
  /** Nobody is at this address, or whoever is there is not our server. */
  | "address"
  /** The server's certificate is not valid. */
  | "certificate"
  /** The address is right and nothing answers there now. */
  | "off"
  /** The phone has no connection. */
  | "offline"
  /** The server asks to be asked later. */
  | "busy"
  /** It answered, and not with what was asked for. */
  | "answer";

export class NetFault extends Error {
  readonly fault: Fault;
  /** Whether nothing of the request can have reached the server. */
  readonly unsent: boolean;
  constructor(fault: Fault, unsent = false) {
    super(fault);
    this.name = "NetFault";
    this.fault = fault;
    this.unsent = unsent;
  }
}

/** How long a request may take before the server counts as off. */
export const WAIT_MS = 30_000;

/**
 * nsh 0.10.1 gives a failed request no code, only the platform's sentence, so
 * the sentence is read. The first of each list was measured on macOS; the
 * others are the names Apple's and Android's own network layers use.
 */
const CERTIFICATE = /certificate|\bcert\b|trust anchor|SSLHandshake|SSLPeerUnverified|-120[0-6]\b/i;
const NOT_THERE =
  /lookup address|nodename nor servname|hostname could not be found|UnknownHost|resolve host|-1003\b|InvalidContentType|redirect is "error"/i;
const NO_LINE =
  /network is (unreachable|down)|appears to be offline|not connected to the internet|-1009\b/i;

export function faultOf(error: unknown, online: boolean): Fault {
  if (!online) return "offline";
  const text = error instanceof Error ? `${error.name} ${error.message}` : String(error);
  if (CERTIFICATE.test(text)) return "certificate";
  if (NO_LINE.test(text)) return "offline";
  if (NOT_THERE.test(text)) return "address";
  return "off";
}

/** No connection was made, so nothing was sent on one. */
const NO_CONNECTION =
  /lookup address|nodename nor servname|hostname could not be found|UnknownHost|resolve host|-1003\b|connection refused|ECONNREFUSED|ConnectException|-1004\b|InvalidContentType/i;

/** Whether a request that failed can be said not to have been sent. When the
 *  phone's line went away meanwhile, or nobody answered in time, it cannot. */
export function neverLeft(error: unknown, onlineBefore: boolean): boolean {
  const text = error instanceof Error ? `${error.name} ${error.message}` : String(error);
  return (
    CERTIFICATE.test(text) || NO_CONNECTION.test(text) || (!onlineBefore && NO_LINE.test(text))
  );
}

export interface Ask {
  (url: string, init: RequestInit): Promise<Response>;
}

/**
 * One request. A redirect is refused: the next address would be one the person
 * did not name, and a password in the body would go with it.
 */
export function asker(online: () => boolean, waitMs: number = WAIT_MS): Ask {
  return async (url, init) => {
    const onlineBefore = online();
    let response: Response;
    try {
      response = await fetch(url, {
        ...init,
        redirect: "error",
        credentials: "omit",
        cache: "no-store",
        signal: AbortSignal.timeout(waitMs),
      });
    } catch (error) {
      throw new NetFault(faultOf(error, online()), neverLeft(error, onlineBefore));
    }
    // A proxy in front of a server that is down answers these for it. The
    // server's own refusals carry a code and are read by the caller.
    if (response.status === 502 || response.status === 504) throw new NetFault("off");
    return response;
  };
}
