---
status: accepted
date: 2026-10-07
---

# 0034 — YerlyBot: help searched in memory, and a company door the console reads

## Context

Spec 036 puts a bubble in the corner of every screen: help articles, a search
over them, and a way to write to yerly.tech's team, whose answers come back in
the bubble. Three things had to be decided: where the articles and their index
live, how a search finds Turkish as people type it, and how a message reaches
the team and the team's answer comes back.

## Decision

**Articles are files a module ships**, one per article and language, in its
`help/` folder: Markdown with TOML front matter naming the article, its module
and the screens it is about. The server turns the text into blocks — headings,
paragraphs, steps, points, bold words — and the client draws the blocks, so no
markup an article holds can become part of the page. A person is shown an
article when their workspace has its module and they may use one of its
screens; a screen that only holds a form counts when they may send the form.

**The index is SurrealDB's full-text search, in a database of each process's
own memory**, filled from the build's articles the first time anybody asks.
Nothing is written to a workspace's database or the platform's: two servers of
two builds never disagree about what an article says, a new build's articles
are searched the moment it starts, and no migration carries them.

**Turkish is searched the way it is typed** (measured on surrealdb 3.3.0).
`snowball(turkish)` finds a word in its forms, but a capital `İ` lowered by the
database is an `i` with a dot above that no stem matches, a word typed without
Turkish letters stems to something else, and a query of several words finds
only what holds every one. So text and query are lowered the Turkish way in
Rust; each article is indexed by stem and, folded to plain letters, by the
beginnings of its words; each word of a query is looked for on its own, by its
stem and in plain letters by its root less its last letter (a Turkish root
changes as it is inflected: "kaydı", "kaydetmek"); and an article ranks by how
many of the words it holds, then how many are in its title, then the score.
Thirty queries over every article of the build hold it.

**The product sends nobody anything; the console comes to a company door.** A
conversation lives in the workspace's database alone, readable there only by
the person who wrote it. Yerly Tech's support console reads the conversations and
answers them at the company door (`xlarge_door::company`), which listens on a
port of its own on the network the console shares, published nowhere, and
answers only a request that carries the console's key — of which the server
keeps the SHA-256, in a file read at every request — and comes from the
console's own address, looked up again each time. A read that shows a
person's words, and every act, names the console account that asks
(`X-Console-Account`, a ULID). The door's rules are Yerly's (Yerly's spec
014), so the console meets one kind of door. The console's answer is an act
through the workspace's registry, as the machine acting for
`console:<account>` (ADR 0010, amended), once per account and retry key. The
console keeps no copy, so an account deleted takes its conversations with it
and nothing need be told; no address of the console's is opened to the
outside, and no new kind of key is made (ADR 0016 and 0018 stand). The team
reads a writer by name and role, never by address.

**The console gives modules there too** (spec 085; amended 2026-10-13). A
product may add routes of its own behind the door's key, address and account
(`company::router_with`); xlarge adds three.
`POST /company/v1/workspaces/{key}/modules/{module}`, with `{until?, also?,
thread?, note?}` and a retry key, gives a module the owner may not switch on
that server — a paid one off the hosted list, or an enterprise one — with the
free modules it needs; a paid one it needs is refused by name
(`workspace.needs_paid`) unless `also` names it. `until` is the last day it is
on, in the workspace's timezone, and ends at the start of the next; `thread`
names the owner's ask, which the give answers in the three languages, as the
ask was written. `DELETE` on the same path takes it back, refused while a
module that is on needs it, its row kept, off. Both are acts in the
workspace, through its registry, as `console:<account>`
(`workspace.give`, `workspace.take_back`): in that workspace's chain, once per
account and retry key, and refused to every person, its owner included
(`workspace.not_yours_to_give`). `GET /company/v1/sign-ups?after=` lists the
workspaces this server made by signing up, newest first, fifty a page: the
key, the company's name, the state, when, the terms accepted, the kind, how
many people, the modules on, the paid ones asked for, and when anybody last
signed in. No address and no person's name: the sign-up row keeps neither in
the clear.

**Writing to the team is offered only where a console reads**: a server with
the company door's key and console set (the demo, and the hosted servers as
they join the edge network). A self-hosted server has help and no messages.

