//! Turn a reading into navigation. No action named by the sentence runs.
use serde_json::{Value, json};
use tokio::time::{Duration, Instant, timeout_at};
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
    // All record fields in one sentence share the same lookup budget.
    let deadline = Instant::now() + Duration::from_millis(750);
    for (field, value) in hit.fields {
        let SpokenField::Record(read) = &entry.fields[field] else {
            // Free text must never travel in a navigation address.
            return Ok(json!({"kind":"clarify"}));
        };
        if registry.authorize(ctx, read).is_err() {
            return Ok(none);
        }
        let named = registry
            .answers_by_name(read)
            .then(|| spoken::normal_form(ctx.language(), value.words));
        let Some(matches) = records(ctx.language(), value.words, deadline, |cursor| {
            let mut input = json!({"limit":xlarge_platform::page::MAX_LIMIT,"cursor":cursor});
            if let Some(named) = &named {
                input["named"] = json!(named);
            }
            registry.call(ctx, read, input)
        })
        .await?
        else {
            return Ok(json!({"kind":"clarify"}));
        };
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
// first hit nor its first page establishes uniqueness. A list that answers by
// name is asked for the name alone and may answer other names with it, so its
// pages are read and compared the same way.
async fn records<F: Future<Output = Result<Value>> + Send>(
    language: &str,
    words: &str,
    deadline: Instant,
    fetch: impl Fn(Value) -> F,
) -> Result<Option<Matches>> {
    let mut exact = Matches::default();
    let mut suffixed = Matches::default();
    let mut cursor = Value::Null;
    let wanted = spoken::normal_form(language, words);
    loop {
        // An unread page can change even an exact match into a choice.
        if Instant::now() >= deadline {
            return Ok(None);
        }
        let Ok(page) = timeout_at(deadline, fetch(cursor.clone())).await else {
            return Ok(None);
        };
        let page = page?;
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
            let key = spoken::normal_form(language, name);
            if key == wanted {
                exact.add(id, name, row);
            } else if language == "tr"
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
    Ok(Some(if exact.count > 0 { exact } else { suffixed }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_name_on_the_first_page_is_not_unique_until_the_last_page() {
        let first = json!({"rows":[{"id":"a","name":"Twin"}],"nextCursor":"next"});
        let first = &first;
        let result = records(
            "en",
            "Twin",
            Instant::now() + Duration::from_millis(20),
            |cursor: Value| async move {
                if cursor.is_null() {
                    return Ok(first.clone());
                }
                assert_eq!(cursor, "next");
                tokio::time::sleep(Duration::from_millis(100)).await;
                Ok(json!({"rows":[]}))
            },
        )
        .await
        .unwrap();
        assert!(result.is_none());

        let matches = records(
            "en",
            "Twin",
            Instant::now() + Duration::from_secs(1),
            |cursor: Value| async move {
                if cursor.is_null() {
                    return Ok(first.clone());
                }
                assert_eq!(cursor, "next");
                Ok(json!({"rows":[{"id":"b","name":"Twin"}]}))
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(matches.count, 2);
    }
}
