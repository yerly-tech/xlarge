//! Expense claims (spec 113): a person's expenses for a month, line by line,
//! submitted, approved by somebody else or sent back with a reason, and paid.
//!
//! Every move is its own action, refused out of turn and at a version other
//! than the one read (524, 525). A line is written only while its claim is a
//! draft, in the same transaction as a write to the claim's own row: a line
//! and a submit at once meet on that one record, so a line can never slip
//! into a claim after it was submitted (the write-skew rule; `just rehearse
//! expenses`). The submit keeps what was asked for, the lines' gross then,
//! and the approval refuses where the lines say otherwise.
//!
//! The books are told through the outbox in the transaction that moves the
//! claim (spec 079): approved, one entry per category, its net to the
//! category's own account and its VAT to deduct against what is owed to the
//! person (479, 559); paid, what was owed against the account it was paid
//! from (478). A claim can be neither approved nor paid twice, so neither is
//! posted twice (525).

use rust_decimal::{Decimal, RoundingStrategy};
use xlarge_platform::books;
use xlarge_platform::books::CHECK_MONTH;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, Role, User};
use xlarge_platform::ids;
use xlarge_platform::notify::{Message, To};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::series;
use xlarge_platform::wire::tidy;

use crate::categories;
use crate::model::{
    At, ByCategory, Claim, ClaimChange, ClaimFilter, ClaimRow, Line, LineChange, LineRow, Listed,
    NewClaim, NewLine, Paying, Refusing,
};

/// The series a claim is numbered from: MSR-2026-0001. Each company counts
/// on its own key. The first company keeps this one.
pub const SERIES: &str = "expense.claim";

pub const STATES: [&str; 4] = ["draft", "submitted", "approved", "paid"];

/// Where a claim is paid from when nobody says: the bank (102).
pub const PAID_FROM: &str = "102";

// `app_user` grants nothing to the company session (spec 177), so an address
// is a blank here and `names` fills it on the editor connection afterwards.
const FIELDS: &str = "record::id(id) AS id, code, \
     record::id(company ?? type::record('company', 'the')) AS company, \
     record::id(person) AS person, \
     '' AS email, NONE AS name, title, period, currency, state, asked, \
     submitted_at, reason, \
     IF refused_by = NONE THEN NONE ELSE record::id(refused_by) END AS refused_by, refused_at, \
     IF approved_by = NONE THEN NONE ELSE record::id(approved_by) END AS approved_by, approved_at, \
     approved_on, posted_on ?? approved_on AS posted_on, \
     IF paid_by = NONE THEN NONE ELSE record::id(paid_by) END AS paid_by, paid_at, paid_on, \
     paid_from, \
     IF card = NONE THEN NONE ELSE record::id(card) END AS card, \
     IF card = NONE THEN NONE ELSE card.account END AS card_account, \
     bill_to, project, \
     IF reinvoice = NONE THEN NONE ELSE record::id(reinvoice) END AS reinvoice, \
     reinvoiced_at, created_at, version, \
     { LET $claim = $this.id; \
         <decimal> math::sum((SELECT VALUE net FROM expense_line WHERE claim = $claim)) } AS net, \
     { LET $claim = $this.id; \
         <decimal> math::sum((SELECT VALUE vat FROM expense_line WHERE claim = $claim)) } AS vat, \
     { LET $claim = $this.id; \
         <decimal> math::sum((SELECT VALUE gross FROM expense_line WHERE claim = $claim)) } AS gross, \
     { LET $claim = $this.id; \
         array::len((SELECT VALUE id FROM expense_line WHERE claim = $claim)) } AS lines";

const LINE_FIELDS: &str = "record::id(id) AS id, record::id(claim) AS claim, \
     claim.currency AS currency, day, \
     record::id(category) AS category, category.name AS category_name, \
     IF posted_account = NONE THEN category.account ELSE posted_account END AS account, \
     gross, vat_code, vat_rate, vat, net, note, file, file_name, \
     read";

const STALE: &str = "{\"code\":\"expense.stale\",\"field\":\"version\"}";
const NOT_A_DRAFT: &str = "{\"code\":\"expense.not_a_draft\",\"field\":\"state\"}";

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn stale(id: &str) -> AppError {
    AppError::new("expense.stale")
        .with("id", id)
        .on_field("version")
}

pub fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "expense.admin")
}

