//! The actions and subjects this module publishes.

use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};

use super::{archive, create, get, restore, set_auto_post, suppliers, update};
use crate::depth;
use crate::model::{
    NewPartner, NewPartnerBank, NewPartnerTag, NewPlace, PartnerEdit, PartnerTagChange,
    PartnerTagSet,
};

/// What this module publishes. The registry turns each of these into an HTTP
/// endpoint, an entry in the API document, a tool an agent may call, and the
/// action name a button carries.
/// What each of this module's writes is about, for the chain (spec 008): the
/// kind of record, and the field its id is in. A record's history is the
/// chain's entries about it, so a write left out here is recorded but not
/// findable from its record.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "partners.create",
        kind: "partner",
        id: "id",
    },
    SubjectDef {
        action: "partners.update",
        kind: "partner",
        id: "id",
    },
    SubjectDef {
        action: "partners.archive",
        kind: "partner",
        id: "id",
    },
    SubjectDef {
        action: "partners.restore",
        kind: "partner",
        id: "id",
    },
    // The kept partner, whichever was named first.
    SubjectDef {
        action: "partners.merge",
        kind: "partner",
        id: "kept",
    },
    SubjectDef {
        action: "partners.add_tag",
        kind: "partner_tag",
        id: "id",
    },
    SubjectDef {
        action: "partners.update_tag",
        kind: "partner_tag",
        id: "id",
    },
    SubjectDef {
        action: "partners.set_tags",
        kind: "partner",
        id: "id",
    },
    SubjectDef {
        action: "partners.add_place",
        kind: "partner",
        id: "id",
    },
    // A bank account is in its partner's history: the partner's screen reads
    // the chain by `kind = "partner"`.
    SubjectDef {
        action: "partners.add_bank",
        kind: "partner",
        id: "partner",
    },
    SubjectDef {
        action: "partners.archive_bank",
        kind: "partner",
        id: "partner",
    },
    SubjectDef {
        action: "partners.set_auto_post",
        kind: "partner",
        id: "id",
    },
];

/// What is a person's on a partner (spec 030): a partner may be one — a sole
/// trader, a customer buying for themselves — and its tax number is then their
/// national identity number. Every action here keeps these out of the audit
/// chain, which records that one was set, changed or cleared and never what
/// it held, because the chain is never rewritten and erasure has to be able to
/// keep its word. The figures a document needs are in its own copy: an issued
/// invoice keeps who it was issued to. The same list as `[[personal]]` in
/// `module.toml`, as the wire spells it.
const BANK_PERSONAL: &[&str] = &["iban", "holder", "bic"];

const PERSONAL: &[&str] = &[
    "name",
    "taxNumber",
    "email",
    "phone",
    "address",
    "city",
    "street",
    "streetNumber",
    "unit",
    "zip",
    "country",
    "province",
    "district",
    "firstName",
    "familyName",
    "gln",
    "leitwegId",
    "endpointScheme",
    "endpointId",
];

/// What the list keeps out of the chain: the same, and the whole name it is
/// asked for, which is a person's as much as the one it finds.
const LISTED: &[&str] = &{
    let mut all = ["named"; PERSONAL.len() + 1];
    let mut at = 0;
    while at < PERSONAL.len() {
        all[at] = PERSONAL[at];
        at += 1;
    }
    all
};

