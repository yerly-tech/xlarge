//! The chain read back for a person (spec 008): the workspace's audit log, and
//! one record's history.
//!
//! The server's rather than the platform's, like the shell: who may read a
//! record's history is whoever may read the record, and which module a kind of
//! record belongs to is known only to the registry this build was put together
//! from.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use xlarge_platform::audit::{self, Asked};
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;
use xlarge_platform::{entitlement, permission};

use crate::modules;

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "audit.list",
            // The whole workspace's log names the person behind every change,
            // so it is the owner's and the managers' (decided 2026-09-29):
            // `admin` is exactly those two roles.
            permission: "audit.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The workspace's audit log, newest first, filtered by person, action and time",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Asked = read(input.clone())?;
                    let page: Page = read(input)?;
                    listed(&ctx, &asked, &page).await
                })
            },
        },
        ActionDef {
            name: "audit.history",
            // Anybody signed in may ask; what they are shown is decided below,
            // by whether they may read the record the history is about.
            permission: permission::SHELL,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One record's history: every entry about it, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let about: About = read(input.clone())?;
                    let page: Page = read(input)?;
                    history(&ctx, &about, &page).await
                })
            },
        },
    ]
}

/// Which record's history.
#[derive(Debug, serde::Deserialize)]
struct About {
    kind: String,
    id: String,
}

/// The modules whose writes say they are about this kind of record, each
/// once: whose `read` a person needs to read one's history, or its
/// conversation (spec 077). None for a kind no write is about.
pub fn owners_of(kind: &str) -> Result<Vec<&'static str>> {
    owners()?
        .get(kind)
        .cloned()
        .ok_or_else(|| AppError::not_found("audit.no_such_kind").with("kind", kind))
}

/// The modules behind every kind, worked out from the registry once and kept:
/// which modules a build has does not change while it runs.
///
/// Building a registry reads every module's manifest, screens and words, on
/// the thread that asked, without a pause. This is asked by every read of a
/// conversation, so by a record's screen as it is drawn, by its follow stream
/// as it opens and at each of its pulses. Built each time it was a tenth of a
/// second of a debug build's thread, and in the browser walks' server, which
/// pulsed every twenty milliseconds, one open invoice held a thread for as long
/// as it was open (issue 349).
fn owners() -> Result<&'static Owners> {
    static OWNERS: OnceLock<Owners> = OnceLock::new();
    if let Some(owners) = OWNERS.get() {
        return Ok(owners);
    }
    let registry = modules::registry()?;
    let mut owners = Owners::new();
    for subject in registry
        .iter()
        .filter_map(|def| registry.subject_of(def.name))
    {
        owners
            .entry(subject.kind)
            .or_default()
            .push(entitlement::module_of(subject.action));
    }
    for modules in owners.values_mut() {
        modules.sort_unstable();
        modules.dedup();
    }
    Ok(OWNERS.get_or_init(|| owners))
}

/// The modules of each kind of record, by the kind.
type Owners = BTreeMap<&'static str, Vec<&'static str>>;

/// Whether this person may read a record of this kind: allowed every owning
/// module's `read`, in a workspace that has them all, and not narrowed away
/// from one (decided 2026-09-29). Answers the modules.
pub fn may_read_kind(ctx: &Ctx, kind: &str) -> Result<Vec<&'static str>> {
    let owners = owners_of(kind)?;
    let may_read = owners.iter().all(|module| {
        ctx.entitled().contains(*module)
            && permission::allows_for(ctx.principal(), &format!("{module}.read"))
    });
    if !may_read {
        return Err(AppError::forbidden("audit.not_yours_to_read").with("kind", kind));
    }
    Ok(owners)
}

