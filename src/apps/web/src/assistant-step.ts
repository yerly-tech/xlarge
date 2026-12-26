import { createSignal } from "solid-js";
import type { AppError } from "./protocol";

export type ReviewColumn = { label?: string; format?: string; lookup?: string };

export type ReviewStep = {
  action: string;
  outcome: string;
  company?: string;
  companyName?: string;
  reviewKey?: string;
  /** Why the card cannot be pressed, as a dictionary code. */
  blocked?: string;
  input: Record<string, unknown>;
  opensAfter?: { screen: string; field: string };
  preview?: Record<string, ReviewField>;
};

/** One field of a card. `records` names, by id, the records whose ids are in
 *  `value` as they will be stored: an explanation beside it, never the value.
 *  `unknown` marks a field the action does not have. */
export type ReviewField = ReviewColumn & {
  value: unknown;
  currency?: string;
  columns?: Record<string, ReviewColumn>;
  records?: Record<string, string>;
  unknown?: boolean;
};

export type ReviewRequest = {
  key?: string;
  /** The answer and, when the door said the write waits for another person,
   *  the request it waits for. When the door said the answer is a repeat's,
   *  what became of the first press. Nothing in the answer itself says either. */
  receive: (result: Record<string, unknown>, approval?: string, repeat?: string) => void;
};
export type SendStep = (
  action: string,
  context?: unknown,
  after?: string,
  from?: string,
  refused?: (error: AppError) => void,
  review?: ReviewRequest,
) => Promise<boolean>;

const empty = (value: unknown) => value == null || value === "";

/** The fields there is something to say about: those with a value and, where
 *  the write changes a record, those it empties. One not given is left out. */
export function presentFields(input: object, clears = false): [string, unknown][] {
  return Object.entries(input).filter(([, value]) => !empty(value) || (clears && value !== undefined));
}

/** A field given empty is removed by the write, unless the write makes a new
 *  record: there it was only left blank. */
export function clearsFields(action?: string): boolean {
  return !!action && !/\.(create|add|record)(_|$)/.test(action);
}

/** The door's header on the answer of a write that was asked for and not made:
 *  the request's id (`dispatch.rs`). It stands beside the answer, so no field a
 *  module answers with can be taken for it. */
export const APPROVAL = "x-xl-approval";
/** The door's header on a repeat, which ran nothing: what became of the first
 *  press, `done`, `waiting`, `approved` or `refused`. */
export const REPEAT = "x-xl-repeat";

// The input determines which fields are present. A missing screen label
// must never make a field disappear, and a masked value stays masked.
export function fieldsOf(step: ReviewStep) {
  const given = presentFields(step.input, clearsFields(step.action));
  // What the server worked out for the person and nobody typed: a price from
  // the list. It is shown, and is not part of the call.
  const typed = new Set(given.map(([key]) => key));
  const found = Object.entries(step.preview ?? {})
    .map(([key, field]): [string, unknown] => [key, field.value])
    .filter(([key, value]) => !typed.has(key) && !empty(value));
  return [...given, ...found].map(([key, raw]) => {
    const field = step.preview?.[key];
    const value = field ? field.value : raw;
    return {
      key,
      label: field?.label || key,
      value,
      removed: empty(value),
      format: field?.format,
      currency: field?.currency,
      columns: field?.columns,
      records: Object.entries(field?.records ?? {}).map(([id, name]) => ({ id, name })),
      unknown: field?.unknown === true,
    };
  });
}

