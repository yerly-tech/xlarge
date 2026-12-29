//! What this module can be asked to do (spec 119): openings written and
//! closed, applicants added, moved, rejected and hired, the stages kept, and
//! how long an applicant is kept, swept nightly.

use serde::{Deserialize, Serialize};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::hiring;
use crate::model::{
    At, ById, NewApplicant, NewApplicantSkill, NewOpening, NewOpeningSurvey, NewStage, OpeningAsk,
    OpeningFilter, Rejecting, Replying, SettingsChange, StageChange, SurveyAnswer, SurveyOf,
};
use crate::skills;
use crate::survey;

pub(crate) fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}

/// An applicant is a person: what the chain keeps that one changed, never
/// what it said.
pub const PERSONAL: &[&str] = &["name", "email", "phone", "notes", "reason", "cv"];

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "recruitment.create_opening",
        kind: "job_opening",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.close_opening",
        kind: "job_opening",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.add_applicant",
        kind: "applicant",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.reply",
        kind: "applicant",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.advance",
        kind: "applicant",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.reject",
        kind: "applicant",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.pool_consent",
        kind: "applicant",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.pool_withdraw",
        kind: "applicant",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.hire",
        kind: "applicant",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.set_applicant_skill",
        kind: "applicant_skill",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.take_off_applicant_skill",
        kind: "applicant_skill",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.set_interviewers",
        kind: "job_opening",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.add_interview",
        kind: "interview",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.rate",
        kind: "interview_rating",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.add_source",
        kind: "applicant_source",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.add_tag",
        kind: "applicant_tag",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.set_tags",
        kind: "applicant",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.add_degree",
        kind: "applicant_degree",
        id: "id",
    },
    SubjectDef {
        action: "recruitment.set_particulars",
        kind: "applicant",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    let mut defs = vec![
        ActionDef {
            name: "recruitment.openings",
            permission: "recruitment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The job openings, newest first, by state, searched by number and title",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: OpeningFilter = read(input)?;
                    out(&hiring::openings(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.opening",
            permission: "recruitment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One opening with its applicants, to those who recruit",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: OpeningAsk = read(input)?;
                    out(&hiring::opening(&ctx, &at.id, at.cursor.as_deref()).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.create_opening",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new job opening: a title, a department, a position and how many are sought",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewOpening = read(input)?;
                    let made = hiring::create_opening(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, "screen:recruitment.opening", &id)
                })
            },
        },
        ActionDef {
            name: "recruitment.close_opening",
            permission: "recruitment.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close an opening by hand",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&hiring::close_opening(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.applicant",
            permission: "recruitment.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One applicant with their moves and what may be done now",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&hiring::applicant(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.add_applicant",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An applicant for an open opening, with their CV",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewApplicant = read(input)?;
                    let made = hiring::add_applicant(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, "screen:recruitment.applicant", &id)
                })
            },
        },
        ActionDef {
            name: "recruitment.reply",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Reply to an applicant; the reply goes back to the address that wrote in",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Replying = read(input)?;
                    out(&crate::mail::reply(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.advance",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move an applicant to the next stage",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&hiring::advance(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.reject",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Reject an applicant, with the reason",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Rejecting = read(input)?;
                    out(&hiring::reject(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.hire",
            permission: "recruitment.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Hire an applicant from the last stage: their staff card is made, once",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&hiring::hire(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.stages",
            permission: "recruitment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The workspace's recruitment stages in their order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    // Searched for a picker, folded as an import's headers
                    // are, the Turkish I's made one.
                    let page: xlarge_platform::page::Page = read(input)?;
                    let typed = page.searched().map(xlarge_platform::import::fold);
                    let rows: Vec<_> = hiring::stages(ctx.handle())
                        .await?
                        .into_iter()
                        .filter(|stage| {
                            typed.as_ref().is_none_or(|typed| {
                                [stage.label.as_str(), stage.id.as_str()]
                                    .iter()
                                    .any(|word| {
                                        xlarge_platform::import::fold(word).contains(typed.as_str())
                                    })
                            })
                        })
                        .collect();
                    out(&serde_json::json!({ "rows": rows, "nextCursor": null }))
                })
            },
        },
        ActionDef {
            name: "recruitment.add_stage",
            permission: "recruitment.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a stage of the workspace's own, after the last open one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewStage = read(input)?;
                    out(&serde_json::json!({ "rows": hiring::add_stage(&ctx, input).await? }))
                })
            },
        },
        ActionDef {
            name: "recruitment.update_stage",
            permission: "recruitment.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Rename a stage or move it among the open ones",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: StageChange = read(input)?;
                    out(&serde_json::json!({ "rows": hiring::update_stage(&ctx, change).await? }))
                })
            },
        },
        ActionDef {
            name: "recruitment.archive_stage",
            permission: "recruitment.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put an open stage away",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(
                        &serde_json::json!({ "rows": hiring::archive_stage(&ctx, at, true).await? }),
                    )
                })
            },
        },
        ActionDef {
            name: "recruitment.restore_stage",
            permission: "recruitment.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring a stage that was put away back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(
                        &serde_json::json!({ "rows": hiring::archive_stage(&ctx, at, false).await? }),
                    )
                })
            },
        },
        ActionDef {
            name: "recruitment.settings",
            permission: "recruitment.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "How many days an applicant is kept once their opening closed",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&hiring::settings(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "recruitment.set_settings",
            permission: "recruitment.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Set how many days an applicant is kept: the owner alone",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: SettingsChange = read(input)?;
                    out(&hiring::set_settings(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.pool_consent",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record an applicant's own consent to be kept for later openings: the day and how it was given",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: crate::model::Pooling = read(input)?;
                    out(&hiring::pool_consent(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.pool_withdraw",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Record that an applicant withdrew their consent to the pool, from today",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&hiring::pool_withdraw(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.sweep",
            permission: "recruitment.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Erase every applicant kept past the keeping period after their opening closed",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&serde_json::json!({ "erased": hiring::sweep(&ctx).await? }))
                })
            },
        },
        ActionDef {
            name: "recruitment.applicant_skills",
            permission: "recruitment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One applicant's skills",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&serde_json::json!({
                        "rows": skills::of(ctx.handle(), &at.id).await?,
                    }))
                })
            },
        },
        ActionDef {
            name: "recruitment.set_applicant_skill",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set a skill and its level on an applicant",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&skills::set(&ctx, read::<NewApplicantSkill>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.take_off_applicant_skill",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a skill off an applicant",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Removing = read(input)?;
                    skills::remove(&ctx, &asked.id).await?;
                    out(&serde_json::json!({ "id": asked.id }))
                })
            },
        },
        ActionDef {
            name: "recruitment.opening_survey",
            permission: "recruitment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The survey on one job opening, with its questions and pass score",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: SurveyOf = read(input)?;
                    let mut survey = survey::of_opening(ctx.handle(), &asked.opening).await?;
                    for question in &mut survey.questions {
                        question.correct.clear();
                    }
                    out(&survey)
                })
            },
        },
        ActionDef {
            name: "recruitment.set_survey",
            permission: "recruitment.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write or replace the survey on a job opening",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: NewOpeningSurvey = read(input)?;
                    out(&survey::save(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.send_survey",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send a job opening's survey to its applicants who have not answered",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: SurveyOf = read(input)?;
                    out(&serde_json::json!({ "rows": survey::send(&ctx, asked).await? }))
                })
            },
        },
        ActionDef {
            name: "recruitment.survey_open",
            permission: "recruitment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The survey an applicant's link opens, without the answers",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: SurveyAnswer = read(input)?;
                    out(&survey::open(ctx.handle(), &asked.token).await?)
                })
            },
        },
        ActionDef {
            name: "recruitment.survey_answer",
            permission: "recruitment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Answer an applicant's survey; the score is kept on the applicant",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: SurveyAnswer = read(input)?;
                    out(&survey::answer(ctx.handle(), asked).await?)
                })
            },
        },
    ];
    defs.extend(crate::depth::definitions());
    defs
}

