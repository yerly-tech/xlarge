/**
 * Which of a screen's actions a person may start, and from where: a part sends
 * its write from its own button and from nowhere else. Whether somebody did
 * press is known by what happened (sending.ts), not by a part's properties: one
 * action may be both what a part asks while somebody types and what its button
 * sends.
 */

import { isObject, type Json } from "./protocol";

export function rowButtonActions(part: Json): readonly unknown[] {
  return Array.isArray(part["buttons"])
    ? part["buttons"].filter(isObject).map((button) => button["action"])
    : [];
}

/** What a press on each kind of part sends. A kind that is not here, and an
 *  action its part does not name so, count as not pressed. */
const BY_A_PRESS: Readonly<Record<string, (part: Json) => readonly unknown[]>> = {
  Arrange: (part) => [part["save"], part["reset"]],
  Button: (part) => [part["action"]],
  Confirm: (part) => [part["action"], part["cancel"]],
  Conversation: () => ["talk.write", "talk.react_on", "talk.take_back"],
  Detail: (part) => [part["update"]],
  Field: (part) => (part["draft"] === true ? ["agents.draft"] : []),
  Form: (part) => [part["submit"]],
  Table: (part) => [
    ...rowButtonActions(part),
    part["rowAction"],
    part["rowOpens"],
    part["move"],
    ...(part["build"] === "dashboards.save" ? ["dashboards.save"] : []),
    ...(part["cards"] === undefined ? [] : ["dashboards.drop"]),
  ],
  Wizard: (part) => [part["submit"]],
};

/** Whether a press on this part may send this action. */
export function byItsButton(
  from: { readonly type: string; readonly properties: Json } | undefined,
  action: string,
): boolean {
  if (from === undefined) return false;
  // Its actions are in an answer, each beside a button of its own that asks.
  if (from.type === "Steps") return true;
  return Object.hasOwn(BY_A_PRESS, from.type)
    ? BY_A_PRESS[from.type]!(from.properties).includes(action)
    : false;
}

/** The writes a screen may start by itself, each with why. Everything else
 *  that nobody pressed has to be a read. They carry no retry key, so doing one
 *  twice has to change nothing. */
export const BY_ITSELF: Readonly<Record<string, string>> = {
  "talk.seen":
    "a person who has a record's conversation open has seen it: only their own count of unread messages changes",
};