**YerlyBot answers in words only where a workspace has a model** (spec 033's
path; no server we run has one). The model is sent the question and the three
articles the person may read that best answer it — never a row, at any level —
and is told to answer only from them, end with their ids, and say
`NOT_COVERED` when they do not answer. A question no article answers is not
sent. Measured on an Apple-silicon laptop (24 GB, with a Linux virtual
machine running beside it), with llama.cpp's `llama-server` 0.6.0 (build
11429) serving **Qwen3-4B, Q4_K_M** (`Qwen/Qwen3-4B-GGUF`, Apache-2.0, 2.50
GB, SHA-256 `7485fe6f…534fdf5`), context 8192, at `nice -n 15`: twenty
Turkish questions through the product's own path, nineteen answered from the
right article and one ("Kediler ne yer?") answered not covered; 1.8 seconds at
the median and 3.3 at most; the server held 3.6 to 5.5 GB. With the model's
thinking on, it thought aloud into its answer and took up to 9.1 seconds: its
operator turns it off (`--chat-template-kwargs '{"enable_thinking":false}'`),
and the product drops anything before a `</think>`. A model this small
sometimes garbles a word ("şikâält"); an eight-billion one would not fit
beside the virtual machine. The question words every article holds ("nasıl",
"how", "wie") are left out of a search, which put the asked-about article last
before they were.