/// The company session cannot read `app_user`. The ids came back; the
/// addresses are read here, on the editor connection.
async fn names(handle: &Handle, row: &mut ClaimRow) -> Result<()> {
    let address = |id: String| async move {
        xlarge_platform::identity::get_by_id(handle, &id)
            .await
            .map(|user| user.email)
            .unwrap_or(id)
    };
    if let Ok(user) = xlarge_platform::identity::get_by_id(handle, &row.person).await {
        row.email = user.email;
        row.name = Some(user.name).filter(|name| !name.is_empty());
    }
    if let Some(id) = row.refused_by.clone() {
        row.refused_by = Some(address(id).await);
    }
    if let Some(id) = row.approved_by.clone() {
        row.approved_by = Some(address(id).await);
    }
    if let Some(id) = row.paid_by.clone() {
        row.paid_by = Some(address(id).await);
    }
    Ok(())
}

fn listed(row: ClaimRow) -> Listed {
    let standing = if row.state == "draft" && row.refused_at.is_some() {
        "refused".to_string()
    } else {
        row.state.clone()
    };
    Listed { row, standing }
}

pub async fn row(handle: &Handle, id: &str) -> Result<ClaimRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('expense_claim', $id) WHERE {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<ClaimRow> = found.take(0).map_err(AppError::from)?;
    let mut one = one.ok_or_else(|| AppError::not_found("expense.no_such_claim").with("id", id))?;
    names(handle, &mut one).await?;
    Ok(one)
}

/// A claim by its id or its number.
pub async fn row_named(handle: &Handle, named: &str) -> Result<ClaimRow> {
    match row(handle, named).await {
        Ok(found) => Ok(found),
        Err(_) => {
            let (open, companies) = company::bound(handle);
            let mut found = handle
                .company_read()
                .conn()
                .query(format!(
                    "SELECT {FIELDS} FROM expense_claim WHERE code = $code AND {READ_IN} ORDER BY id LIMIT 1"
                ))
                .bind(("xl_open", open))
                .bind(("xl_companies", companies))
                .bind(("code", named.trim().to_string()))
                .await
                .map_err(AppError::from)?;
            let one: Option<ClaimRow> = found.take(0).map_err(AppError::from)?;
            let mut one =
                one.ok_or_else(|| AppError::not_found("expense.no_such_claim").with("id", named))?;
            names(handle, &mut one).await?;
            Ok(one)
        }
    }
}

/// A claim is its person's, and anybody's to a manager or the owner.
fn may_see(ctx: &Ctx, claim: &ClaimRow) -> Result<()> {
    if claim.person == ctx.actor() || is_admin(ctx) {
        Ok(())
    } else {
        Err(AppError::forbidden("expense.not_yours"))
    }
}

/// A draft is changed by its person, or by a manager or the owner.
pub(crate) fn may_change(ctx: &Ctx, claim: &ClaimRow) -> Result<()> {
    may_see(ctx, claim)?;
    if claim.state == "draft" {
        Ok(())
    } else {
        Err(AppError::new("expense.not_a_draft").on_field("state"))
    }
}

