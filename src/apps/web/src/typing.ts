// Whether somebody is typing right now, so that a refusal does not take the
// box from under them.
//
// A refusal takes the person to the box it is about, which is right after a
// form was sent and nothing was typed since. One that arrives while they are
// already writing in another box took the cursor with it: "25" of "25000" was
// saved as the box was left, and "000" landed in the box before.

/** What happened last, counted rather than timed: two events of one
 *  millisecond still have an order. */
let turn = 0;
let touched = 0;
let sent = 0;

if (typeof document !== "undefined") {
  const touch = () => {
    touched = ++turn;
  };
  // Capture, so a box that stops its own event is still counted.
  document.addEventListener("focusin", touch, true);
  document.addEventListener("input", touch, true);
  document.addEventListener(
    "submit",
    () => {
      sent = ++turn;
    },
    true,
  );
}

const BOX =
  "input:not([type=button]):not([type=submit]):not([type=checkbox]):not([type=radio]), textarea, select, [contenteditable=true]";

/** The box somebody entered or typed in since a form was last sent, or none.
 *  Pressing Enter in a box sends its form, and is not typing in it. */
export function typingIn(): HTMLElement | null {
  const active = document.activeElement;
  return touched > sent && active instanceof HTMLElement && active.matches(BOX) ? active : null;
}

/** Whether the cursor is somewhere, and not in this box. */
export function elsewhere(box: Element | null): boolean {
  const active = document.activeElement;
  return active !== null && active !== document.body && active !== box;
}

/** Do this now, or, while somebody is typing, once they leave their box. */
export function onceFree(then: () => void): void | (() => void) {
  const box = typingIn();
  if (!box) return then();
  box.addEventListener("focusout", then, { once: true });
  return () => box.removeEventListener("focusout", then);
}