async fn history(ctx: &Ctx, about: &About, page: &Page) -> Result<serde_json::Value> {
    // A record's history is for whoever may read the record (decided
    // 2026-09-29). The kind names the modules through the writes that
    // say they are about it; the person must be allowed every one's `read`, in
    // a workspace that has them all — a partner's history holds invoice's
    // entries beside partners' own (spec 020), and neither is shown to a
    // person who may not read the other.
    may_read_kind(ctx, &about.kind)?;
    // And the record is of a company they are in (specs 189, 199). One that is
    // not there is refused the same way, so the answer does not say which.
    if !company::may_read_record(ctx.handle(), &about.kind, &about.id).await? {
        return Err(AppError::forbidden("audit.not_yours_to_read").with("kind", &about.kind));
    }
    let asked = Asked {
        subject_kind: Some(about.kind.clone()),
        subject_id: Some(about.id.clone()),
        ..Asked::default()
    };
    listed(ctx, &asked, page).await
}

async fn listed(ctx: &Ctx, asked: &Asked, page: &Page) -> Result<serde_json::Value> {
    let listing = audit::read_back(ctx.handle(), asked, ctx.timezone(), page).await?;
    let words = modules::dictionary("en")?;
    let rows: Vec<serde_json::Value> = listing
        .rows
        .into_iter()
        .map(|line| {
            // What was done, in words where a module wrote some for it
            // (`audit.action.<action>`), and as the action's own name where
            // none did: the client shows a code it has no words for as it is.
            let words_for = format!("audit.action.{}", line.action);
            let what = if words.get(&words_for).is_some() {
                words_for
            } else {
                line.action.clone()
            };
            let fields = field_words(entitlement::module_of(&line.action), &line.changed, &words);
            let mut row = serde_json::to_value(&line).unwrap_or_default();
            row["what"] = serde_json::Value::String(what);
            row["changed"] = serde_json::json!(fields);
            row
        })
        .collect();
    Ok(serde_json::json!({ "rows": rows, "nextCursor": listing.next_cursor }))
}

/// The fields an entry changed as a person reads them: the acting module's
/// word for each (`<module>.field.<name>`) where it wrote one, and the field's
/// own name where it did not, in the order the chain gives them (rule 112).
///
/// The version every write moves on is the product's bookkeeping, not a field
/// anybody changed, and a list in which every entry says "version" says
/// nothing; it is left out here, and kept in the chain. So is the id, which
/// names the record rather than saying anything about it.
fn field_words(module: &str, changed: &[String], words: &serde_json::Value) -> Vec<String> {
    changed
        .iter()
        .filter(|field| {
            !matches!(
                field.as_str(),
                "id" | "version" | "updatedAt" | "updated_at"
            )
        })
        .map(|field| {
            let code = format!("{module}.field.{}", snake_case(field));
            if words.get(&code).is_some() {
                code
            } else {
                field.clone()
            }
        })
        .collect()
}

/// `taxNumber` as the dictionaries write it, `tax_number`.
fn snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for character in name.chars() {
        if character.is_ascii_uppercase() {
            out.push('_');
            out.push(character.to_ascii_lowercase());
        } else {
            out.push(character);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A conversation's every read asks whose record it is on. The registry
    /// takes long enough to build that a server held up by it stops answering
    /// writes, so it is built for the first question and no other.
    #[test]
    fn whose_a_record_is_does_not_build_the_registry_each_time() {
        let first = owners_of("invoice").expect("the invoice's owners");
        assert!(first.contains(&"invoice"), "{first:?}");
        let built = modules::registries_built();
        assert_eq!(owners_of("invoice").expect("asked again"), first);
        owners_of("partner").expect("another kind");
        let unknown = owners_of("nothing_like_it").expect_err("no such kind");
        assert_eq!(unknown.code, "audit.no_such_kind");
        assert_eq!(modules::registries_built(), built, "built again");
    }

    #[test]
    fn a_changed_field_is_shown_by_its_modules_word_and_the_version_is_left_out() {
        let words = serde_json::json!({
            "partners.field.tax_number": "Tax number",
            "partners.field.name": "Name",
        });
        let changed = ["name", "id", "taxNumber", "tint", "version"].map(String::from);
        assert_eq!(
            field_words("partners", &changed, &words),
            ["partners.field.name", "partners.field.tax_number", "tint"]
        );
    }
}
