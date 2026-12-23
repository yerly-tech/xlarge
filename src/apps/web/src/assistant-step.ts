import { createSignal } from "solid-js";
import type { AppError } from "./protocol";

export type ReviewColumn = { label?: string; format?: string; lookup?: string };

export type ReviewStep = {
  action: string;
  outcome: string;
  input: Record<string, unknown>;
  preview?: Record<string, ReviewColumn & { value: unknown; columns?: Record<string, ReviewColumn> }>;
};

export type SendStep = (
  action: string,
  context?: unknown,
  after?: string,
  from?: string,
  refused?: (error: AppError) => void,
) => Promise<boolean>;

export function presentFields(input: object): [string, unknown][] {
  return Object.entries(input).filter(([, value]) => value != null && value !== "");
}

// The input determines which fields are present. A missing screen label
// must never make a field disappear, and a masked value stays masked.
export function fieldsOf(step: ReviewStep) {
  return presentFields(step.input).map(([key, raw]) => {
    const field = step.preview?.[key];
    return {
      key,
      label: field?.label || key,
      value: field ? field.value : raw,
      format: field?.format,
      columns: field?.columns,
    };
  });
}

export function confirmation(step: ReviewStep, send: SendStep) {
  const [state, setState] = createSignal<"ready" | "sending" | "taken" | "cancelled">("ready");
  const [error, setError] = createSignal<AppError | null>(null);
  // Signal writes are batched in the browser. Close the gate synchronously,
  // including for a second click in the very same event loop turn.
  let ready = true;
  const cancel = () => {
    if (!ready) return false;
    ready = false;
    setState("cancelled");
    return true;
  };
  const take = async () => {
    if (!ready) return false;
    // A saved draft needs only acknowledgement.
    if (step.outcome !== "waiting") {
      cancel();
      return false;
    }
    ready = false;
    setState("sending");
    setError(null);
    try {
      const ok = await send(step.action, step.input, undefined, "steps", (reason) => setError(reason));
      ready = !ok;
      setState(ok ? "taken" : "ready");
      return ok;
    } catch {
      ready = true;
      setError({ code: "shell.failed" });
      setState("ready");
      return false;
    }
  };
  return { state, error, take, cancel };
}
