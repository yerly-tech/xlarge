//! Reading calendar events: the occurrences inside a window.

use xlarge_platform::clock::LocalDay;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use super::{
    EVENT_FIELDS, KeptEvent, Occurrence, Window, at_clock, clock_of, dates_in, parse_rule,
    window_of,
};

pub async fn events(ctx: &Ctx, window: Window) -> Result<Vec<Occurrence>> {
    let (from, to) = window_of(&window.from, &window.to)?;
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {EVENT_FIELDS} FROM calendar_event
                 WHERE day <= $to AND (rrule != NONE OR day >= $from)
                 ORDER BY day, starts_at"
        ))
        .bind(("from", from.format("%Y-%m-%d").to_string()))
        .bind(("to", to.format("%Y-%m-%d").to_string()))
        .await
        .map_err(AppError::from)?;
    let kept: Vec<KeptEvent> = found.take(0).map_err(AppError::from)?;
    let mut rows = Vec::new();
    for event in kept {
        let anchor = LocalDay::of(event.starts_at, ctx.timezone()).date;
        let clock = clock_of(event.starts_at, ctx.timezone());
        let length = event.ends_at - event.starts_at;
        let days = match event.rrule.as_deref().map(parse_rule) {
            Some(Ok(rule)) => dates_in(anchor, &rule, from, to),
            Some(Err(_)) => Vec::new(),
            None if anchor >= from && anchor <= to => vec![anchor],
            None => Vec::new(),
        };
        for day in days {
            let Some(starts) = at_clock(day, &clock, ctx.timezone()) else {
                continue;
            };
            rows.push(Occurrence {
                id: event.id.clone(),
                title: event.title.clone(),
                day: day.format("%Y-%m-%d").to_string(),
                starts_at: starts.to_rfc3339(),
                ends_at: (starts + length).to_rfc3339(),
                rrule: event.rrule.clone(),
            });
        }
    }
    Ok(rows)
}