pub(crate) async fn lines_of(handle: &Handle, claim: &str) -> Result<Vec<LineRow>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM expense_line
                 WHERE claim = type::record('expense_claim', $claim) ORDER BY day, created_at"
        ))
        .bind(("claim", claim.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// A claim's lines summed by category: what approving it posts.
pub fn by_category(lines: &[LineRow], currency: &str) -> Vec<ByCategory> {
    let mut out: Vec<ByCategory> = Vec::new();
    for line in lines {
        match out.iter_mut().find(|one| one.category == line.category) {
            Some(one) => {
                one.net += line.net;
                one.vat += line.vat;
                one.gross += line.gross;
            }
            None => out.push(ByCategory {
                category: line.category.clone(),
                category_name: line.category_name.clone(),
                account: line.account.clone(),
                currency: currency.to_string(),
                net: line.net,
                vat: line.vat,
                gross: line.gross,
            }),
        }
    }
    out
}

/// One claim, with its lines, its totals by category and what may be done
/// with it now.
pub async fn claim(ctx: &Ctx, id: &str) -> Result<Claim> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    may_see(ctx, &row)?;
    let lines = lines_of(handle, &row.id).await?;
    let admin = is_admin(ctx);
    let mine = row.person == ctx.actor();
    let draft = row.state == "draft";
    let may_read = draft && xlarge_platform::agents::model(handle).await?.is_some();
    let currency = row.currency.clone();
    Ok(Claim {
        by_category: by_category(&lines, &currency),
        may_submit: draft && !lines.is_empty(),
        may_decide: row.state == "submitted" && admin && !mine,
        may_reinvoice: crate::reinvoice::eligible(ctx, &row).is_ok(),
        may_pay: row.state == "approved" && admin,
        sent_back: draft && row.refused_at.is_some(),
        draft,
        mine,
        may_read,
        lines,
        listed: listed(row),
    })
}

/// The claims, newest first: one's own, or everybody's to a manager or the
/// owner who asks for them; by state, and searched by number and title.
pub async fn list(ctx: &Ctx, filter: ClaimFilter) -> Result<Listing<Listed>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    let everybody = is_admin(ctx) && tidy(filter.whose).as_deref() == Some("all");
    if !everybody {
        conditions.push("person = type::record('app_user', $me)");
        binds.push(("me", serde_json::json!(ctx.actor())));
    }
    match tidy(filter.state).as_deref() {
        None | Some("all") => {}
        Some("refused") => conditions.push("state = 'draft' AND refused_at != NONE"),
        Some(state) => {
            conditions.push("state = $state");
            binds.push(("state", serde_json::json!(state)));
        }
    }
    if page.searched().is_some() {
        // `person.email` is on `app_user`, which this session cannot read.
        // The people whose address matches are named here, and the page
        // matches their ids.
        let folded = xlarge_platform::i18n::fold_key(page.searched().unwrap_or(""));
        let people = xlarge_platform::identity::list_users(ctx.handle())
            .await?
            .into_iter()
            .filter(|user| {
                xlarge_platform::i18n::fold_key(&user.email).contains(&folded)
                    || xlarge_platform::i18n::fold_key(&user.name).contains(&folded)
            })
            .map(|user| user.id)
            .collect::<Vec<_>>();
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) OR fn::fold_key(title) CONTAINS fn::fold_key($query) OR record::id(person) IN $people)",
        );
        binds.push(("people", serde_json::json!(people)));
    }
    conditions.push(READ_IN);
    company::extend_binds(ctx.handle(), &mut binds);
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "expense_claim",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &ClaimRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let mut rows = listing.rows;
    for row in &mut rows {
        names(ctx.handle(), row).await?;
    }
    Ok(Listing {
        rows: rows.into_iter().map(listed).collect(),
        next_cursor: listing.next_cursor,
    })
}

fn a_month(period: Option<String>, ctx: &Ctx) -> Result<String> {
    match tidy(period) {
        Some(period) => chrono::NaiveDate::parse_from_str(&format!("{period}-01"), "%Y-%m-%d")
            .map(|_| period)
            .map_err(|_| AppError::new("expense.bad_period").on_field("period")),
        None => Ok(ctx.today().date.format("%Y-%m").to_string()),
    }
}

fn a_day(day: &str, field: &str) -> Result<String> {
    let day = day.trim();
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map(|_| day.to_string())
        .map_err(|_| AppError::new("expense.bad_day").on_field(field))
}

/// The series this company numbers claims from. The first company keeps the
/// key already printed. Another company counts from one, on its own key.
async fn the_series(handle: &Handle, company: &str) -> Result<String> {
    let key = company::series_key(SERIES, company);
    series::ensure(
        handle,
        series::NewSeries {
            key: key.clone(),
            prefix: "MSR-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await?;
    Ok(key)
}

async fn resume_claims(handle: &Handle, key: &str, year: &str, company: &str) -> Result<()> {
    series::resume(handle, key, year, async {
        let (open, companies) = company::bound(handle);
        handle
            .company_read()
            .conn()
            .query(format!(
                "SELECT VALUE code FROM expense_claim WHERE {READ_IN}
                 AND (company ?? type::record('company', 'the')) = type::record('company', $company)"
            ))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .bind(("company", company.to_owned()))
            .await?
            .check()
    })
    .await
}

/// A new claim, a draft (527), numbered, of whoever writes it.
pub async fn create(ctx: &Ctx, input: NewClaim) -> Result<Claim> {
    let handle = ctx.handle();
    let title = tidy(Some(input.title))
        .ok_or_else(|| AppError::new("expense.title_needed").on_field("title"))?;
    let period = a_month(input.period, ctx)?;
    let currency = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    let company = company::write_company(handle, None)?;
    let key = the_series(handle, &company).await?;
    let at = period[..4].to_owned();
    let take = series::taking(&key, &at, "code")?;
    let id = ids::new_id();
    let _one_at_a_time = series::hold(handle).await;
    resume_claims(handle, &key, &at, &company).await?;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('expense_claim', $id) SET code = $code, title = $title,
                 company = type::record('company', $company),
                 period = $period, currency = $currency,
                 person = type::record('app_user', $me);"
        ))
        .bind("id", &id)
        .bind("title", title)
        .bind("period", period)
        .bind("currency", currency)
        .bind("company", &company)
        .bind("me", ctx.actor())
        .run()
        .await?;
    drop(_one_at_a_time);
    claim(ctx, &id).await
}

