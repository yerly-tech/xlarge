//! The risk register (spec 115, decisions 4 and 5): hazards by place or task,
//! scored by likelihood and severity before and after their controls, the
//! score read as their product and banded; reviewed on a cycle, each review
//! kept and the next day moved; those due listed and rung to their owner a
//! week before, once.

use chrono::{Months, NaiveDate};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::series;
use xlarge_platform::wire::tidy;

use crate::model::{NewRisk, Review, Reviewing, Risk, RiskChange, RiskFilter, RiskListed, RiskRow};

/// The series a risk is numbered from: RSK-0001.
pub const SERIES: &str = "ohs.risk";

const FIELDS: &str = "record::id(id) AS id, code, hazard, place, likelihood_before, \
     severity_before, likelihood_after, severity_after, controls, owner.email AS owner, \
     cycle_months, next_review, archived, version";

const STALE: &str = "{\"code\":\"ohs.stale\",\"field\":\"version\"}";

/// Low up to 4, medium up to 12, high above.
pub fn band(score: i64) -> &'static str {
    match score {
        ..=4 => "low",
        5..=12 => "medium",
        _ => "high",
    }
}

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn months_after(day: &str, months: i64) -> Result<String> {
    let start = NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map_err(|_| AppError::new("ohs.bad_day").on_field("day"))?;
    let months = u32::try_from(months).map_err(|_| AppError::new("ohs.bad_cycle"))?;
    start
        .checked_add_months(Months::new(months))
        .map(|day| day.format("%Y-%m-%d").to_string())
        .ok_or_else(|| AppError::new("ohs.bad_day").on_field("day"))
}

fn week_after(day: &str) -> String {
    NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map(|day| {
            (day + chrono::Duration::days(7))
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_else(|_| day.to_string())
}

fn a_score(value: i64, field: &str) -> Result<i64> {
    if (1..=5).contains(&value) {
        Ok(value)
    } else {
        Err(AppError::new("ohs.bad_score").on_field(field))
    }
}

fn a_cycle(value: i64) -> Result<i64> {
    if (1..=120).contains(&value) {
        Ok(value)
    } else {
        Err(AppError::new("ohs.bad_cycle").on_field("cycleMonths"))
    }
}

fn listed(row: RiskRow, today: &str) -> RiskListed {
    let score_before = row.likelihood_before * row.severity_before;
    let score_after = row.likelihood_after * row.severity_after;
    let review = if row.archived {
        "fine"
    } else if row.next_review.as_str() < today {
        "overdue"
    } else if row.next_review <= week_after(today) {
        "due"
    } else {
        "fine"
    };
    RiskListed {
        score_before,
        score_after,
        band_before: band(score_before).into(),
        band_after: band(score_after).into(),
        review: review.into(),
        row,
    }
}

pub async fn row(handle: &Handle, id: &str) -> Result<RiskRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('ohs_risk', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<RiskRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("ohs.no_such_risk").with("id", id))
}

async fn may_review(ctx: &Ctx, was: &RiskRow) -> Result<()> {
    let me = xlarge_platform::identity::get_by_id(ctx.handle(), ctx.actor()).await?;
    if me.email != was.owner && !crate::incidents::is_admin(ctx) {
        return Err(AppError::forbidden("ohs.not_yours"));
    }
    if was.archived {
        return Err(AppError::new("ohs.archived").on_field("state"));
    }
    Ok(())
}

/// One risk, with its reviews newest first.
pub async fn risk(ctx: &Ctx, id: &str) -> Result<Risk> {
    let row = row(ctx.handle(), id).await?;
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, day, note, by.email AS by FROM ohs_risk_review
                 WHERE risk = type::record('ohs_risk', $id) ORDER BY day DESC, at DESC",
        )
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let reviews: Vec<Review> = found.take(0).map_err(AppError::from)?;
    Ok(Risk {
        may_review: may_review(ctx, &row).await.is_ok(),
        listed: listed(row, &today(ctx)),
        reviews,
    })
}

