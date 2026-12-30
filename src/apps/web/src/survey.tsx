// The applicant's survey (spec 178, C46/B38): the link mailed to them is
// opened by the web client, without an account. The questions are asked by a
// public read and the answers go back through the public action; only the
// applicant's score is kept, never the answers.

import { For, Show, type JSX } from "@solidjs/web";
import { createSignal } from "solid-js";
import { toServer } from "./door";
import { request } from "./request";
import { t } from "./i18n";

/** One question, as the applicant's link shows it: the answer is not here. */
export type SurveyQuestion = {
  id: string;
  text: string;
  kind: string;
  options?: string[];
  after?: string;
  when?: string;
};

export type OpenSurvey = {
  title: string;
  questions: SurveyQuestion[];
  passScore: number;
};

type Done = { score: number; passed: boolean };

/** Open the survey a link names. A dead link refuses in its own words. */
export async function openSurvey(link: string): Promise<OpenSurvey> {
  const response = await request(toServer("/api/v1/action"), {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      surfaceId: "",
      action: "recruitment.survey_open",
      context: { token: link },
    }),
  });
  if (!response.ok) {
    const said = (await response.json().catch(() => null)) as { code?: unknown } | null;
    throw new Error(typeof said?.code === "string" ? said.code : "recruitment.no_such_survey_link");
  }
  return response.json();
}

/** A question waits for an earlier one: shown only when that one was answered
 * in the way it names. The same rule the server scores by. */
function shown(question: SurveyQuestion, answers: Record<string, string>): boolean {
  const after = (question.after ?? "").trim();
  if (!after) return true;
  const when = (question.when ?? "").trim();
  return (answers[after] ?? "") === when;
}

export function Survey(props: {
  token: string;
  survey: OpenSurvey;
  refused?: string;
}): JSX.Element {
  const [answers, setAnswers] = createSignal<Record<string, string>>({});
  const [done, setDone] = createSignal<Done | null>(null);
  const [fault, setFault] = createSignal<string | null>(props.refused ?? null);
  const [busy, setBusy] = createSignal(false);
  const visible = () => props.survey.questions.filter((question) => shown(question, answers()));

  async function send(): Promise<void> {
    if (busy()) return;
    setBusy(true);
    setFault(null);
    try {
      const response = await request(toServer("/api/v1/action"), {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          surfaceId: "",
          action: "recruitment.survey_answer",
          context: { token: props.token, answers: answers() },
        }),
      });
      const body = await response.json();
      if (response.ok) setDone(body as Done);
      else setFault(typeof body?.code === "string" ? body.code : "recruitment.survey_unreadable");
    } catch {
      setFault("recruitment.survey_unreadable");
    } finally {
      setBusy(false);
    }
  }

  return (
    <div class="fixed inset-0 z-50 overflow-y-auto bg-xl-field p-4 sm:p-8">
      <main class="mx-auto flex max-w-lg flex-col gap-5 rounded-xl border border-xl-stroke bg-xl-card p-5 sm:p-6">
        <h1 class="text-xl font-bold text-xl-navy">{props.survey.title}</h1>
        <Show
          when={done()}
          fallback={
            <form
              class="flex flex-col gap-4"
              onSubmit={(event) => {
                event.preventDefault();
                void send();
              }}
            >
              <For each={visible()}>
                {(question) => (
                  <label class="flex flex-col gap-1 text-sm text-xl-navy">
                    <span class="font-semibold">{question.text}</span>
                    <Show
                      when={question.kind === "choice"}
                      fallback={
                        <input
                          class="rounded-lg border border-xl-stroke bg-xl-field px-3 py-2"
                          value={answers()[question.id] ?? ""}
                          onInput={(event) =>
                            setAnswers({ ...answers(), [question.id]: event.currentTarget.value })
                          }
                        />
                      }
                    >
                      <select
                        class="rounded-lg border border-xl-stroke bg-xl-field px-3 py-2"
                        value={answers()[question.id] ?? ""}
                        onChange={(event) =>
                          setAnswers({ ...answers(), [question.id]: event.currentTarget.value })
                        }
                      >
                        <option value="">…</option>
                        <For each={question.options ?? []}>
                          {(option) => <option value={option}>{option}</option>}
                        </For>
                      </select>
                    </Show>
                  </label>
                )}
              </For>
              <Show when={fault()}>{(code) => <p role="alert" class="text-sm text-xl-danger">{t(code())}</p>}</Show>
              <button
                type="submit"
                disabled={busy()}
                class="cursor-pointer rounded-lg bg-xl-blue px-4 py-2 font-semibold text-xl-on-blue disabled:opacity-50"
              >
                {t("recruitment.action.answer_survey")}
              </button>
            </form>
          }
        >
          <p role="status" class="text-sm text-xl-navy">{t("recruitment.survey_thank_you")}</p>
        </Show>
      </main>
    </div>
  );
}
