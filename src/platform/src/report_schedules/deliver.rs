use chrono::Duration;

use super::*;

/// What one pass did.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Delivered {
    pub attached: usize,
    pub linked: usize,
    pub not_allowed: usize,
    pub not_made: usize,
    /// Claimed by another worker first.
    pub taken_by_another: usize,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Due {
    id: String,
    version: i64,
}

/// Run the schedules that are due (the job `reports.deliver`), as the
/// machine: each claimed at the version read and moved on to its next time
/// in the same statement, so two workers never run one twice, and a
/// schedule whose run fails is not run again until its next time.
pub async fn deliver(ctx: &Ctx) -> Result<Delivered> {
    deliver_carrying(
        ctx,
        Carrying {
            most: MOST_ATTACHED,
            address: crate::mail::address_of(ctx.tenant()),
        },
    )
    .await
}

/// What a run's mail carries: its files up to `most` bytes, a link past
/// them to the workspace's `address`.
#[derive(Debug, Clone)]
pub struct Carrying {
    pub most: usize,
    pub address: Option<String>,
}

/// `deliver`, told what a mail carries.
pub async fn deliver_carrying(ctx: &Ctx, carrying: Carrying) -> Result<Delivered> {
    let handle = ctx.handle();
    let mut done = Delivered::default();
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, version FROM report_schedule
             WHERE active = true AND next_ns <= time::nano()
             ORDER BY next_at LIMIT $limit",
        )
        .bind(("limit", PER_PASS))
        .await
        .map_err(AppError::from)?;
    let due: Vec<Due> = found.take(0).map_err(AppError::from)?;
    for one in due {
        let schedule = get(handle, &one.id).await?;
        if schedule.version != one.version {
            done.taken_by_another += 1;
            continue;
        }
        let next_at = next_after(
            &schedule.every,
            schedule.hour,
            schedule.weekday,
            schedule.day,
            ctx.now(),
            ctx.timezone(),
        )?;
        let mut claimed = handle
            .guarded(
                "LET $claimed = (UPDATE type::record('report_schedule', $id) SET
                     next_at = <datetime> $next_at, last_at = time::now(), version += 1
                     WHERE version = $version AND active = true AND next_ns <= time::nano()
                     RETURN VALUE record::id(id));
                 RETURN $claimed;",
            )
            .bind("id", one.id.as_str())
            .bind("next_at", next_at.to_rfc3339())
            .bind("version", one.version)
            .run()
            .await?;
        let claimed: Vec<String> = claimed.answer()?;
        if claimed.is_empty() {
            done.taken_by_another += 1;
            continue;
        }
        match run_one(ctx, &schedule, &carrying).await? {
            State::Attached => done.attached += 1,
            State::Linked => done.linked += 1,
            State::NotAllowed => done.not_allowed += 1,
            State::NotMade => done.not_made += 1,
        }
    }
    Ok(done)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Attached,
    Linked,
    NotAllowed,
    NotMade,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::Attached => "attached",
            State::Linked => "linked",
            State::NotAllowed => "not_allowed",
            State::NotMade => "not_made",
        }
    }
}