/// A draft's title or month, at the version read where one is sent.
pub async fn update(ctx: &Ctx, change: ClaimChange) -> Result<Claim> {
    let handle = ctx.handle();
    let was = row(handle, &change.id).await?;
    ctx.remember(&was);
    may_change(ctx, &was)?;
    let version = change.version.unwrap_or(was.version);
    let period = match change.period {
        Some(period) => Some(a_month(Some(period), ctx)?),
        None => None,
    };
    let (open, companies) = company::bound(handle);
    let moving = period
        .as_ref()
        .filter(|month| month[..4] != was.period[..4]);
    let _turn = if moving.is_some() {
        Some(series::hold(handle).await)
    } else {
        None
    };
    let take = if let Some(month) = moving {
        let key = the_series(handle, &was.company).await?;
        // Save a legacy year's high-water mark before its highest code disappears.
        resume_claims(handle, &key, &was.period[..4], &was.company).await?;
        resume_claims(handle, &key, &month[..4], &was.company).await?;
        series::taking(&key, &month[..4], "code")?
    } else {
        String::new()
    };
    handle
        .guarded(format!(
            "{take}
             LET $changed = (UPDATE type::record('expense_claim', $id) SET code = $code ?? code,
                 title = $title ?? title, period = $period ?? period, version = version + 1
                 WHERE version = $version AND state = 'draft' AND {READ_IN} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", version)
        .bind("title", tidy(change.title))
        .bind("period", period)
        .run()
        .await?;
    claim(ctx, &was.id).await
}

/// What a line's gross is made of at a rate: its VAT, rounded in the claim currency,
/// and the net that is left.
pub fn split(gross: Decimal, rate: Decimal, places: u32) -> (Decimal, Decimal) {
    let vat = (gross * rate / (Decimal::ONE_HUNDRED + rate))
        .round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    (gross - vat, vat)
}

/// A purchase VAT code of the workspace's, with the per cent it has now; none
/// for no VAT.
async fn a_rate(handle: &Handle, code: Option<String>) -> Result<Option<(String, Decimal)>> {
    let Some(code) = tidy(code) else {
        return Ok(None);
    };
    match xlarge_module_tax::published::by_code(handle, &code).await? {
        Some(rate) if rate.side == "purchase" && !rate.archived => Ok(Some((rate.code, rate.rate))),
        _ => Err(AppError::not_found("expense.no_such_vat")
            .with("code", code)
            .on_field("vatCode")),
    }
}

/// The receipt a line names: an attachment of this workspace's, never a
/// scratch one.
async fn a_receipt(handle: &Handle, file: Option<String>) -> Result<Option<(String, String)>> {
    let Some(file) = tidy(file) else {
        return Ok(None);
    };
    let found = xlarge_platform::files::get(handle, &file)
        .await
        .map_err(|_| AppError::not_found("expense.no_such_file").on_field("file"))?;
    if found.retention == "scratch" || found.removed_at.is_some() {
        return Err(AppError::new("expense.no_such_file").on_field("file"));
    }
    Ok(Some((found.id, found.name)))
}

/// A line written on a draft, and the claim's row written with it, so a
/// submit at the same moment meets it there.
pub(crate) struct Writing<'a> {
    pub claim: &'a ClaimRow,
    pub day: String,
    pub category: String,
    pub gross: Decimal,
    pub rate: Option<(String, Decimal)>,
    pub note: Option<String>,
    pub file: Option<(String, String)>,
    pub read: bool,
}

pub(crate) async fn write_line(ctx: &Ctx, writing: Writing<'_>) -> Result<String> {
    let handle = ctx.handle();
    if writing.gross <= Decimal::ZERO {
        return Err(AppError::new("expense.gross_positive").on_field("gross"));
    }
    let (code, rate) = match writing.rate {
        Some((code, rate)) => (Some(code), rate),
        None => (None, Decimal::ZERO),
    };
    let places = xlarge_module_sales::published::places_of(handle, &writing.claim.currency).await?;
    let (net, vat) = split(writing.gross, rate, places);
    let id = ids::new_id();
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $touched = (UPDATE type::record('expense_claim', $claim) SET version = version + 1
                 WHERE state = 'draft' AND {READ_IN} RETURN VALUE id);
             IF array::len($touched) = 0 {{ THROW '{NOT_A_DRAFT}' }};
             CREATE type::record('expense_line', $id) SET
                 claim = type::record('expense_claim', $claim), day = $day,
                 category = type::record('expense_category', $category),
                 gross = <decimal> $gross, vat_code = $vat_code ?? NONE,
                 vat_rate = <decimal> $vat_rate, vat = <decimal> $vat, net = <decimal> $net,
                 note = $note ?? NONE, file = $file ?? NONE, file_name = $file_name ?? NONE,
                 read = $read;"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("claim", &writing.claim.id)
        .bind("id", &id)
        .bind("day", writing.day)
        .bind("category", writing.category)
        .bind("gross", writing.gross.to_string())
        .bind("vat_code", code)
        .bind("vat_rate", rate.to_string())
        .bind("vat", vat.to_string())
        .bind("net", net.to_string())
        .bind("note", writing.note)
        .bind("file", writing.file.as_ref().map(|(id, _)| id.clone()))
        .bind(
            "file_name",
            writing.file.as_ref().map(|(_, name)| name.clone()),
        )
        .bind("read", writing.read)
        .run()
        .await?;
    if let Some((file, _)) = &writing.file {
        xlarge_platform::files::set_about(handle, file, Some(&format!("expense_line:{id}")))
            .await?;
    }
    Ok(id)
}

/// One more expense on a draft: its day, its category, what was paid with its
/// VAT, a note and the receipt.
pub async fn add_line(ctx: &Ctx, input: NewLine) -> Result<Claim> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    may_change(ctx, &was)?;
    let day = a_day(&input.day, "day")?;
    let category = categories::named(handle, &input.category).await?;
    let rate = a_rate(handle, input.vat_code).await?;
    let file = a_receipt(handle, input.file).await?;
    write_line(
        ctx,
        Writing {
            claim: &was,
            day,
            category,
            gross: input.gross,
            rate,
            note: tidy(input.note),
            file,
            read: false,
        },
    )
    .await?;
    claim(ctx, &was.id).await
}

pub async fn line_row(handle: &Handle, id: &str) -> Result<LineRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM type::record('expense_line', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<LineRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("expense.no_such_line").with("id", id))
}

