import { createUniqueId, onCleanup } from "solid-js";
import { Show, type JSX } from "@solidjs/web";

/** The padding at the bottom of whatever scrolls this row: a stuck footer
 *  reaches over it, or the boxes that scroll under it show through there. */
function reachOf(row: HTMLElement): number {
  for (let at = row.parentElement; at; at = at.parentElement) {
    const style = getComputedStyle(at);
    if (style.overflowY === "auto" || style.overflowY === "scroll") return parseFloat(style.paddingBottom) || 0;
  }
  return 0;
}

/** The form's submit, its cancel, and the privacy notice on its own line.
 *
 * The primary button first in reading order and Cancel beside it; the row
 * stays at the bottom of the form's card, and of the screen on a phone
 * (`xl-form-footer` in `styles/form.css`, spec 213, 2B).
 *
 * The notice is a sibling of the submit button and stays that same node.
 * A `Show` built a new anchor whenever its condition was read again.
 */
export function FormFooter(props: {
  label: () => string;
  disabled: () => boolean;
  /** Why the button is off, when a person cannot see it for themselves. */
  waits?: () => string;
  onCancel?: () => void;
  cancelLabel: () => string;
  showNotice: () => boolean;
  notice: () => string;
  noticeLabel: () => string;
}): JSX.Element {
  // The page's scroller, the shell's `main` or a dialog's veil, has padding
  // of its own, and a sticky row stops above it. It is measured, not assumed,
  // because it is not this component's: the shell's changes at 640 px.
  let row: HTMLDivElement | undefined;
  const reach = (): void => {
    if (row) row.style.setProperty("--xl-footer-reach", `${reachOf(row)}px`);
  };
  window.addEventListener("resize", reach);
  onCleanup(() => window.removeEventListener("resize", reach));
  const waits = () => props.waits?.() ?? "";
  const waitsId = createUniqueId();
  return (
    <div
      ref={(element) => {
        row = element;
        queueMicrotask(reach);
      }}
      class="xl-form-footer flex flex-wrap items-center gap-2"
    >
      <button
        type="submit"
        disabled={props.disabled()}
        aria-describedby={waits() ? waitsId : undefined}
        class="xl-button xl-button-primary shrink-0"
      >
        {props.label()}
      </button>
      <Show when={props.onCancel}>
        {(cancel) => (
          <button type="button" class="xl-button shrink-0" onClick={() => cancel()()}>
            {props.cancelLabel()}
          </button>
        )}
      </Show>
      <p id={waitsId} class="basis-full text-sm text-xl-muted" hidden={!waits()}>
        {waits()}
      </p>
      {/* Its own line, under the buttons. Beside them, a wrapped link on a
          phone sits on the button and the press never lands. */}
      <a
        class="basis-full text-sm text-xl-muted underline"
        href={props.notice() || undefined}
        target="_blank"
        rel="noopener"
        hidden={!props.showNotice()}
      >
        {props.noticeLabel()}
      </a>
    </div>
  );
}
