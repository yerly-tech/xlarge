// The (i) beside a field whose surface names a help article (spec 153).
//
// The popover is that article's first paragraph. A link opens the whole
// article in the bubble. Tapping away closes the popover. A field that names
// no article draws nothing: this is only mounted when the surface named one.

import { createEffect, createSignal, onCleanup } from "solid-js";
import { Show, type JSX } from "@solidjs/web";
import { language, t } from "./i18n";
import { headers } from "./session";
import { toServer } from "./door";
import { request } from "./request";
import { openArticle } from "./article";

type Span = { text: string };
type Block = { kind: string; spans?: Span[] };
type Article = { title: string; blocks: Block[] };

/** The first paragraph, as the article was drawn. Nothing when it cannot be read. */
async function firstParagraph(id: string): Promise<{ title: string; paragraph: string } | null> {
  try {
    const response = await request(toServer("/api/v1/action"), {
      method: "POST",
      headers: headers(),
      body: JSON.stringify({
        surfaceId: "",
        action: "help.article",
        context: { id, lang: language() },
      }),
    });
    if (!response.ok) return null;
    const article = (await response.json()) as Article;
    const paragraph = article.blocks.find((block) => block.kind === "paragraph");
    const text = (paragraph?.spans ?? []).map((span) => span.text).join("");
    if (text === "") return null;
    return { title: article.title, paragraph: text };
  } catch {
    return null;
  }
}

export function FieldMark(props: { article: string }): JSX.Element {
  const [open, setOpen] = createSignal(false);
  const [title, setTitle] = createSignal("");
  const [paragraph, setParagraph] = createSignal("");
  let root: HTMLSpanElement | undefined;

  let turn = 0;
  const away = (event: Event) => {
    const target = event.target;
    if (target instanceof Node && root?.contains(target)) return;
    turn++;
    document.removeEventListener("pointerdown", away);
    setOpen(false);
  };

  createEffect(
    () => open(),
    (shown) => {
      document.removeEventListener("pointerdown", away);
      if (shown) document.addEventListener("pointerdown", away);
    },
  );
  onCleanup(() => document.removeEventListener("pointerdown", away));

  const show = () => {
    const mine = ++turn;
    document.addEventListener("pointerdown", away);
    const article = props.article;
    void firstParagraph(article).then((found) => {
      if (mine !== turn) return;
      if (!found || !root?.isConnected || article !== props.article) {
        if (!open()) document.removeEventListener("pointerdown", away);
        return;
      }
      setTitle(found.title);
      setParagraph(found.paragraph);
      setOpen(true);
    });
  };

  return (
    <span class="relative shrink-0" ref={root}>
      <button
        type="button"
        class="cursor-pointer rounded px-1 text-xs font-semibold text-xl-blue hover:bg-xl-field"
        aria-label={t("shell.info")}
        aria-expanded={open() ? "true" : "false"}
        onClick={(event) => {
          event.preventDefault();
          event.stopPropagation();
          show();
        }}
      >
        (i)
      </button>
      <Show when={open()}>
        <span
          role="dialog"
          aria-label={t("shell.info")}
          class="xl-card absolute top-6 start-0 z-50 flex w-64 flex-col gap-2 p-3 text-sm text-xl-navy"
        >
          <span>{paragraph()}</span>
          <button
            type="button"
            class="w-fit cursor-pointer text-xs font-semibold text-xl-blue underline"
            onClick={() => {
              setOpen(false);
              openArticle(props.article);
            }}
          >
            {t("shell.info.more")}
          </button>
          <span class="sr-only">{title()}</span>
        </span>
      </Show>
    </span>
  );
}