**Help is searched by meaning too, where the server has the model** (spec
036, task 9; amended 2026-10-07). The model is IBM's
**granite-embedding-97m-multilingual-r2** (Apache-2.0; Hugging Face revision
`835ad14087e140460703cf0fae09f97d469d65c2`; `model.safetensors` 194,889,568
bytes, SHA-256 `f3ea88b2…548903be`; `tokenizer.json` `4f2842d5…7f1582f`;
`config.json` `de948b0b…e41ebc`), run inside the server by candle 0.11.0 on
the CPU, in `xlarge-meaning`, a crate of its own so that no module builds it.
Its files ship inside the image (`/usr/share/xlarge/meaning`,
`XLARGE_MEANING_MODEL`), fetched once by `just meaning-model` and checked
against those sums as the server starts; nothing is fetched while it runs. A
copy of candle's ModernBERT file is kept, changed in three places (SiLU where
upstream hard-codes GeGLU, the weights' names, the word table in f16). Every
article was originally read as its title and first paragraph and as each of
its example questions (`asks`, written in each language by somebody who had
not read the test's questions), one vector each; a query's nearness to an
article is its nearest vector's cosine, compared in Rust: a few hundred vectors
need no vector index. The original list merged the full-text list and
the meaning list by reciprocal rank fusion, `weight / (60 + rank)`, meaning
weighted 1.5 and its first five counted; when the nearest article is below a
cosine of 0.80 meaning adds nothing.

Measured on the thirty Turkish questions frozen before any article had
example questions (`src/apps/server/tests/fixtures/meaning-pairs.toml`; the same
laptop, release build, four threads):

| | first | first three |
|---|---|---|
| meaning alone, without example questions | 2 | 11 |
| meaning alone, with them (MRR 0.26 → 0.51) | 12 | 16 |
| full text alone, with them | 4 | 9 |
| merged, equal weights (computed) | — | 17 |
| **merged in October** (`just meaning-check`) | **12** | **18** |

Sixteen of the thirty came to share a word with the example questions — people
ask in the words other people use — so the original criterion was the list shown, at
least eighteen of thirty in its first three. The weights were
chosen on these thirty questions, which is a fit to them: no setting tried
reached nineteen. Every article turned into vectors at boot, in the
background: 8.8 seconds; a search 13 ms at the median, 16 at most. Memory with
the model loaded and the articles read, against the same server without it
(macOS): physical footprint 37 MB → 454 MB (**+417 MB**), RSS 77 → 610 MB, the
difference being the model's file pages, mapped and the system's to drop.
On Linux, the demo's server at a465a5d a few minutes after it started, the
model loaded and the articles not yet read (the boot defect a8b6b13 mends):
626 MiB in `docker stats`, under its limit of 1 GiB (2026-10-08).

Idle RSS on 2026-10-23, on the same laptop, the debug build (`target/debug/xlarge`,
the server binary's name that day; it is `xlarge-server` now, ADR 0049),
built 15:04 that day; no release binary runs here — the release build on
disk is linux musl). Started with `--db mem://` the way the end-to-end walk
does (`--helper on --pos on --scripts on`), then left two minutes after
`/health` answered. With the meaning model from the local cache, the
articles read during that wait: 897,680 KiB (877 MiB). With the model off:
138,736 KiB (135 MiB). The 741 MiB between them is the model and the article
vectors. RSS also keeps the mapped weight file, so the gap is wider than the
+417 MB physical footprint above. The 135 MiB is the rest of this idle
process: SurrealDB inside the process (`mem://`), the throwaway workspace,
and the server waiting. The hosted server that afternoon sat higher (the three servers
906, 925 and 914 MiB, cgroup anonymous 954 MB) because those are not an
empty in-memory database.

The 0.80 floor rests on three unrelated questions
(nearest 0.838, 0.799, 0.766) against the thirty real ones (nearest 0.826 at
least): it keeps every real one and some unrelated ones out, not all.

**Help ranking, amended 2026-12-29 (issue 429).** The original thirty stay
frozen. Three laboratory articles left with their vertical. The two checks
exclude that vertical together and still fail on a missing local article.
The original 60% target now requires **17 of 27** in the first three.
Before trying changes we froze another thirty on different articles, ten
each in Turkish, German and English, sharing no words even with their examples
(`meaning-multilingual.toml` beside the original fixture). We require **15
of 30** there. Both sets run through the same index in `just meaning-check`.

On this build (Apple silicon, release, same model) the old list scored 9
first and 15 in the first three, including `tax.rates`, which missed in the
issue's 8 and 14. Eleven of the twelve local misses ranked below fifth by
meaning. The long body never entered the vector. Two questions about
certificates or official documents found the same general document articles,
including one with just 91 words. A word match anywhere in the body could
lift the fifth neighbour above the first.

| First / first three | Original 27 | Other 30 |
|---|---:|---:|
| Words alone | 2 / 5 | 0 / 1 |
| Meaning alone | 6 / 14 | 8 / 15 |
| Previous merge | 9 / 15 | 1 / 12 |
| Equal weights | 9 / 15 | 1 / 8 |
| Subtract each language's mean vector | 9 / 15 | 1 / 14 |
| Search all translations | 9 / 15 | 2 / 14 |
| Title on every example | 8 / 13 | 4 / 15 |
| Also index each step and point | 8 / 11 | 1 / 10 |
| Title and examples together, plus individual examples, old merge | 10 / 15 | 1 / 12 |
| **Same vectors with the new ranking** | **9 / 18** | **6 / 15** |

We now embed the title with all examples in place of the opening paragraph
(keep the paragraph when there are no examples). Each example still has its
own vector. Above the same 0.80 floor, show titles matching every search
term first. Next come articles whose examples match two whole terms or a
term unique to that article's examples, then the nearest five by cosine,
then remaining word matches. Each article appears once. On the second set,
first-three counts moved from 1 to 2 in Turkish, 3 to 6 in German and 8 to
7 in English. Across 138 existing keyword queries with the model on, 99
became 131 in the first three.

Two runs of each version in separate release processes, alternating order
on the same busy machine, indexed 402 translations in 32.4–40.0 seconds
before and 34.3–36.0 after. Median query times across the two sets were
21–26 ms before and 17–20 ms after. Peak RSS was 778–779 MiB before and
778–782 MiB after. Both stored 1,829 vectors (2.68 MiB of coordinates)
and embedded each query once. Load varied too much to claim a speedup.

## Consequences

The bubble is off unless the server is started with it on
(`XLARGE_HELPER`): Yerly's server, which plus.yerly.app's merchants reach with
this same client, never sets it and shows none.

Each process holds a few hundred articles and their index in memory: a few
megabytes, filled in well under a second, the first time it is asked.

The chain records that a message was written, and to which conversation,
never its words (`personal = ["text"]`); a conversation's row is written with
each message by either side in the same transaction, so its state — waiting
for the team, or answered — says who wrote last however the two sides
collide (ADR 0014).

## What was considered

**Sending each message to the console** (the spec's first draft). It would
have kept a copy outside the workspace, needed a notice to erase it, an
address on the console open to every server, and a key for that link. The
console's own rule — it calls a product's door and keeps nothing (its specs
002 and 003) — made the door the simpler shape.

**The articles in the platform's database**, written at boot. Two builds
rolling out side by side would rewrite each other's articles, and every boot
would write.