/// The claim a line hangs on, as this session may see it.
///
/// A claim outside the session is the same answer as a missing line. The load
/// of the line can stay; the code the caller sees must not say the row exists,
/// and no field of the line is used until this check has passed.
async fn claim_of_line(handle: &Handle, line_id: &str, claim_id: &str) -> Result<ClaimRow> {
    match row(handle, claim_id).await {
        Ok(of) => Ok(of),
        Err(err) if err.code == "expense.no_such_claim" => {
            Err(AppError::not_found("expense.no_such_line").with("id", line_id))
        }
        Err(err) => Err(err),
    }
}

/// One line, with its claim, and whether it may be changed.
pub async fn line(ctx: &Ctx, id: &str) -> Result<Line> {
    let handle = ctx.handle();
    let row = line_row(handle, id).await?;
    let of = claim_of_line(handle, id, &row.claim).await?;
    may_see(ctx, &of)?;
    Ok(Line {
        has_file: row.file.is_some(),
        draft: of.state == "draft",
        claim_ref: vec![serde_json::json!({ "id": of.id, "label": of.code })],
        claim_code: of.code,
        row,
    })
}

/// A line's receipt, for its download.
pub async fn receipt_of(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let found = line(ctx, id).await?;
    let file = found
        .row
        .file
        .clone()
        .ok_or_else(|| AppError::not_found("expense.no_file").on_field("id"))?;
    Ok(serde_json::json!({ "rows": [found.row], "printed": { "file": file } }))
}

