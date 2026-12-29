// A form behind a button, and the dialog it opens in. Moved out of renderer.tsx (spec 213, 1D).

import { createEffect, createSignal, onCleanup, untrack } from "solid-js";
import { Portal, Show, type JSX } from "@solidjs/web";
import { Icon } from "../icons";
import { type Props } from "../renderer";
import { Form } from "./form";

/**
 * A form that opens from its button, in a dialog, and closes when it is done.
 *
 * A record's screen has several things that can be done to it — where a sample
 * went, what was noted, a portion taken, a refusal — and every one of them open
 * at once was a page of boxes in which the record itself could not be seen
 * (spec 007). The button carries the form's title, or its submit label.
 */
function DialogForm(props: Props): JSX.Element {
  const p = () => props.component.properties ?? {};
  const [open, setOpen] = createSignal(false);
  const label = () => props.ctx.t(String(p().title ?? p().submitLabel ?? "action.save"));
  // A filled open, or a guide step, names this dialog. Solid 2 reads the
  // signal in the first function and opens in the second. A dialog the
  // person opened themselves stays open when the signal is empty. One the
  // guide opened closes when the step moves on, so the next ring is not
  // left under it.
  let openedByGuide = false;
  // One number for each opening: a form saved after it was left does not
  // close the one opened since (`drafts.ts`).
  let opening = 0;
  const begin = (): void => {
    opening += 1;
    untrack(() => props.ctx.began(props.component.id));
    setOpen(true);
  };
  createEffect(
    () => [props.ctx.openedDialog(), props.component.id] as const,
    ([dialog, id]) => {
      if (dialog === id) {
        begin();
        openedByGuide = true;
        return;
      }
      if (openedByGuide) {
        setOpen(false);
        openedByGuide = false;
      }
    },
  );
  const close = (): void => {
    setOpen(false);
    if (props.ctx.openedDialog() === props.component.id) props.ctx.closeOpenedDialog();
  };
  /** Closed by the person, whatever is on its way. */
  const leave = (): void => {
    props.ctx.left(props.component.id);
    close();
  };
  const saved = (which: number) => (): void => {
    if (which === opening) close();
  };
  return (
    <>
      <button
        type="button"
        class={p().variant === "primary" ? "xl-button xl-button-primary" : "xl-button"}
        onClick={begin}
      >
        <Show when={p().icon}>
          <Icon name={p().icon} class="size-4" />
        </Show>
        {label()}
      </button>
      <Show when={open()}>
        <Dialog label={label()} closeLabel={props.ctx.t("action.close")} onClose={leave}>
          <Form component={props.component} ctx={props.ctx} onDone={saved(opening)} onCancel={leave} />
        </Dialog>
      </Show>
    </>
  );
}

/**
 * A dialog over the screen. Escape closes it, and so does a click beside it;
 * the first box has the cursor, so a person can type at once.
 *
 * 560 px wide on a laptop and the whole screen on a phone (spec 213, 2B;
 * `xl-dialog` in `styles/form.css`); a long form scrolls with its buttons
 * kept at the bottom.
 *
 * Drawn on the document, not in the card that opened it. The button sits in
 * a title bar: `display: contents` inside a wrapping flex row, and the card
 * is `overflow: hidden`. Left in there, a phone lays this layer out as one
 * more flex item. The submit button never sits still, then leaves the
 * document, and the press never lands.
 */
export function Dialog(props: {
  label: string;
  closeLabel: string;
  onClose: () => void;
  children: JSX.Element;
}): JSX.Element {
  let panel: HTMLDivElement | undefined;
  // Where the person was before the dialog opened: Escape and the close button
  // put them back there (the accessibility audit).
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const focusable = () =>
    Array.from(
      panel?.querySelectorAll<HTMLElement>(
        "a[href], button:not([disabled]), input:not([disabled]):not([type=hidden]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex='-1'])",
      ) ?? [],
    ).filter((element) => element.offsetParent !== null);
  const keys = (event: KeyboardEvent) => {
    if (event.key === "Escape") {
      event.preventDefault();
      props.onClose();
      return;
    }
    // The page behind a modal is not reachable by Tab while it covers the
    // screen. The dialog is not a trap: Escape closes it.
    if (event.key !== "Tab") return;
    const found = focusable();
    const first = found[0];
    const last = found[found.length - 1];
    if (!first || !last) {
      event.preventDefault();
      panel?.focus();
      return;
    }
    if (event.shiftKey && (document.activeElement === first || document.activeElement === panel)) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  };
  // The window's, because the key belongs to whoever is looking at the
  // dialog, wherever the focus happens to be.
  window.addEventListener("keydown", keys);
  onCleanup(() => {
    window.removeEventListener("keydown", keys);
    opener?.focus();
  });
  // After the dialog is drawn: an element added to an open page takes focus
  // only when it is asked to, once it is there. The first box has the cursor,
  // as it always had; a dialog with no box — a confirmation — takes the
  // focus itself, so the reader hears its label.
  queueMicrotask(() => {
    const box = panel?.querySelector<HTMLElement>(
      "input:not([disabled]):not([type=hidden]), select:not([disabled]), textarea:not([disabled])",
    );
    const first = box ?? focusable()[0];
    if (first) first.focus();
    else panel?.focus();
  });
  return (
    <Portal>
      <div
        class="fixed inset-0 z-50 flex items-start justify-center overflow-y-auto bg-xl-veil sm:p-4 sm:pt-[10vh]"
        onClick={() => props.onClose()}
      >
        <div
          ref={(element) => (panel = element)}
          role="dialog"
          aria-modal="true"
          aria-label={props.label}
          tabindex="-1"
          class="xl-dialog"
          onClick={(event) => event.stopPropagation()}
        >
          <div class="mb-4 flex items-center gap-3">
            <h2 class="flex-1 text-lg font-semibold text-xl-navy">{props.label}</h2>
            <button
              type="button"
              class="xl-icon-button"
              aria-label={props.closeLabel}
              onClick={() => props.onClose()}
            >
              <Icon name="x" />
            </button>
          </div>
          {props.children}
        </div>
      </div>
    </Portal>
  );
}

export { DialogForm };
