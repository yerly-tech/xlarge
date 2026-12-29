// The files a draft's boxes hold: which are on their way, and which arrived.
//
// A shelf belongs to one draft. It is made where the draft is made, writes
// into that one alone, and goes with it: the screen's forms, their steps and
// their dialogs write one draft and have one shelf, and the `Draft` of a value
// corrected in place (`components/detail.tsx`) has its shelf in it.
//
// Kept beside the draft and not by the box. A box goes away while its file is
// still going up, when a wizard moves to another step or a dialog is closed,
// and the form it belongs to waits for that file all the same. Whether
// anything is on its way is read from the files themselves: one yes-or-no for
// the whole screen was turned off by whichever file arrived first, and the
// form was sent without the others.
//
// A file is held only while the draft would send it. Another box may write the
// same field, and from then on the file is in no box and nobody waits for it.

import { createSignal } from "solid-js";
import type { AppError } from "./protocol";

/** A file somebody chose, and the attachment it became: `null` on its way. */
export type HeldFile = { file: File; id: string | null };

/** The draft a shelf belongs to. */
export type ShelvedDraft = {
  draft: () => Record<string, unknown>;
  /** What a file writes when it is chosen and when it arrives, which is nobody
   *  typing: only the choice is something the person began. */
  setDraft: (field: string, value: unknown) => void;
  /** This box's refusal, or that it has none. Every other box keeps its own. */
  mark: (field: string, refusal: AppError | null) => void;
};

/** What became of a choice: `dropped` is a file its box no longer holds. */
export type Taken = "held" | "refused" | "dropped";

export type FileShelf = {
  /** What each box holds, by its field. */
  held: () => Record<string, HeldFile>;
  /** Whether a file is still on its way, whichever box it is in. */
  waiting: () => boolean;
  /** Take what was chosen in a box, or nothing, and send it up. Settles when
   *  it has arrived or been refused, and never throws. */
  take: (field: string, chosen: File | undefined, retention: string) => Promise<Taken>;
  /** The draft is gone: what it was waiting for is no longer waited for. */
  clear: () => void;
  /** The shelf of another draft, whose files go up the same way. */
  apart: (other: ShelvedDraft) => FileShelf;
};

export function fileShelf(
  upload: (file: File, retention: string) => Promise<string>,
  on: ShelvedDraft,
): FileShelf {
  // Beside the signal: a signal written a moment ago still answers with what
  // it held before, and a file that arrives has to know whether its box has
  // been given another one since.
  let latest: Record<string, HeldFile> = {};
  const [kept, setKept] = createSignal<Record<string, HeldFile>>({});
  // A file on its way has nothing in the draft yet.
  const sends = (field: string, file: HeldFile) => (on.draft()[field] ?? null) === file.id;
  const held = () =>
    Object.fromEntries(Object.entries(kept()).filter(([field, file]) => sends(field, file)));
  const keep = (field: string, file: HeldFile | null): void => {
    const next = { ...latest };
    if (file) next[field] = file;
    else delete next[field];
    latest = next;
    setKept(next);
  };
  return {
    held,
    waiting: () => Object.values(held()).some((file) => file.id === null),
    take: async (field, chosen, retention) => {
      // What the box was refused for was about the file it held before.
      on.mark(field, null);
      on.setDraft(field, undefined);
      if (!chosen) {
        keep(field, null);
        return "held";
      }
      const sent: HeldFile = { file: chosen, id: null };
      keep(field, sent);
      let id: string | null = null;
      let refusal: AppError = { code: "shell.failed" };
      try {
        id = await upload(chosen, retention);
      } catch (error) {
        // A connection that broke has no code of its own.
        if (typeof (error as AppError | null)?.code === "string") refusal = error as AppError;
      }
      if (latest[field] !== sent) return "dropped";
      if (!sends(field, sent)) {
        keep(field, null);
        return "dropped";
      }
      if (id === null) {
        keep(field, null);
        on.mark(field, refusal);
        return "refused";
      }
      on.setDraft(field, id);
      keep(field, { file: chosen, id });
      return "held";
    },
    clear: () => {
      latest = {};
      setKept({});
    },
    apart: (other) => fileShelf(upload, other),
  };
}