/// The register, those in use first: by whether their review is due, searched
/// by number, hazard and place.
pub async fn list(ctx: &Ctx, filter: RiskFilter) -> Result<Listing<RiskListed>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    let now = today(ctx);
    match tidy(filter.review).as_deref() {
        Some("due") => {
            conditions.push("archived = false AND next_review <= $week");
            binds.push(("week", serde_json::json!(week_after(&now))));
        }
        Some("archived") => conditions.push("archived = true"),
        Some("all") => {}
        _ => conditions.push("archived = false"),
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) OR fn::fold_key(hazard) CONTAINS fn::fold_key($query) OR fn::fold_key(place) CONTAINS fn::fold_key($query))",
        );
    }
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "ohs_risk",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &RiskRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|row| listed(row, &now))
            .collect(),
        next_cursor: listing.next_cursor,
    })
}

async fn a_person(handle: &Handle, named: &str) -> Result<String> {
    xlarge_platform::identity::get_user(handle, named.trim())
        .await
        .map(|user| user.id)
        .map_err(|_| {
            AppError::not_found("ohs.no_such_person")
                .with("person", named.trim())
                .on_field("owner")
        })
}

async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "RSK-".into(),
            padding: 4,
            reset: series::Reset::Never,
            show_period: false,
        },
    )
    .await
    .map(|_| ())
}

/// A new risk, its first review a cycle from today.
pub async fn create(ctx: &Ctx, input: NewRisk) -> Result<Risk> {
    let handle = ctx.handle();
    let hazard = tidy(Some(input.hazard))
        .ok_or_else(|| AppError::new("ohs.hazard_needed").on_field("hazard"))?;
    let place = tidy(Some(input.place))
        .ok_or_else(|| AppError::new("ohs.place_needed").on_field("place"))?;
    let scores = [
        a_score(input.likelihood_before, "likelihoodBefore")?,
        a_score(input.severity_before, "severityBefore")?,
        a_score(input.likelihood_after, "likelihoodAfter")?,
        a_score(input.severity_after, "severityAfter")?,
    ];
    let owner = match tidy(input.owner) {
        Some(owner) => a_person(handle, &owner).await?,
        None => ctx.actor().to_string(),
    };
    let cycle = a_cycle(input.cycle_months.unwrap_or(12))?;
    let next = months_after(&today(ctx), cycle)?;
    the_series(handle).await?;
    let period = series::period_now(handle, SERIES, ctx.timezone()).await?;
    let take = series::taking(SERIES, &period, "code")?;
    let id = ids::new_id();
    let _one_at_a_time = series::hold(handle).await;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('ohs_risk', $id) SET code = $code, hazard = $hazard,
                 place = $place, likelihood_before = $lb, severity_before = $sb,
                 likelihood_after = $la, severity_after = $sa, controls = $controls ?? NONE,
                 owner = type::record('app_user', $owner), cycle_months = $cycle,
                 next_review = $next;"
        ))
        .bind("id", &id)
        .bind("hazard", hazard)
        .bind("place", place)
        .bind("lb", scores[0])
        .bind("sb", scores[1])
        .bind("la", scores[2])
        .bind("sa", scores[3])
        .bind("controls", tidy(input.controls))
        .bind("owner", owner)
        .bind("cycle", cycle)
        .bind("next", next)
        .run()
        .await?;
    drop(_one_at_a_time);
    risk(ctx, &id).await
}