pub fn definitions() -> Vec<ActionDef> {
    let mut actions = vec![
        ActionDef {
            name: "partners.create",
            permission: "partners.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a partner",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewPartner = xlarge_platform::wire::read(input)?;
                    let partner = create(ctx.handle(), input).await?;
                    to_output(&partner)
                })
            },
        },
        ActionDef {
            name: "partners.get",
            permission: "partners.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One partner by id",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ById = xlarge_platform::wire::read(input)?;
                    let partner = get(ctx.handle(), &args.id).await?;
                    let mut data = to_output(&partner)?;
                    crate::company_data::fill_control(
                        &mut data,
                        crate::company_data::lookup().as_ref(),
                    );
                    Ok(data)
                })
            },
        },
        ActionDef {
            name: "partners.list",
            permission: "partners.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of partners",
            personal: LISTED,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ListArgs = xlarge_platform::wire::read(input)?;
                    let listing = super::records::list_of(
                        ctx.handle(),
                        args.page,
                        args.include_archived,
                        args.kind,
                        args.email_required,
                        args.named.as_deref(),
                    )
                    .await?;
                    xlarge_platform::page::answer(listing).await
                })
            },
        },
        ActionDef {
            name: "partners.suppliers",
            permission: "partners.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of the suppliers in use",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    to_output(&suppliers(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "partners.update",
            permission: "partners.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a partner",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: UpdateArgs = xlarge_platform::wire::read(input)?;
                    // What it looked like before, for the audit entry. Nothing
                    // generic could fetch this: only the handler knows what it
                    // is about to change.
                    ctx.remember(&get(ctx.handle(), &args.id).await?);
                    let partner = update(ctx.handle(), &args.id, args.edit).await?;
                    to_output(&partner)
                })
            },
        },
        ActionDef {
            name: "partners.archive",
            permission: "partners.write",
            kind: ActionKind::Write,
            // Archiving hides a partner from every list in the product, so a
            // person is asked first and an agent has to surface the question.
            confirm: true,
            script_safe: false,
            summary: "Put a partner away without deleting it",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ArchiveArgs = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &args.id).await?);
                    let partner = archive(ctx.handle(), &args.id, args.version).await?;
                    to_output(&partner)
                })
            },
        },
        ActionDef {
            name: "partners.restore",
            permission: "partners.write",
            kind: ActionKind::Write,
            // No confirm: putting something back is the undo, and asking twice
            // before undoing is what makes people stop reading the question.
            confirm: false,
            script_safe: false,
            summary: "Bring a partner back from the archive",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ArchiveArgs = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &args.id).await?);
                    let partner = restore(ctx.handle(), &args.id, args.version).await?;
                    to_output(&partner)
                })
            },
        },
        ActionDef {
            name: "partners.duplicates",
            permission: "partners.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of partners that share a name, a tax number or an e-mail",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = if input.is_null() {
                        Page::default()
                    } else {
                        xlarge_platform::wire::read(input)?
                    };
                    let listing = crate::merge::duplicates(ctx.handle(), &page).await?;
                    xlarge_platform::page::answer(listing).await
                })
            },
        },
        ActionDef {
            name: "partners.merge_card",
            permission: "partners.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The two partners a merge would join, and which one stays",
            personal: &["one", "other", "kept"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: MergeArgs = xlarge_platform::wire::read(input)?;
                    to_output(&crate::merge::decision(ctx.handle(), &args.id, &args.other).await?)
                })
            },
        },
        ActionDef {
            name: "partners.merge",
            permission: "partners.write",
            kind: ActionKind::Write,
            // It archives a partner: a person is asked first.
            confirm: true,
            script_safe: false,
            summary: "Join two duplicate partners into the older one; the other is archived and its documents move once",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: MergeArgs = xlarge_platform::wire::read(input)?;
                    // The chain's entry is about the partner that is kept,
                    // with it as it was before.
                    let kept = crate::merge::kept_of(ctx.handle(), &args.id, &args.other).await?;
                    ctx.remember(&get(ctx.handle(), &kept).await?);
                    let merged =
                        crate::merge::merge(ctx.handle(), ctx.actor(), &args.id, &args.other)
                            .await?;
                    to_output(&merged)
                })
            },
        },
        ActionDef {
            name: "partners.geocode",
            permission: "partners.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Fill a partner's coordinates from its address through the geocoding port",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: crate::places::Geocoding = xlarge_platform::wire::read(input)?;
                    let partner =
                        crate::places::geocode(ctx.handle(), &asked.id, asked.version).await?;
                    to_output(&partner)
                })
            },
        },
        ActionDef {
            name: "partners.fill_from_company",
            permission: "partners.write",
            kind: ActionKind::Write,
            // It replaces what the card says with what the registry knows.
            confirm: true,
            script_safe: false,
            summary: "Fill a partner's name, tax number and address from the company registry, by the tax number, e-mail domain or name already there",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: crate::company_data::Filling = xlarge_platform::wire::read(input)?;
                    let before = crate::actions::get(ctx.handle(), &asked.id).await?;
                    ctx.remember(&before);
                    let partner =
                        crate::company_data::fill(ctx.handle(), &asked.id, asked.version).await?;
                    to_output(&partner)
                })
            },
        },
        ActionDef {
            name: "partners.suggest_address",
            permission: "partners.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Places a partial address may be, through the same geocoding port",
            personal: &[],
            handler: |_ctx, input| {
                Box::pin(async move {
                    let asked: crate::places::Suggestion = xlarge_platform::wire::read(input)?;
                    to_output(&serde_json::json!({
                        "items": crate::places::suggestions(asked).await?
                    }))
                })
            },
        },
        ActionDef {
            name: "partners.map",
            permission: "partners.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The partners with a place, and the tile address this server's map page uses",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { crate::places::page(ctx.handle()).await }),
        },
        // The mail add-in's look-up (spec 192, group E): a sender's address,
        // and the partner it belongs to.
        ActionDef {
            name: "partners.set_auto_post",
            permission: "partners.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Let the daily job post this partner's future drafts on their own day, or stop it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: AutoPostArgs = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &args.id).await?);
                    if args.auto_post {
                        crate::autopost::whole(&ctx, &args.id).await?;
                    }
                    let partner =
                        set_auto_post(ctx.handle(), &args.id, args.version, args.auto_post).await?;
                    to_output(&partner)
                })
            },
        },
        ActionDef {
            name: "partners.by_email",
            permission: "partners.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The partner whose e-mail address this is, for the mail add-in",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let sender: crate::addin::Sender = xlarge_platform::wire::read(input)?;
                    to_output(&crate::addin::by_email(ctx.handle(), &sender).await?)
                })
            },
        },
    ];
    actions.push(
        xlarge_platform::similar::definition("partners")
            .expect("partners declares a similar source"),
    );
    actions.extend([
        ActionDef {
            name: "partners.tags",
            permission: "partners.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tags a partner can carry",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    let rows = depth::tags(ctx.handle(), page.searched()).await?;
                    to_output(&serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "partners.add_tag",
            permission: "partners.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a tag a partner can carry",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewPartnerTag = xlarge_platform::wire::read(input)?;
                    to_output(&depth::add_tag(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "partners.update_tag",
            permission: "partners.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Rename or archive a partner tag",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: PartnerTagChange = xlarge_platform::wire::read(input)?;
                    ctx.remember(&depth::tag(ctx.handle(), &change.id).await?);
                    to_output(&depth::update_tag(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "partners.set_tags",
            permission: "partners.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Set the tags a partner carries, replacing the ones it had",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: PartnerTagSet = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &input.id).await?);
                    to_output(
                        &depth::set_tags(ctx.handle(), &input.id, input.version, input.tags)
                            .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "partners.add_place",
            permission: "partners.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a contact or an invoice or delivery address under a company",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewPlace = xlarge_platform::wire::read(input)?;
                    to_output(&depth::add_place(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "partners.places",
            permission: "partners.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The contacts and addresses under a company",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ById = xlarge_platform::wire::read(input)?;
                    let rows = depth::places(ctx.handle(), &args.id).await?;
                    to_output(&serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "partners.add_bank",
            permission: "partners.write",
            kind: ActionKind::Write,
            confirm: false,
            // Behind the money gate (`[gates]`): the account a supplier is
            // paid into.
            script_safe: false,
            summary: "Record a bank account for a partner",
            personal: BANK_PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewPartnerBank = xlarge_platform::wire::read(input)?;
                    to_output(&depth::add_bank(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "partners.banks",
            permission: "partners.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The bank accounts recorded for a partner",
            personal: BANK_PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ById = xlarge_platform::wire::read(input)?;
                    let rows = depth::banks(ctx.handle(), &args.id).await?;
                    to_output(&serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "partners.archive_bank",
            permission: "partners.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a partner's bank account away without deleting it",
            personal: BANK_PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: ArchiveArgs = xlarge_platform::wire::read(input)?;
                    ctx.remember(&depth::bank(ctx.handle(), &args.id).await?);
                    to_output(&depth::archive_bank(ctx.handle(), &args.id, args.version).await?)
                })
            },
        },
    ]);
    actions
}

#[derive(serde::Deserialize)]
struct ById {
    id: String,
}

#[derive(serde::Deserialize)]
struct ListArgs {
    #[serde(flatten, default)]
    page: Page,
    #[serde(default, alias = "includeArchived")]
    include_archived: bool,
    /// A whole name: only the rows that may have it.
    #[serde(default)]
    named: Option<String>,
    kind: Option<crate::published::Party>,
    #[serde(default, rename = "emailRequired")]
    email_required: bool,
}

#[derive(serde::Deserialize)]
struct UpdateArgs {
    id: String,
    #[serde(flatten)]
    edit: PartnerEdit,
}

#[derive(serde::Deserialize)]
struct MergeArgs {
    id: String,
    other: String,
}

#[derive(serde::Deserialize)]
struct ArchiveArgs {
    id: String,
    version: i64,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AutoPostArgs {
    id: String,
    version: i64,
    auto_post: bool,
}

fn to_output<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}
