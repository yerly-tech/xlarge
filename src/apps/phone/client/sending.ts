/**
 * What the renderer is told of an action it sends. By itself it takes one for
 * sent as soon as the app has it, and empties the box it came from; here it
 * hears so when the app says that it was done, and keeps what was typed until
 * then.
 */

import type { SurfaceSignalStore } from "a2ui-nsh";
import type { Json } from "./protocol";

export interface Sending {
  readonly name: string;
  readonly sourceComponentId: string;
  readonly context: Json;
}

/** Has every action of a surface answered by `act`: whether it was done. */
export function answeredBy(
  surface: SurfaceSignalStore,
  act: (action: Sending) => Promise<boolean>,
): void {
  const { resolver } = surface;
  const dispatch = resolver.dispatchNodeAction.bind(resolver);
  resolver.dispatchNodeAction = async (node, payload, options) => {
    const result = await dispatch(node, payload, options);
    if (result.kind !== "event") return result;
    return (await act(result.envelope.action)) ? result : { kind: "failed" };
  };
}
