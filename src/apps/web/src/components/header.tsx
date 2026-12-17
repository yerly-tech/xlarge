// The page header's buttons (spec 213, 2C): all of them in a row from 640 px;
// under it the first one, and the rest folded into one menu behind a 44 px
// button. Each action is drawn once, so a dialog or a confirmation it opens
// is the same one at every width: the fold is only CSS (styles/state.css)
// and an open flag. Dialogs and confirmations are drawn on the document
// (Portal), so they show whether the menu is open or not.

import { createEffect, createSignal, onCleanup } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { type Component } from "../protocol";
import { Icon } from "../icons";
import { Render, type RenderContext } from "../renderer";

let made = 0;

/** Whether a dialog or a confirmation is drawn on the screen now. The page
 *  keeps some closed ones (the helper's, the palette's) in the document. */
function dialogShown(): boolean {
  return Array.from(document.querySelectorAll("[role='dialog'], [role='alertdialog']")).some(
    (element) => element.getClientRects().length > 0,
  );
}

/** A row of actions, keyed by id: a screen read again hands each action a new
 *  object, and keying by the object drew the button again, which closed a
 *  dialog the person had open. */
function Row(props: { components: Component[]; ctx: RenderContext }): JSX.Element {
  return (
    <For each={props.components} keyed={(action) => action.id}>
      {(action) => <Render component={action()} ctx={props.ctx} />}
    </For>
  );
}

export function HeaderActions(props: { actions: Component[]; ctx: RenderContext }): JSX.Element {
  const id = `xl-header-more-${++made}`;
  const [open, setOpen] = createSignal(false);
  let wrap: HTMLDivElement | undefined;
  let toggle: HTMLButtonElement | undefined;

  const first = () => props.actions.slice(0, 1);
  const rest = () => props.actions.slice(1);

  // A guide can point at an action inside the folded phone menu.
  createEffect(
    () => {
      const id = props.ctx.highlight?.();
      return !!id && rest().some((action) => action.id === id);
    },
    (guided) => { setOpen(guided); },
  );

  const close = (focus: boolean) => {
    if (!open()) return;
    setOpen(false);
    if (focus) toggle?.focus();
  };
  // A press anywhere else closes the menu; a press inside a dialog or a
  // confirmation one of its actions opened does not.
  const outside = (event: PointerEvent) => {
    const target = event.target;
    if (!(target instanceof Node) || wrap?.contains(target)) return;
    if (target instanceof Element && target.closest("[role='dialog'], [role='alertdialog']")) return;
    close(false);
  };
  document.addEventListener("pointerdown", outside);
  onCleanup(() => document.removeEventListener("pointerdown", outside));

  return (
    <div
      ref={(element) => (wrap = element)}
      class="xl-header-actions"
      onKeyDown={(event) => {
        // A dialog or a confirmation opened from the menu is drawn on the
        // document, but its keys reach here through the component tree: its
        // Escape is its own, and closes it, not the menu.
        const target = event.target;
        if (target instanceof Element && target.closest("[role='dialog'], [role='alertdialog']")) return;
        if (event.key === "Escape" && open()) {
          event.stopPropagation();
          close(true);
        }
      }}
    >
      <Row components={first()} ctx={props.ctx} />
      <Show when={rest().length > 0}>
        <button
          ref={(element) => (toggle = element)}
          type="button"
          class="xl-button xl-header-more"
          aria-expanded={open() ? "true" : "false"}
          aria-controls={id}
          onClick={() => setOpen(!open())}
        >
          {props.ctx.t("shell.more_actions")}
          <Icon name="chevron-down" class="size-4" />
        </button>
        <div
          id={id}
          class="xl-header-rest"
          data-open={open() ? "true" : "false"}
          // A plain action closes the menu once pressed. One that opened a
          // dialog or a confirmation leaves it open behind the veil, so the
          // focus has its button to come back to when that closes.
          onClick={() =>
            setTimeout(() => {
              if (!dialogShown()) close(true);
            }, 0)
          }
        >
          <Row components={rest()} ctx={props.ctx} />
        </div>
      </Show>
    </div>
  );
}