export function confirmation(original: ReviewStep, send: SendStep, review?: {
  key: string;
  active: () => boolean;
  stop: () => void;
  complete: (body: Record<string, unknown>) => void;
}, here: () => boolean = () => true) {
  const [state, setState] = createSignal<"ready" | "sending" | "taken" | "cancelled" | "failed" | "approval" | "approved" | "refused">("ready");
  const [error, setError] = createSignal<AppError | null>(null);
  // What the card shows. A press refused because the values moved is answered
  // with a fresh one, which is the same step and so the same write. Read the
  // plain variable here: signal writes are batched.
  let step = original;
  const [shown, setShown] = createSignal<ReviewStep>(original);
  // Signal writes are batched in the browser. Close the gate synchronously,
  // including for a second click in the very same event loop turn.
  let ready = true;
  const cancel = () => {
    if (!ready) return false;
    ready = false;
    setState("cancelled");
    review?.stop();
    return true;
  };
  // On the full screen a standalone review can be opened again. Closing
  // a live continuation, on the other hand, ends its entire batch.
  const dismiss = () => {
    if (review) return cancel();
    if (!ready) return false;
    setError(null);
    return true;
  };
  let key = review?.key ?? step.reviewKey;
  const renew = () => send("agents.review_again", { key, action: step.action, input: step.input },
    undefined, "steps", () => {}, {
      receive: (fresh) => {
        const { preview, blocked, reviewKey } = fresh as Pick<ReviewStep, "preview" | "blocked" | "reviewKey">;
        step = { ...step, preview, blocked };
        if (reviewKey) key = reviewKey;
        setShown(step);
      },
    });
  const [checking, setChecking] = createSignal(false);
  let inProgress = false;
  let repeated = false;
  const check = async () => {
    if (!key || inProgress || state() !== "approval" || (review && !review.active())) return;
    inProgress = true;
    setChecking(true);
    setError(null);
    try {
      await send("agents.review_status", { key, action: step.action }, undefined, "steps", setError, {
        receive: (body) => {
          if (body.waiting || (review && !review.active())) return;
          if (!body.approved && !body.refused) return;
          setState(body.refused ? "refused" : "approved");
          if (!repeated) review?.complete(body);
        },
      });
    } catch {
      setError({ code: "shell.failed" });
    } finally {
      inProgress = false;
      setChecking(false);
    }
  };
  const take = async () => {
    if (!ready) return false;
    // With or without a continuation, a card belongs to the view that drew it.
    if (review ? !review.active() : !here()) { cancel(); return false; }
    // Something on it cannot be shown to this person in words.
    if (step.blocked) return false;
    // A completed step has no write left to send.
    if (step.outcome !== "waiting") {
      cancel();
      return false;
    }
    ready = false;
    setState("sending");
    setError(null);
    try {
      let body: Record<string, unknown> = {};
      let approval: string | undefined;
      let repeat: string | undefined;
      let wrongCompany = false;
      let moved = false;
      const ok = await send(step.action, step.input, undefined, "steps", (reason) => {
        wrongCompany = reason.code === "agents.review_company";
        moved = reason.code === "agents.review_moved";
        setError(reason);
      },
        { key, receive: (result, request, again) => { body = result; approval = request; repeat = again; } });
      // Nothing was written, and the old values can no longer be.
      if (!ok && moved) await renew().catch(() => false);
      if (!ok && (wrongCompany || moved)) {
        if (review && !review.active()) { cancel(); return false; }
        ready = true;
        setState("ready");
        return false;
      }
      if (ok && approval) {
        repeated = !!repeat;
        setState(repeat === "refused" || repeat === "approved" ? repeat : "approval");
        return false;
      }
      if (review) {
        setState(ok ? "taken" : "failed");
        if (ok && !repeat) review.complete(body);
        else review.stop();
        return ok;
      }
      ready = !ok;
      setState(ok ? "taken" : "ready");
      return ok;
    } catch {
      if (review) {
        setError({ code: "shell.failed" });
        setState("failed");
        review.stop();
        return false;
      }
      ready = true;
      setError({ code: "shell.failed" });
      setState("ready");
      return false;
    }
  };
  return { step: shown, state, error, take, cancel, dismiss, check, checking, canCheck: !!key };
}

export type Resume = { keys: string[] };
type Batch = { steps?: ReviewStep[]; resume?: Resume };

// Only the live view that received this batch can continue it. The server
// independently checks all receipts before it asks for another step.
export function reviewBatch(
  answer: Batch, send: SendStep, current: () => boolean,
  next: (body: Record<string, unknown>) => void,
) {
  const waiting = answer.steps?.filter((step) => step.outcome === "waiting") ?? [];
  const cards = new Map<ReviewStep, ReturnType<typeof confirmation>>();
  const finished = new Map<ReviewStep, Record<string, unknown>>();
  const resume = answer.resume;
  let live = true;
  const active = () => live && current();
  const stop = () => {
    if (!live) return;
    live = false;
    for (const card of cards.values()) card.cancel();
  };
  function complete(step: ReviewStep, result: Record<string, unknown>) {
    finished.set(step, result);
    if (!active() || finished.size !== waiting.length) return;
    const receive = (body: Record<string, unknown>) => {
      if (!active()) return;
      live = false;
      const previous = (answer.steps ?? []).map((step) => {
        const made = finished.get(step);
        if (!made) {
          // An earlier navigation has already been displayed.
          return { ...step, open: undefined, panels: undefined, guide: undefined };
        }
        if (made.refused) return { ...step, outcome: "refused", code: "agents.approval_refused", pressed: true };
        const link = step.opensAfter;
        const id = link && made[link.field];
        const opens = link && id ? { screen: link.screen, about: { id } } : undefined;
        return { ...step, outcome: "done", pressed: true, approved: made.approved, opens };
      });
      next({ ...body, steps: [...previous, ...(Array.isArray(body.steps) ? body.steps : [])] });
    };
    const failed = (error: AppError) => receive({ stopped: error.code });
    void send("agents.ask", { resume }, undefined, "steps", failed, { receive })
      .catch(() => failed({ code: "shell.failed" }));
  }
  waiting.forEach((step, index) => {
    const key = resume?.keys[index];
    const card = confirmation(step, send, key ? { key, active, stop, complete: (body) => complete(step, body) } : undefined, active);
    cards.set(step, card);
    if (resume && !key) card.cancel();
  });
  return { stop, card: (step: ReviewStep) => cards.get(step)! };
}