/// A row named by its id, for taking a skill off an applicant.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Removing {
    id: String,
}

/// An answer names the applicant's survey by its link alone.
const WRITE_COMPANIES: &[xlarge_platform::registry::WriteCompany] =
    &[xlarge_platform::registry::WriteCompany {
        action: "recruitment.survey_answer",
        fields: &["token"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let token: String = xlarge_platform::wire::read(input["token"].clone())?;
                survey::company_of(ctx.handle(), &token).await.map(Some)
            })
        },
    }];

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[
            ("recruitment.add_applicant", "opening|id", "job_opening"),
            ("recruitment.add_interview", "applicant", "applicant"),
            ("recruitment.archive_stage", "id", "recruitment_stage"),
            ("recruitment.rate", "interview", "interview"),
            ("recruitment.restore_stage", "id", "recruitment_stage"),
            ("recruitment.send_survey", "opening", "job_opening"),
            (
                "recruitment.set_applicant_skill",
                "applicant|id",
                "applicant",
            ),
            ("recruitment.set_survey", "opening", "job_opening"),
            ("recruitment.update_stage", "id", "recruitment_stage"),
        ],
        current: &[
            "recruitment.add_degree",
            "recruitment.add_source",
            "recruitment.add_stage",
            "recruitment.add_tag",
            "recruitment.create_opening",
            "recruitment.set_settings",
            "recruitment.sweep",
        ],
    };
