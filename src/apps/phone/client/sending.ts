/**
 * What the renderer is told of an action it sends. By itself it takes one for
 * sent as soon as the app has it, and empties the box it came from; here it
 * hears so when the app says that it was done, and keeps what was typed until
 * then. The app hears in turn what the renderer knows: how the action began.
 */

import type { SurfaceSignalStore } from "a2ui-nsh";
import type { Json } from "./protocol";

/** How an action began: with a press, because somebody typed, or with neither. */
export type Began = "pressed" | "typed" | "itself";

export interface Sending {
  readonly name: string;
  readonly sourceComponentId: string;
  readonly context: Json;
}

export interface TypingClock {
  /** What the renderer waits on between a letter and what it asks for it. */
  readonly timers: {
    setTimeout(work: () => void, ms: number): unknown;
    clearTimeout(timer: unknown): void;
  };
  /** Whether what runs now was started by it. */
  running(): boolean;
}

/**
 * The renderer says of every action that it was pressed. What it asks while
 * somebody types it asks after a pause, though, and it takes the clock for that
 * from the app: an action sent while this one runs was typed, in whatever part,
 * and however deep in it the property that names it.
 */
export function typingClock(): TypingClock {
  let running = false;
  return {
    timers: {
      setTimeout: (work, ms) =>
        setTimeout(() => {
          running = true;
          try {
            work();
          } finally {
            running = false;
          }
        }, ms),
      clearTimeout: (timer) => clearTimeout(timer as number),
    },
    running: () => running,
  };
}

/** Has every action of a surface answered by `act`: whether it was done. */
export function answeredBy(
  surface: SurfaceSignalStore,
  clock: TypingClock,
  act: (action: Sending, began: Began) => Promise<boolean>,
): void {
  const { resolver } = surface;
  const dispatch = resolver.dispatchNodeAction.bind(resolver);
  resolver.dispatchNodeAction = async (node, payload, options) => {
    // Read before anything is awaited: the clock runs what it starts at once.
    const began: Began = clock.running()
      ? "typed"
      : options?.userActivation === false
        ? "itself"
        : "pressed";
    const result = await dispatch(node, payload, options);
    if (result.kind !== "event") return result;
    // The renderer has no listener of its own here: the server's answer is what
    // says that the action was taken.
    const taken = await act(result.envelope.action, began);
    return taken ? { ...result, delivered: true } : { kind: "failed" };
  };
}
