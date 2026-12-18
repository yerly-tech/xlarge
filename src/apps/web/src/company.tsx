// The company switcher (spec 189).
//
// A small control in the header. The shell already fetched the companies this
// person may switch to, so this component reads them once, when it is made,
// and never asks the server to describe the workspace again: a choice is one
// write, and the workspace object around the menu is left alone. Describing
// again replaced that object on every switch, which rebuilt the menu and
// detached the element a person was aiming at.

import { For, Show, untrack } from "@solidjs/web";
import { createSignal } from "solid-js";
import { toServer } from "./door";
import { t } from "./i18n";
import { request } from "./request";
import { headers } from "./session";
import { switchedCompany } from "./switch_company";
import { workspace } from "./workspace";

/** Companies this session may choose between, kept for this mount only.
 *  Adding a company is a new workspace shape and is read on the next load; a
 *  switch inside the page changes which one is current, not the list. */
export function CompanySwitcher(props: { onSwitched?: () => void }) {
  const companies = untrack(() => workspace()?.companies ?? []);
  const [current, setCurrent] = createSignal(untrack(() => workspace()?.currentCompany ?? ""));

  async function choose(company: string): Promise<void> {
    const before = current();
    if (company === "" || company === before) return;
    setCurrent(company);
    const outcome = await switchedCompany(company, before, () =>
      request(toServer("/api/v1/action"), {
        method: "POST",
        headers: headers(),
        body: JSON.stringify({
          surfaceId: "",
          action: "shell.set_company",
          context: { company },
        }),
      }),
    );
    setCurrent(outcome.current);
    if (outcome.switched) props.onSwitched?.();
  }

  return (
    <Show when={companies.length > 1}>
      <select
        class="h-xl-control min-w-0 max-w-[min(7.5rem,24vw)] rounded-(--safir-control-radius) border border-xl-edge bg-xl-field px-2 text-sm text-xl-navy sm:max-w-52"
        aria-label={t("shell.company")}
        value={current()}
        onChange={(event) => void choose(event.currentTarget.value)}
      >
        <For each={companies} keyed={(company) => company.id}>
          {(company) => <option value={company().id}>{company().name}</option>}
        </For>
      </select>
    </Show>
  );
}
