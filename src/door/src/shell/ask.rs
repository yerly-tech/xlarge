//! Turn a reading into navigation. No action named by the sentence runs.
use serde_json::{Value, json};
use xlarge_platform::{
    context::Ctx,
    error::{AppError, Result},
    manifest::SpokenField,
    registry::{
        self, ActionKind, Registry,
        spoken::{self, Reading},
    },
};

pub(super) async fn answer(ctx: &Ctx, input: Value) -> Result<Value> {
    if !ctx.principal().is_person() || ctx.principal().session.is_none() {
        return Err(AppError::forbidden("identity.person_only"));
    }
    let registry = registry::calling().ok_or_else(|| AppError::internal("action.unknown"))?;
    let text = input["text"].as_str().unwrap_or_default();
    let none = json!({"kind":"none"});
    let hit = match spoken::read(text, ctx.language(), registry.spoken()) {
        Reading::None => {
            // A missing value never constitutes a match. Only prompt when
            // the entire literal part of a single-field phrase was typed.
            if !text.is_empty() && text.len() <= spoken::MAX_BYTES {
                let literal = spoken::normal_form(ctx.language(), text);
                for entry in registry.spoken() {
                    for phrase in entry.phrases.get(ctx.language()).into_iter().flatten() {
                        if let Some((before, tail)) = phrase.split_once('{')
                            && let Some((_, after)) = tail.split_once('}')
                            && !after.contains('{')
                            && spoken::normal_form(ctx.language(), &format!("{before}{after}"))
                                == literal
                            && allowed(&registry, ctx, entry)
                        {
                            return Ok(json!({"kind":"clarify"}));
                        }
                    }
                }
            }
            return Ok(none);
        }
        Reading::Ambiguous(hits) => {
            return Ok(
                if hits.iter().all(|hit| allowed(&registry, ctx, hit.entry)) {
                    json!({"kind":"clarify"})
                } else {
                    none
                },
            );
        }
        Reading::One(hit) => hit,
    };
    let entry = hit.entry;
    if !allowed(&registry, ctx, entry) {
        return Ok(none);
    }
    let screen = format!("{}{}", xlarge_catalog::SCREEN, entry.screen);
    if registry.get(&entry.action)?.kind == ActionKind::Write {
        return Ok(json!({"kind":"write","screen":screen}));
    }
    let title = &registry
        .screen(&entry.screen)
        .expect("checked at startup")
        .title;
    let mut about = json!({});
    let mut choice = None;
    let mut label = None;
    for (field, value) in hit.fields {
        let SpokenField::Record(read) = &entry.fields[field] else {
            // Free text must never travel in a navigation address.
            return Ok(json!({"kind":"clarify"}));
        };
        if registry.authorize(ctx, read).is_err() {
            return Ok(none);
        }
        let matches = records(&registry, ctx, read, value.words).await?;
        match matches.count {
            0 => {
                return Ok(
                    json!({"kind":"missing","field":field,"span":[value.span.start,value.span.end]}),
                );
            }
            1 => {
                let record = &matches.rows[0];
                about[field] = record["id"].clone();
                label = Some(record["title"].clone());
            }
            _ if choice.is_none() => choice = Some((field, matches)),
            _ => return Ok(json!({"kind":"clarify"})),
        }
    }
    if let Some((field, matches)) = choice {
        let choices: Vec<_> = matches
            .rows
            .into_iter()
            .map(|row| {
                about[field] = row["id"].clone();
                json!({"about":about,"title":row["title"],"detail":row["detail"]})
            })
            .collect();
        return Ok(
            json!({"kind":"choose","screen":screen,"choices":choices,"more":matches.count-choices.len()}),
        );
    }
    Ok(json!({"kind":"open","screen":screen,"about":about,"title":title,"record":label}))
}

fn allowed(registry: &Registry, ctx: &Ctx, entry: &xlarge_platform::manifest::SpokenDecl) -> bool {
    registry.authorize(ctx, &entry.action).is_ok()
        && super::may_open(ctx, registry, &entry.screen)
        && registry.screen(&entry.screen).is_some_and(|screen| {
            xlarge_platform::agents::open::person_may_use(registry, ctx, screen)
        })
}

#[derive(Default)]
struct Matches {
    count: usize,
    rows: Vec<Value>,
}

impl Matches {
    fn add(&mut self, id: &str, name: &str, row: &Value) {
        self.count += 1;
        if self.rows.len() < 5 {
            let detail = row["code"].as_str().filter(|s| !s.is_empty()).unwrap_or(id);
            self.rows
                .push(json!({"id":id,"title":name,"detail":detail}));
        }
    }
}

// Page the authorised list without forwarding the sentence. A list's search
// may ignore punctuation, omit short words or match prefixes. Neither its
// first hit nor its first page establishes uniqueness.
async fn records(registry: &Registry, ctx: &Ctx, read: &str, words: &str) -> Result<Matches> {
    let mut exact = Matches::default();
    let mut suffixed = Matches::default();
    let mut cursor = Value::Null;
    let wanted = spoken::normal_form(ctx.language(), words);
    loop {
        let page = registry
            .call(
                ctx,
                read,
                json!({"limit":xlarge_platform::page::MAX_LIMIT,"cursor":cursor}),
            )
            .await?;
        let rows = page["rows"]
            .as_array()
            .ok_or_else(|| AppError::internal("action.bad_input"))?;
        for row in rows {
            let Some(id) = row["id"].as_str() else {
                continue;
            };
            let Some(name) = row["name"].as_str().or_else(|| row["title"].as_str()) else {
                continue;
            };
            let key = spoken::normal_form(ctx.language(), name);
            if key == wanted {
                exact.add(id, name, row);
            } else if ctx.language() == "tr"
                && !key.is_empty()
                && wanted.starts_with(&key)
                && xlarge_platform::names::suffix_end(&wanted, key.len()) == wanted.len()
            {
                suffixed.add(id, name, row);
            }
        }
        let Some(next) = page["nextCursor"].as_str() else {
            break;
        };
        if cursor == next {
            return Err(AppError::internal("action.bad_input"));
        }
        cursor = json!(next);
    }
    Ok(if exact.count > 0 { exact } else { suffixed })
}
