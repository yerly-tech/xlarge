// Whose an answer is.
//
// A form's boxes are one draft from the moment it is opened until it is saved
// or left. What the server answers belongs to the draft that was sent, and
// touches no other: a form left and opened again is another draft, and so is
// a box, a note or a second form begun while the first was on its way.
//
//   state     | the person types | Enter, or the button | left (Escape)  | the answer: saved        | the answer: refused
//   ----------|------------------|----------------------|----------------|--------------------------|---------------------
//   at rest   | typed            | sending              | closed         | -                        | -
//   typed     | typed            | sending              | closed, kept   | -                        | -
//   sending   | held still       | nothing              | left           | closed, emptied, goes on | typed, said at its box
//   left      | (another draft)  | (another draft)      | -              | emptied where unchanged  | kept, said on the page
//
// "Goes on" is to the screen the form names, which is drawn anew. Where
// something else was begun or typed meanwhile, that would throw it away: the
// screen on display is read again under it instead, and stays. A dialog
// opened again shows what was typed before, and an answer to the one before
// it neither closes, empties nor marks it.

/** Under which name a refusal of a grid's quantities is kept: they are part of
 *  a form and are no `Field` of it. */
export const GRID = "cells";

/** One opening of a form, known by being that object and no other. */
type Opening = { open: boolean };

/** What was on the screen when something was sent. */
export type Sent = {
  /** Nothing was begun, typed or left since. */
  alone: () => boolean;
  /** The form that was sent is not the one on display. */
  left: () => boolean;
  /** It was opened again since: its boxes are another draft's. */
  again: () => boolean;
};

export function draftsOf() {
  /** How often the person began, typed or left something. */
  let begun = 0;
  const openings = new Map<string, Opening>();
  /** The version each write of this screen's own left a record at. */
  const written = new Map<string, unknown>();
  const place = (id: unknown, version: unknown) => JSON.stringify([id, version]);
  return {
    /** A box typed in, or a form opened. */
    began(form?: string): void {
      begun += 1;
      if (form !== undefined) openings.set(form, { open: true });
    },
    left(form: string): void {
      begun += 1;
      openings.set(form, { open: false });
    },
    sent(form: string | undefined): Sent {
      const at = begun;
      const now = () => (form === undefined ? undefined : openings.get(form));
      const opening = now();
      const left = () => now() !== opening || opening?.open === false;
      return {
        alone: () => begun === at && !left(),
        left,
        again: () => now() !== opening && now()?.open === true,
      };
    },
    wrote(id: unknown, before: unknown, after: unknown): void {
      if (before !== undefined && after !== undefined && before !== after) written.set(place(id, before), after);
    },
    /** The version to send for something typed over `version`: the person's own
     *  writes since are no conflict, and a colleague's still is. */
    since(id: unknown, version: unknown): unknown {
      let at = version;
      for (let each = written.size; each > 0 && written.has(place(id, at)); each -= 1) at = written.get(place(id, at));
      return at;
    },
  };
}

/** The list as it is now, with the very object that was there before wherever
 *  nothing about it changed. The page draws one thing for each object, so a
 *  screen read again draws only what is different: a dialog beside it stays
 *  open, and a box keeps the cursor. */
export function asBefore<T>(before: readonly T[], now: readonly T[], id: (one: T) => string): T[] {
  const had = new Map(before.map((one) => [id(one), one]));
  return now.map((one) => {
    const was = had.get(id(one));
    return was !== undefined && JSON.stringify(was) === JSON.stringify(one) ? was : one;
  });
}
