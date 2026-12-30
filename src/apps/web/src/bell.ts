// The bell's stream.
//
// A ticket is spent the moment it is used, so a stream that dies must ask for
// a new one. Until that ticket arrives, opening the bell still asks
// `notify.list`: the list can be filled by hand while live notices wait.

/** How long a dead bell waits before it asks for a new ticket. The follow stream waits the same. */
export const BELL_AGAIN_AFTER_MS = 5000;

export type BellSource = {
  close(): void;
  addEventListener(kind: string, listener: (event: Event) => void): void;
};

export type BellHooks = {
  hasToken(): boolean;
  ticket(): Promise<{ ticket?: unknown } | null>;
  open(ticket: string): BellSource;
  /** `notify.list`. Installed as the bell's refresh even when the ticket fails. */
  list(): void;
  onNotice(data: string): void;
  setRefresh(list: () => void): void;
  later(waitMs: number, run: () => void): void;
  /** Close this stream when the page goes away. */
  own?(source: BellSource): void;
  current(): BellSource | null;
  replace(source: BellSource | null): void;
};

/** Open the bell's stream. A failed ticket still points refresh at `list`.
 *  A stream that errors is closed, and a new ticket is asked after the wait. */
export async function listenBell(hooks: BellHooks): Promise<void> {
  if (!hooks.hasToken()) return;
  const unread = () => {
    hooks.list();
  };
  hooks.setRefresh(unread);
  let ticket: { ticket?: unknown } | null = null;
  try {
    ticket = await hooks.ticket();
  } catch {
    ticket = null;
  }
  const again = () => {
    hooks.later(BELL_AGAIN_AFTER_MS, () => {
      if (hooks.hasToken() && hooks.current() === null) void listenBell(hooks);
    });
  };
  // A spent ticket cannot reopen a stream. The database can still be
  // down when we ask for the next ticket.
  if (!hooks.hasToken()) return;
  if (ticket === null) {
    again();
    return;
  }
  const name = ticket.ticket;
  if (typeof name !== "string" || name === "") return;
  hooks.current()?.close();
  const opened = hooks.open(name);
  hooks.replace(opened);
  opened.addEventListener("notification", (event) => {
    if (hooks.current() !== opened || !hooks.hasToken()) return;
    const data = (event as MessageEvent).data;
    if (typeof data === "string") hooks.onNotice(data);
  });
  unread();
  opened.addEventListener("open", () => {
    if (hooks.current() === opened && hooks.hasToken()) unread();
  });
  hooks.setRefresh(unread);
  opened.addEventListener("error", () => {
    if (hooks.current() !== opened) return;
    opened.close();
    hooks.replace(null);
    again();
  });
  hooks.own?.(opened);
}