/// A line of a draft changed: its VAT worked out again from its gross and its
/// code, and no longer marked as read from the receipt once its person has
/// put it right.
pub async fn update_line(ctx: &Ctx, change: LineChange) -> Result<Line> {
    let handle = ctx.handle();
    let was = line_row(handle, &change.id).await?;
    let of = claim_of_line(handle, &change.id, &was.claim).await?;
    ctx.remember(&was);
    may_change(ctx, &of)?;
    let day = match change.day {
        Some(day) => a_day(&day, "day")?,
        None => was.day.clone(),
    };
    let category = match change.category {
        Some(category) => categories::named(handle, &category).await?,
        None => was.category.clone(),
    };
    let gross = change.gross.unwrap_or(was.gross);
    if gross <= Decimal::ZERO {
        return Err(AppError::new("expense.gross_positive").on_field("gross"));
    }
    let rate = match change.vat_code {
        Some(code) => a_rate(handle, Some(code)).await?,
        None => was.vat_code.clone().map(|code| (code, was.vat_rate)),
    };
    let (code, rate) = match rate {
        Some((code, rate)) => (Some(code), rate),
        None => (None, Decimal::ZERO),
    };
    let places = xlarge_module_sales::published::places_of(handle, &of.currency).await?;
    let (net, vat) = split(gross, rate, places);
    let file = match change.file {
        Some(file) => a_receipt(handle, Some(file)).await?,
        None => was.file.clone().zip(was.file_name.clone()),
    };
    let note = match change.note {
        Some(note) => tidy(Some(note)),
        None => was.note.clone(),
    };
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $touched = (UPDATE type::record('expense_claim', $claim) SET version = version + 1
                 WHERE state = 'draft' AND {READ_IN} RETURN VALUE id);
             IF array::len($touched) = 0 {{ THROW '{NOT_A_DRAFT}' }};
             UPDATE type::record('expense_line', $id) SET day = $day,
                 category = type::record('expense_category', $category),
                 gross = <decimal> $gross, vat_code = $vat_code ?? NONE,
                 vat_rate = <decimal> $vat_rate, vat = <decimal> $vat, net = <decimal> $net,
                 note = $note ?? NONE, file = $file ?? NONE, file_name = $file_name ?? NONE,
                 read = false;"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("claim", &of.id)
        .bind("id", &was.id)
        .bind("day", day)
        .bind("category", category)
        .bind("gross", gross.to_string())
        .bind("vat_code", code)
        .bind("vat_rate", rate.to_string())
        .bind("vat", vat.to_string())
        .bind("net", net.to_string())
        .bind("note", note)
        .bind("file", file.as_ref().map(|(id, _)| id.clone()))
        .bind("file_name", file.as_ref().map(|(_, name)| name.clone()))
        .run()
        .await?;
    if let Some((file, _)) = &file {
        xlarge_platform::files::set_about(handle, file, Some(&format!("expense_line:{}", was.id)))
            .await?;
    }
    line(ctx, &was.id).await
}

/// A line taken off a draft.
pub async fn remove_line(ctx: &Ctx, id: &str) -> Result<Claim> {
    let handle = ctx.handle();
    let was = line_row(handle, id).await?;
    let of = claim_of_line(handle, id, &was.claim).await?;
    ctx.remember(&was);
    may_change(ctx, &of)?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $touched = (UPDATE type::record('expense_claim', $claim) SET version = version + 1
                 WHERE state = 'draft' AND {READ_IN} RETURN VALUE id);
             IF array::len($touched) = 0 {{ THROW '{NOT_A_DRAFT}' }};
             DELETE type::record('expense_line', $id);"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("claim", &of.id)
        .bind("id", &was.id)
        .run()
        .await?;
    claim(ctx, &of.id).await
}