/// A risk's words, scores, owner or cycle, at the version read where one is
/// sent; never its next review, which only a review moves.
pub async fn update(ctx: &Ctx, change: RiskChange) -> Result<Risk> {
    let handle = ctx.handle();
    let was = row(handle, &change.id).await?;
    let version = change
        .version
        .ok_or_else(|| AppError::new("ohs.stale").on_field("version"))?;
    ctx.remember(&was);
    let score = |value: Option<i64>, field: &str| value.map(|v| a_score(v, field)).transpose();
    let lb = score(change.likelihood_before, "likelihoodBefore")?;
    let sb = score(change.severity_before, "severityBefore")?;
    let la = score(change.likelihood_after, "likelihoodAfter")?;
    let sa = score(change.severity_after, "severityAfter")?;
    let cycle = change.cycle_months.map(a_cycle).transpose()?;
    let owner = match tidy(change.owner) {
        Some(owner) => Some(a_person(handle, &owner).await?),
        None => None,
    };
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('ohs_risk', $id) SET
                 hazard = $hazard ?? hazard, place = $place ?? place,
                 likelihood_before = $lb ?? likelihood_before, severity_before = $sb ?? severity_before,
                 likelihood_after = $la ?? likelihood_after, severity_after = $sa ?? severity_after,
                 controls = IF $set_controls THEN $controls ?? NONE ELSE controls END,
                 owner = IF ($owner ?? NONE) = NONE THEN owner ELSE type::record('app_user', $owner) END,
                 cycle_months = $cycle ?? cycle_months, version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", version)
        .bind("hazard", tidy(change.hazard))
        .bind("place", tidy(change.place))
        .bind("lb", lb)
        .bind("sb", sb)
        .bind("la", la)
        .bind("sa", sa)
        .bind("set_controls", change.controls.is_some())
        .bind("controls", tidy(change.controls))
        .bind("owner", owner)
        .bind("cycle", cycle)
        .run()
        .await?;
    risk(ctx, &was.id).await
}

/// A review on a day, kept, and the next one a cycle after it, at the
/// version read; by its owner or a manager.
pub async fn review(ctx: &Ctx, input: Reviewing) -> Result<Risk> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    may_review(ctx, &was).await?;
    if was.version != input.version {
        return Err(AppError::new("ohs.stale").on_field("version"));
    }
    let day = match tidy(input.day) {
        Some(day) => {
            NaiveDate::parse_from_str(&day, "%Y-%m-%d")
                .map_err(|_| AppError::new("ohs.bad_day").on_field("day"))?;
            day
        }
        None => today(ctx),
    };
    let next = months_after(&day, was.cycle_months)?;
    handle
        .guarded(format!(
            "LET $risk = type::record('ohs_risk', $id);
             LET $moved = (UPDATE $risk SET next_review = $next, version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             CREATE ohs_risk_review SET risk = $risk, day = $day, note = $note ?? NONE,
                 by = type::record('app_user', $me);"
        ))
        .bind("id", &was.id)
        .bind("version", input.version)
        .bind("next", next)
        .bind("day", day)
        .bind("note", tidy(input.note))
        .bind("me", ctx.actor())
        .run()
        .await?;
    risk(ctx, &was.id).await
}

/// Put away, or brought back.
pub async fn set_archived(ctx: &Ctx, id: &str, archived: bool) -> Result<Risk> {
    let was = row(ctx.handle(), id).await?;
    if was.archived != archived {
        ctx.handle()
            .guarded(
                "UPDATE type::record('ohs_risk', $id) SET archived = $archived, version = version + 1;",
            )
            .bind("id", &was.id)
            .bind("archived", archived)
            .run()
            .await?;
    }
    risk(ctx, &was.id).await
}

/// Each risk whose review is due within a week rings its owner, once per
/// risk and due day. Declared, not sown.
pub async fn review_rule(handle: &Handle) -> Result<()> {
    use xlarge_platform::identity::Role;
    use xlarge_platform::notify::{Level, NewRule, ensure_rule};
    ensure_rule(
        handle,
        NewRule {
            key: "ohs.review_due".into(),
            name: "Risk review due".into(),
            query: "SELECT string::concat(record::id(id), '@', next_review) AS id, code, hazard, \
                    next_review AS due, record::id(owner) AS to FROM ohs_risk \
                    WHERE archived = false \
                    AND next_review <= time::format(<datetime> ($today + 'T00:00:00Z') + 7d, '%Y-%m-%d')"
                .into(),
            code: "ohs.alert.review_due".into(),
            level: Some(Level::Warning),
            role: Some(Role::Manager),
            link: Some("screen:ohs.risks".into()),
        },
    )
    .await
    .map(|_| ())
}

/// Everybody who may sign in, for a picker.
pub async fn people(handle: &Handle, page: &Page) -> Result<Listing<crate::model::Pickable>> {
    let listing = xlarge_platform::identity::people_for_work(handle, page).await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| crate::model::Pickable {
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}
