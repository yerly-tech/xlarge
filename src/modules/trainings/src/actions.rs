//! What this module can be asked to do (spec 120): the training catalogue,
//! records of trainings completed and certificates held, badges awarded, and
//! a year's figures for the quality report.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::assign;
use crate::competence;
use crate::courses;
use crate::learning;
use crate::model::{
    Assign, At, AttemptAt, AttemptStart, Awarding, ById, CourseAt, CourseChange, EvidenceFilter,
    Finish, LessonAt, LessonSave, LessonsOf, NewBadge, NewCompetence, NewCourse, NewRecord,
    NewTraining, QuestionAt, QuestionSave, RecordFilter, TrainingChange,
};
use crate::outside;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// Whether one of a row's words holds what was typed into its picker, both
/// folded as an import's headers are, the Turkish I's made one.
fn holds(page: &Page, words: &[&str]) -> bool {
    page.searched().is_none_or(|typed| {
        let typed = xlarge_platform::import::fold(typed);
        words
            .iter()
            .any(|word| xlarge_platform::import::fold(word).contains(&typed))
    })
}

/// A certificate's file is a person's: the chain keeps that one was given.
pub const PERSONAL: &[&str] = &["file"];

/// An attempt's answers and score are the person's. The chain records that
/// they changed, never the values.
const ATTEMPT_PERSONAL: &[&str] = &["answers", "score"];

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "trainings.add_record",
        kind: "training_record",
        id: "id",
    },
    SubjectDef {
        action: "trainings.award",
        kind: "badge_award",
        id: "id",
    },
    SubjectDef {
        action: "trainings.revoke",
        kind: "badge_award",
        id: "id",
    },
    // The answer is the course list. The revision's id is the one remembered.
    SubjectDef {
        action: "trainings.course_publish",
        kind: "course_revision",
        id: "id",
    },
    SubjectDef {
        action: "trainings.assign",
        kind: "course_assignment",
        id: "id",
    },
    // Starting and handing in are the same paper. The finish hides the
    // answers and the score; the start has neither yet.
    SubjectDef {
        action: "trainings.attempt_start",
        kind: "attempt",
        id: "id",
    },
    SubjectDef {
        action: "trainings.attempt_finish",
        kind: "attempt",
        id: "id",
    },
    SubjectDef {
        action: "trainings.add_competence",
        kind: "competence_record",
        id: "id",
    },
    SubjectDef {
        action: "trainings.offer_outside",
        kind: "course_offer",
        id: "id",
    },
];

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Renaming {
    id: String,
    version: i64,
    name: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfYear {
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    year: i64,
}

fn assignment(mut input: serde_json::Value) -> Result<Assign> {
    if let Some(fields) = input.as_object_mut()
        && let Some(employee) = fields.remove("employee")
        && let Some(id) = employee.as_str().map(str::trim).filter(|id| !id.is_empty())
    {
        if fields
            .get("target")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty())
        {
            return Err(AppError::new("trainings.assignment_target").on_field("target"));
        }
        fields.insert("target".into(), format!("person:{id}").into());
    }
    read(input)
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "trainings.catalogue",
            permission: "trainings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The trainings: code, title, kind, hours and how long a certificate is good for",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = courses::trainings(ctx.handle())
                        .await?
                        .into_iter()
                        .filter(|one| holds(&page, &[&one.code, &one.title]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "trainings.create",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a training to the catalogue",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTraining = read(input)?;
                    out(
                        &serde_json::json!({ "rows": courses::create_training(&ctx, input).await? }),
                    )
                })
            },
        },
        ActionDef {
            name: "trainings.update",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a training's title, kind, hours or validity",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: TrainingChange = read(input)?;
                    out(
                        &serde_json::json!({ "rows": courses::update_training(&ctx, change).await? }),
                    )
                })
            },
        },
        ActionDef {
            name: "trainings.archive",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a training away",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(
                        &serde_json::json!({ "rows": courses::archive_training(&ctx, at, true).await? }),
                    )
                })
            },
        },
        ActionDef {
            name: "trainings.restore",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring a training back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(
                        &serde_json::json!({ "rows": courses::archive_training(&ctx, at, false).await? }),
                    )
                })
            },
        },
        ActionDef {
            name: "trainings.records",
            permission: "trainings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Trainings completed and certificates held, newest first, by where they stand",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: RecordFilter = read(input)?;
                    out(&courses::records(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "trainings.add_record",
            permission: "trainings.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record a training completed or a certificate held, with its expiry and file",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRecord = read(input)?;
                    out(&courses::add_record(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "trainings.of_card",
            permission: "trainings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A staff card's trainings, courses, certificates, badges and competence",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&courses::of_card(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "trainings.badges",
            permission: "trainings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The workspace's badges",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = courses::badges(ctx.handle())
                        .await?
                        .into_iter()
                        .filter(|one| !one.archived && holds(&page, &[&one.name]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "trainings.add_badge",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a badge to the workspace's catalogue",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewBadge = read(input)?;
                    out(&serde_json::json!({ "rows": courses::add_badge(&ctx, input).await? }))
                })
            },
        },
        ActionDef {
            name: "trainings.rename_badge",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Rename a badge; every award shows the new name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Renaming = read(input)?;
                    let at = At {
                        id: input.id,
                        version: input.version,
                    };
                    out(
                        &serde_json::json!({ "rows": courses::rename_badge(&ctx, at, &input.name).await? }),
                    )
                })
            },
        },
        ActionDef {
            name: "trainings.award",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Award a badge to a staff card, with a note: once while it stands",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Awarding = read(input)?;
                    out(&courses::award(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "trainings.revoke",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Revoke a badge's award; it is kept with who and when",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&courses::revoke(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "trainings.figures",
            permission: "trainings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A year's trainings in figures: completed, hours and certificates expired",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: OfYear = read(input)?;
                    let year = i32::try_from(asked.year)
                        .map_err(|_| AppError::new("trainings.bad_year").on_field("year"))?;
                    out(&courses::figures(ctx.handle(), year).await?)
                })
            },
        },
        ActionDef {
            name: "trainings.course_editor",
            permission: "trainings.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The courses: code, title, pass mark, and which revision is published",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = learning::courses(&ctx)
                        .await?
                        .into_iter()
                        .filter(|one| holds(&page, &[&one.code, &one.title]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "trainings.course_draft",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Draft a course and its first revision",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewCourse = read(input)?;
                    out(&serde_json::json!({ "rows": learning::draft(&ctx, input).await? }))
                })
            },
        },
        ActionDef {
            name: "trainings.course_save",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a course's title, summary, pass mark, training, method or standard",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: CourseChange = read(input)?;
                    out(&serde_json::json!({ "rows": learning::save(&ctx, change).await? }))
                })
            },
        },
        ActionDef {
            name: "trainings.course_publish",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Publish the draft revision, freezing it, and open the next",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: CourseAt = read(input)?;
                    out(&serde_json::json!({ "rows": learning::publish(&ctx, at).await? }))
                })
            },
        },
        ActionDef {
            name: "trainings.course_archive",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a course away; it is kept, and so are its revisions",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: CourseAt = read(input)?;
                    out(&serde_json::json!({ "rows": learning::archive(&ctx, at).await? }))
                })
            },
        },
        ActionDef {
            name: "trainings.lesson_save",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a lesson to the open draft, or replace one already there",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: LessonSave = read(input)?;
                    out(&serde_json::json!({ "rows": learning::save_lesson(&ctx, input).await? }))
                })
            },
        },
        ActionDef {
            name: "trainings.lesson_remove",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a lesson off the open draft",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: LessonAt = read(input)?;
                    out(&serde_json::json!({ "rows": learning::remove_lesson(&ctx, at).await? }))
                })
            },
        },
        ActionDef {
            name: "trainings.lessons",
            permission: "trainings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The lessons of one revision, in the order they are read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: LessonsOf = read(input)?;
                    out(&serde_json::json!({ "rows": learning::lessons(&ctx, &at.id).await? }))
                })
            },
        },
        ActionDef {
            name: "trainings.course",
            permission: "trainings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Published courses, with the caller's own latest score",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = learning::offered(&ctx)
                        .await?
                        .into_iter()
                        .filter(|one| holds(&page, &[&one.code, &one.title]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "trainings.open_lessons",
            permission: "trainings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The lessons of published courses, in order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = learning::open_lessons(&ctx)
                        .await?
                        .into_iter()
                        .filter(|one| holds(&page, &[&one.code, &one.title]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "trainings.open_questions",
            permission: "trainings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The questions of published courses, without the correct choice",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = learning::open_questions(&ctx)
                        .await?
                        .into_iter()
                        .filter(|one| holds(&page, &[&one.code, &one.prompt]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "trainings.question_save",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a question to the open draft, or replace one already there",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: QuestionSave = read(input)?;
                    out(&serde_json::json!({ "rows": learning::save_question(&ctx, input).await? }))
                })
            },
        },
        ActionDef {
            name: "trainings.question_remove",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a question off the open draft",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: QuestionAt = read(input)?;
                    out(&serde_json::json!({ "rows": learning::remove_question(&ctx, at).await? }))
                })
            },
        },
        ActionDef {
            name: "trainings.attempt_start",
            permission: "trainings.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start the quiz on a published course, or return the sitting already open",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: AttemptStart = read(input)?;
                    out(&learning::start(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "trainings.attempt_finish",
            permission: "trainings.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Hand in the quiz; the server marks it and keeps one record on a pass",
            personal: ATTEMPT_PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Finish = read(input)?;
                    out(&learning::finish(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "trainings.attempt",
            permission: "trainings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One attempt's score: the person's own, or an administrator's to read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: AttemptAt = read(input)?;
                    out(&learning::attempt(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "trainings.assign",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Assign a course to a role or one staff card, due on a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input = assignment(input)?;
                    out(&assign::assign(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "trainings.my_training",
            permission: "trainings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The caller's own courses, due days and results",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = assign::my_training(&ctx)
                        .await?
                        .into_iter()
                        .filter(|one| holds(&page, &[&one.code, &one.title]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "trainings.course_results",
            permission: "trainings.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Who is enrolled on a course, who passed and who is late",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = assign::course_results(&ctx)
                        .await?
                        .into_iter()
                        .filter(|one| holds(&page, &[&one.code, &one.title, &one.name]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "trainings.assignments",
            permission: "trainings.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The courses assigned, and how many accounts had no staff card",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let rows: Vec<_> = assign::assignments(&ctx)
                        .await?
                        .into_iter()
                        .filter(|one| holds(&page, &[&one.code, &one.title, &one.target]))
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "trainings.competence",
            permission: "trainings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Competence evidence by person or method, with its standard and standing",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: EvidenceFilter = read(input)?;
                    out(&competence::list(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "trainings.add_competence",
            permission: "trainings.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Record competence evidence, or correct an earlier row with a new one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewCompetence = read(input)?;
                    out(&competence::record(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "trainings.offer_outside",
            permission: "trainings.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a published course on the site, free or at a price in kuruş",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: outside::OutsideOffer = read(input)?;
                    out(&outside::offer(&ctx, input).await?)
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &[
            "trainings.add_badge",
            "trainings.add_competence",
            "trainings.archive",
            "trainings.assign",
            "trainings.course_archive",
            "trainings.course_draft",
            "trainings.course_save",
            "trainings.create",
            "trainings.lesson_remove",
            "trainings.lesson_save",
            "trainings.offer_outside",
            "trainings.question_remove",
            "trainings.question_save",
            "trainings.rename_badge",
            "trainings.restore",
            "trainings.update",
        ],
    };