/// A draft with lines submitted at the version read (524), what it asks for
/// kept, and the managers told.
pub async fn submit(ctx: &Ctx, at: At) -> Result<Claim> {
    let handle = ctx.handle();
    let was = row(handle, &at.id).await?;
    may_change(ctx, &was)?;
    if was.version != at.version {
        return Err(stale(&at.id));
    }
    if was.lines == 0 {
        return Err(AppError::new("expense.no_lines"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $claim = type::record('expense_claim', $id);
             LET $asked = <decimal> math::sum((SELECT VALUE gross FROM expense_line WHERE claim = $claim));
             LET $moved = (UPDATE $claim SET state = 'submitted', asked = $asked,
                 submitted_at = time::now(), version = version + 1
                 WHERE version = $version AND state = 'draft' AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", at.version)
        .run()
        .await?;
    let now = row(handle, &was.id).await?;
    tell_managers(ctx, &now).await?;
    claim(ctx, &was.id).await
}

/// A submitted claim approved by somebody other than its person (four eyes,
/// spec 037), and due to the books: one entry per category (479, 559),
/// posted from the lines, which must still be what was asked for.
pub async fn approve(ctx: &Ctx, at: At) -> Result<Claim> {
    let handle = ctx.handle();
    let was = row(handle, &at.id).await?;
    if !is_admin(ctx) {
        return Err(AppError::forbidden("expense.not_yours"));
    }
    if was.person == ctx.actor() {
        return Err(AppError::forbidden("expense.needs_another"));
    }
    if was.version != at.version {
        return Err(stale(&at.id));
    }
    if was.state != "submitted" {
        return Err(AppError::new("expense.not_now").on_field("state"));
    }
    let entry = books::statement();
    let month_end = chrono::NaiveDate::parse_from_str(&format!("{}-01", was.period), "%Y-%m-%d")
        .ok()
        .and_then(|day| day.checked_add_months(chrono::Months::new(1)))
        .and_then(|day| day.pred_opt())
        .ok_or_else(|| AppError::new("expense.bad_period").on_field("period"))?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "{CHECK_MONTH}
             LET $books_day = IF $month_closed OR $approved_on < $month_end THEN $approved_on ELSE $month_end END;
             LET $claim = type::record('expense_claim', $id);
             LET $moved = (UPDATE $claim SET state = 'approved',
                 approved_by = type::record('app_user', $me), approved_at = time::now(),
                 approved_on = $approved_on, posted_on = $books_day, version = version + 1
                 WHERE version = $version AND state = 'submitted' AND {READ_IN} RETURN VALUE asked);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             LET $lines = (SELECT id, category, gross, vat, category.account AS posted
                 FROM expense_line WHERE claim = $claim);
             IF <decimal> math::sum($lines.gross) != $moved[0] {{
                 THROW '{{\"code\":\"expense.does_not_add_up\",\"field\":\"state\"}}'
             }};
             FOR $line IN $lines {{
                 UPDATE expense_line SET posted_account = $line.posted
                     WHERE id = $line.id AND posted_account = NONE;
             }};
             FOR $category IN array::distinct($lines.category) {{
                 LET $mine = $lines[WHERE category = $category];
                 LET $books_document = string::concat('expense:', $id, ':', record::id($category));
                 LET $books_amount = <decimal> math::sum($mine.gross);
                 LET $books_vat = <decimal> math::sum($mine.vat);
                 LET $books_account = $mine[0].posted;
                 {entry};
             }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", at.version)
        .bind("me", ctx.actor())
        .bind("books_company", &was.company)
        .bind("books_kind", books::kind::EXPENSE_CLAIM)
        .bind("approved_on", today(ctx))
        .bind("month", &was.period)
        .bind("month_end", month_end.to_string())
        .bind("books_reference", &was.code)
        .bind("books_partner", None::<String>)
        .run()
        .await?;
    let now = row(handle, &was.id).await?;
    tell_person(ctx, &now, "approved").await?;
    claim(ctx, &was.id).await
}

/// A submitted claim sent back to its person as a draft, with the reason
/// they are told and the draft shows.
pub async fn refuse(ctx: &Ctx, asked: Refusing) -> Result<Claim> {
    let handle = ctx.handle();
    let was = row(handle, &asked.id).await?;
    if !is_admin(ctx) {
        return Err(AppError::forbidden("expense.not_yours"));
    }
    if was.person == ctx.actor() {
        return Err(AppError::forbidden("expense.needs_another"));
    }
    let reason = tidy(Some(asked.reason))
        .ok_or_else(|| AppError::new("expense.reason_needed").on_field("reason"))?;
    if was.version != asked.version {
        return Err(stale(&asked.id));
    }
    if was.state != "submitted" {
        return Err(AppError::new("expense.not_now").on_field("state"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('expense_claim', $id) SET state = 'draft',
                 reason = $reason, refused_by = type::record('app_user', $me),
                 refused_at = time::now(), asked = NONE, submitted_at = NONE,
                 version = version + 1
                 WHERE version = $version AND state = 'submitted' AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", asked.version)
        .bind("reason", reason)
        .bind("me", ctx.actor())
        .run()
        .await?;
    let now = row(handle, &was.id).await?;
    tell_person(ctx, &now, "refused").await?;
    claim(ctx, &was.id).await
}

/// An approved claim paid to its person, from the account it was paid from,
/// and due to the books (478): what was owed, against that account.
pub async fn pay(ctx: &Ctx, paying: Paying) -> Result<Claim> {
    let handle = ctx.handle();
    let was = row(handle, &paying.id).await?;
    if !is_admin(ctx) {
        return Err(AppError::forbidden("expense.not_yours"));
    }
    if was.version != paying.version {
        return Err(stale(&paying.id));
    }
    if was.state != "approved" {
        return Err(AppError::new("expense.not_now").on_field("state"));
    }
    let account = tidy(paying.account)
        .or_else(|| was.card_account.clone())
        .unwrap_or_else(|| PAID_FROM.to_string())
        .to_ascii_uppercase();
    categories::an_account(&account, "account")?;
    let day = match tidy(paying.day) {
        Some(day) => a_day(&day, "day")?,
        None => today(ctx),
    };
    let entry = books::statement();
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('expense_claim', $id) SET state = 'paid',
                 paid_by = type::record('app_user', $me), paid_at = time::now(),
                 paid_on = $books_day, paid_from = $books_account, version = version + 1
                 WHERE version = $version AND state = 'approved' AND {READ_IN} RETURN VALUE asked);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             LET $books_amount = $moved[0];
             {entry};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", paying.version)
        .bind("me", ctx.actor())
        .bind("books_company", &was.company)
        .bind("books_document", format!("expense_paid:{}", was.id))
        .bind("books_kind", books::kind::EXPENSE_PAID)
        .bind("books_day", day)
        .bind("books_reference", &was.code)
        .bind("books_partner", None::<String>)
        .bind("books_account", account)
        .run()
        .await?;
    let now = row(handle, &was.id).await?;
    tell_person(ctx, &now, "paid").await?;
    claim(ctx, &was.id).await
}

/// The person told of their claim's move, once a move, never by themselves.
async fn tell_person(ctx: &Ctx, claim: &ClaimRow, what: &str) -> Result<()> {
    if claim.person == ctx.actor() {
        return Ok(());
    }
    raise(ctx, claim, To::Person(claim.person.clone()), what).await
}

/// The managers of the claim's company told it waits for them. Nobody approves
/// their own, so its person is left out before anybody is counted. A company
/// with nobody else who signs in and may approve it leaves it to the owner; an
/// owner's own claim is then another owner's.
async fn tell_managers(ctx: &Ctx, claim: &ClaimRow) -> Result<()> {
    let others = |user: &User| user.id != claim.person && user.state != "deleted";
    let own = ctx.handle().only_in(&claim.company)?;
    let mut managers = identity::list_users(&own).await?;
    managers.retain(|user| others(user) && matches!(user.role.as_str(), "manager" | "owner"));
    if managers.iter().all(|manager| manager.state == "disabled") {
        let person = identity::get_by_id(ctx.handle(), &claim.person).await?;
        if person.role != Role::Owner.as_str() {
            return raise(ctx, claim, To::Role(Role::Owner), "submitted").await;
        }
        managers = identity::list_users(ctx.handle()).await?;
        managers.retain(|user| others(user) && user.role == Role::Owner.as_str());
    }
    for manager in managers {
        raise(ctx, claim, To::Person(manager.id.clone()), "submitted").await?;
    }
    Ok(())
}

async fn raise(ctx: &Ctx, claim: &ClaimRow, to: To, what: &str) -> Result<()> {
    let code = format!("expense.alert.{what}");
    let whom = match &to {
        To::Person(person) => person.clone(),
        _ => String::new(),
    };
    let rule = format!("expense.{what}@{}@{whom}", claim.version);
    xlarge_platform::notify::raise(
        ctx.handle(),
        Message::to(to, &code)
            .with(serde_json::json!({
                "code": claim.code,
                "title": claim.title,
                "reason": claim.reason.clone().unwrap_or_default(),
            }))
            .pointing_at("screen:expense.claim")
            .in_company(claim.company.clone())
            .once_about(rule, claim.id.clone())
            .sent_by(ctx.actor().to_string()),
    )
    .await
    .map(|_| ())
}
