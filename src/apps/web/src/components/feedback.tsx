// One toast and one refusal, for every component that says how something
// went (spec 213, 2C). Styled in styles/state.css.
//
// Toast: a sentence about what just happened, in a tone the caller already
// has (a save that went through, a refusal from the server, a wait). Never
// colour alone: each tone carries its icon. "alert" is for what went wrong,
// read at once by a screen reader; everything else is a polite status.
//   <Toast tone="success">{t(told.code)}</Toast>
//   <Toast tone="danger" alert>{t(refusal.code)}</Toast>
//
// Refusal: "you may not", as a page of its own. Being refused is not an
// error: grey and calm, with who can help, never red (spec 007).

import { Show, type JSX } from "@solidjs/web";
import { Icon } from "../icons";
import { type Tone } from "../look";

const TOAST_ICON: Record<Tone, string> = {
  success: "check-circle",
  danger: "ban",
  warning: "alarm-clock",
  info: "bell",
  neutral: "circle",
};

export function Toast(props: { tone: Tone; alert?: boolean; children: JSX.Element }): JSX.Element {
  return (
    <p
      role={props.alert ? "alert" : "status"}
      class={`xl-toast xl-tone-${props.tone}`}
      data-xl-toast={props.tone}
    >
      <Icon name={TOAST_ICON[props.tone]} class="xl-toast-icon" />
      <span class="min-w-0 flex-1">{props.children}</span>
    </p>
  );
}

export function Refusal(props: { words: string; hint?: string; action?: JSX.Element }): JSX.Element {
  return (
    <div class="xl-card xl-refusal" data-xl-refusal="">
      <span class="xl-refusal-icon" aria-hidden="true">
        <Icon name="lock" class="size-5" />
      </span>
      <p role="alert" class="xl-refusal-words">{props.words}</p>
      <Show when={props.hint}>
        <p class="xl-refusal-hint">{props.hint}</p>
      </Show>
      <Show when={props.action}>
        <div class="xl-refusal-action">{props.action}</div>
      </Show>
    </div>
  );
}