/// One schedule's run: drawn as its person, kept, queued; or why not, said
/// on the run and on its person's bell.
async fn run_one(ctx: &Ctx, schedule: &Schedule, carrying: &Carrying) -> Result<State> {
    let run = crate::ids::new_id();
    let refused = |err: &AppError| {
        if err.status == 401 || err.status == 403 {
            State::NotAllowed
        } else {
            State::NotMade
        }
    };
    // As that person is now: one disabled, gone, or no longer a leader has
    // nothing sent in their name.
    let person = match ctx.as_scheduled_by(&schedule.made_by).await {
        Ok(person) if crate::permission::allows_for(person.principal(), ADMIN) => person,
        Ok(_) => {
            return failed(
                ctx,
                schedule,
                &run,
                State::NotAllowed,
                "reports.no_longer_a_leader",
            )
            .await;
        }
        Err(err) => return failed(ctx, schedule, &run, State::NotAllowed, &err.code).await,
    };
    let drawn = |shape| {
        render(
            person.clone(),
            Rendering {
                surface: schedule.surface.clone(),
                period: schedule.period.clone(),
                language: schedule.language.clone(),
                shape,
            },
        )
    };
    let pdf = match drawn(Shape::Pdf).await {
        Ok(pdf) => pdf,
        Err(err) => return failed(ctx, schedule, &run, refused(&err), &err.code).await,
    };
    let csv = match drawn(Shape::Csv).await {
        Ok(csv) => csv,
        Err(err) => return failed(ctx, schedule, &run, refused(&err), &err.code).await,
    };
    // A CSV that is only its heading has no rows to carry.
    let has_rows = String::from_utf8_lossy(&csv.bytes)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count()
        > 1;
    let mut files: Vec<Rendered> = vec![pdf];
    if has_rows {
        files.push(csv);
    }
    let bytes: usize = files.iter().map(|file| file.bytes.len()).sum();
    // Past what a mail carries, a link needs the workspace's address: said
    // before anything is kept.
    let linked_at = match (bytes <= carrying.most, carrying.address.clone()) {
        (true, _) => None,
        (false, Some(address)) => Some(address),
        (false, None) => {
            return failed(
                ctx,
                schedule,
                &run,
                State::NotMade,
                "reports.too_large_no_address",
            )
            .await;
        }
    };
    // Kept in the company of the person it was drawn for, and opened from
    // Files only by those who may read it: that company's leaders, or, for a
    // report drawn across several companies, the owner, who sees them all.
    // The mail and the link read it as the machine.
    let scope = person.handle().company_scope();
    let company = scope
        .current
        .clone()
        .unwrap_or_else(|| crate::identity::DEFAULT_COMPANY.to_string());
    let readers = if scope.restricted && scope.companies.len() == 1 {
        ADMIN
    } else {
        EVERY_COMPANYS
    };
    let mut kept: Vec<(String, String)> = Vec::new();
    for file in files {
        let attached = crate::files::attach_walled(
            ctx.handle(),
            ctx.files(),
            ctx.tenant(),
            &schedule.made_by,
            crate::files::NewAttachment {
                name: &file.name,
                content_type: &file.content_type,
                bytes: file.bytes,
                about: Some(format!("report_run:{run}")),
                retention: crate::files::Retention::Scratch,
            },
            Some(crate::files::Wall {
                company: &company,
                read_permission: readers,
            }),
        )
        .await?;
        kept.push((attached.id, file.name));
    }
    let ids: Vec<String> = kept.iter().map(|(id, _)| id.clone()).collect();
    let day = ctx.today().date.to_string();
    let say =
        |code: &str, params: &[(&str, &str)]| crate::i18n::say(&schedule.language, code, params);
    let subject = say(
        "reports.scheduled_mail.subject",
        &[("title", &schedule.title), ("day", &day)],
    );
    let (state, body, files, until) = match linked_at {
        None => {
            let body = say(
                "reports.scheduled_mail.attached",
                &[("title", &schedule.title), ("day", &day)],
            );
            (State::Attached, body, ids.clone(), None)
        }
        Some(address) => {
            let until = ctx.now() + Duration::days(KEPT_DAYS);
            let mut links = Vec::new();
            for (id, name) in &kept {
                let shared = crate::shared::Shared::new(
                    ctx.tenant(),
                    FILE_SURFACE,
                    id,
                    &schedule.language,
                    until,
                );
                let token = crate::shared::sign(ctx.handle(), &shared, None).await?;
                links.push(format!(
                    "{name}: {}/api/v1/shared/{token}",
                    address.trim_end_matches('/')
                ));
            }
            let body = say(
                "reports.scheduled_mail.linked",
                &[
                    ("title", &schedule.title),
                    ("day", &day),
                    ("until", &until.date_naive().to_string()),
                    ("links", &links.join("\n")),
                ],
            );
            (State::Linked, body, Vec::new(), Some(until))
        }
    };
    ctx.handle()
        .guarded(
            "CREATE type::record('report_run', $run) SET
                 schedule = type::record('report_schedule', $schedule), state = $state,
                 bytes = $bytes, files = $files, until = IF $until THEN <datetime> $until ELSE NONE END;",
        )
        .bind("run", &run)
        .bind("schedule", &schedule.id)
        .bind("state", state.as_str())
        .bind("bytes", i64::try_from(bytes).unwrap_or(i64::MAX))
        .bind("files", ids)
        .bind("until", until.map(|at: DateTime<Utc>| at.to_rfc3339()))
        .run()
        .await?;
    for address in schedule
        .recipients
        .split(", ")
        .filter(|address| !address.is_empty())
    {
        crate::outgoing::queue(
            ctx,
            crate::outgoing::Outgoing {
                kind: KIND.into(),
                about: format!("report_run:{run}"),
                address: address.to_string(),
                subject: subject.clone(),
                body: body.clone(),
                files: files.clone(),
                draft: false,
                for_whom: None,
            },
        )
        .await?;
    }
    Ok(state)
}

/// A run that sent nothing: said on the run, and once a day on its person's
/// bell.
async fn failed(
    ctx: &Ctx,
    schedule: &Schedule,
    run: &str,
    state: State,
    why: &str,
) -> Result<State> {
    ctx.handle()
        .guarded(
            "CREATE type::record('report_run', $run) SET
                 schedule = type::record('report_schedule', $schedule), state = $state,
                 why = $why;",
        )
        .bind("run", run)
        .bind("schedule", &schedule.id)
        .bind("state", state.as_str())
        .bind("why", why)
        .run()
        .await?;
    crate::notify::raise(
        ctx.handle(),
        crate::notify::Message::to(
            crate::notify::To::Person(schedule.made_by.clone()),
            "reports.alert.schedule_failed",
        )
        .at(crate::notify::Level::Warning)
        .with(serde_json::json!({ "title": schedule.title }))
        .pointing_at("screen:reports.schedule")
        .once_about(
            format!("reports.schedule_failed@{}", ctx.today().date),
            schedule.id.clone(),
        ),
    )
    .await?;
    Ok(state)
}
