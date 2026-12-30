//! Recruitment's people, answers and replies stay behind the company wall (spec 199).

use xlarge_module_employees::model::{NewSkill, NewSkillType};
use xlarge_module_recruitment::model::{
    ApplicantTags, At, NewApplicant, NewApplicantSkill, NewCatalogue, NewInterview, NewOpening,
    NewOpeningSurvey, NewRating, OpeningFilter, Particulars, SetInterviewers, SettingsChange,
    SurveyAnswer, SurveyOf, SurveyQuestion,
};
use xlarge_module_recruitment::{depth, hiring, mail, skills, survey};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

const TABLES: &[&str] = &[
    "job_opening",
    "recruitment_stage",
    "applicant",
    "applicant_move",
    "recruitment_settings",
    "applicant_skill",
    "applicant_source",
    "applicant_tag",
    "applicant_degree",
    "applicant_tag_link",
    "job_interviewer",
    "interview",
    "interview_rating",
    "opening_survey",
    "applicant_survey",
    "applicant_reply",
];

struct World {
    db: Db,
    handle: Handle,
    a: Ctx,
    b: Ctx,
    multi: Ctx,
    user: String,
    employee: String,
}

struct Wall {
    world: World,
    b_opening: String,
    b_applicant: String,
    b_tag: String,
}

async fn person(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn open_again(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-20T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["recruitment", "employees", "departments"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_employees::seed(&handle).await?;
    xlarge_module_recruitment::migrate(&handle).await?;
    xlarge_module_recruitment::seed(&handle).await?;

    let owner = person(&db, &handle, "owner@example.com").await?;
    let user = owner.principal().user.clone();
    let session = owner.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "the").await?;
    let multi = open_again(&db, &handle, "owner@example.com").await?;
    person(&db, &handle, "a@example.com").await?;
    person(&db, &handle, "b@example.com").await?;
    let a_user = identity::get_user(&handle, "a@example.com").await?.id;
    let b_user = identity::get_user(&handle, "b@example.com").await?.id;
    identity::add_company_member(&handle, "the", &a_user).await?;
    identity::add_company_member(&handle, "south", &b_user).await?;
    let a = open_again(&db, &handle, "a@example.com").await?;
    let b = open_again(&db, &handle, "b@example.com").await?;
    hiring::sow(b.handle()).await?;

    xlarge_module_employees::skills::save_type(
        &multi,
        NewSkillType {
            code: "CHEM".into(),
            name: "Chemical".into(),
            note: None,
        },
    )
    .await?;
    xlarge_module_employees::skills::save_skill(
        &multi,
        NewSkill {
            code: "GC".into(),
            name: "GC operation".into(),
            type_code: "CHEM".into(),
            level: Some(3),
            note: None,
        },
    )
    .await?;
    let employee = xlarge_module_employees::published::create_card(
        &handle,
        multi.actor(),
        xlarge_module_employees::published::NewCard {
            name: "Interviewer".into(),
            department: None,
            position: None,
            hired_at: None,
        },
    )
    .await?
    .id;
    Ok(World {
        db,
        handle,
        a,
        b,
        multi,
        user,
        employee,
    })
}

fn opening(title: &str) -> NewOpening {
    NewOpening {
        title: title.into(),
        department: None,
        position: None,
        sought: 2,
        description: None,
    }
}

fn applicant(opening: &str, name: &str) -> NewApplicant {
    NewApplicant {
        opening: Some(opening.into()),
        id: None,
        name: name.into(),
        email: Some(format!(
            "{}@example.com",
            name.to_lowercase().replace(' ', ".")
        )),
        phone: Some("0555 000 00 00".into()),
        notes: Some("Private note".into()),
        cv: None,
    }
}

fn questions() -> Vec<SurveyQuestion> {
    vec![SurveyQuestion {
        id: "answer".into(),
        text: "Private question".into(),
        kind: "text".into(),
        options: Vec::new(),
        after: String::new(),
        when: String::new(),
        points: 5,
        correct: "secret answer".into(),
    }]
}

async fn fill_company(world: &World, ctx: &Ctx, title: &str) -> Result<(String, String)> {
    let opening = hiring::create_opening(ctx, opening(title)).await?.row;
    let applicant = hiring::add_applicant(ctx, applicant(&opening.id, title))
        .await?
        .row;
    hiring::set_settings(
        ctx,
        SettingsChange {
            id: None,
            version: 0,
            keep_days: 20,
        },
    )
    .await?;
    let source = depth::add_source(
        ctx.handle(),
        NewCatalogue {
            name: "Referral".into(),
        },
    )
    .await?;
    let degree = depth::add_degree(
        ctx.handle(),
        NewCatalogue {
            name: "Chemistry".into(),
        },
    )
    .await?;
    let tag = depth::add_tag(
        ctx.handle(),
        NewCatalogue {
            name: "Priority".into(),
        },
    )
    .await?;
    depth::set_particulars(
        ctx,
        Particulars {
            id: applicant.id.clone(),
            version: applicant.version,
            source: Some(source.id),
            degree: Some(degree.id),
            expected_kurus: Some(50_000),
            offered_kurus: Some(60_000),
        },
    )
    .await?;
    let current = hiring::applicant_row(ctx.handle(), &applicant.id).await?;
    depth::set_tags(
        ctx,
        ApplicantTags {
            id: applicant.id.clone(),
            version: current.version,
            tags: vec![tag.id],
        },
    )
    .await?;
    skills::set(
        ctx,
        NewApplicantSkill {
            applicant: None,
            id: Some(applicant.id.clone()),
            version: None,
            skill: Some("GC".into()),
            skill_code: None,
            level: 4,
            note: Some("Private skill note".into()),
        },
    )
    .await?;
    let current_opening = hiring::opening_row(ctx.handle(), &opening.id).await?;
    depth::set_interviewers(
        ctx,
        SetInterviewers {
            id: opening.id.clone(),
            version: current_opening.version,
            interviewers: vec![world.employee.clone()],
        },
    )
    .await?;
    let interview = depth::add_interview(
        ctx,
        NewInterview {
            applicant: applicant.id.clone(),
            starts: "2026-11-21T09:00:00Z".into(),
            ends: "2026-11-21T10:00:00Z".into(),
            note: Some("Private interview".into()),
        },
    )
    .await?;
    depth::rate(
        ctx,
        NewRating {
            interview: interview.id,
            employee: world.employee.clone(),
            rating: 5,
            note: Some("Private rating".into()),
        },
    )
    .await?;
    survey::save(
        ctx,
        NewOpeningSurvey {
            opening: opening.id.clone(),
            title: "Private survey".into(),
            pass_score: Some(5),
            stage: None,
            questions: questions(),
        },
    )
    .await?;
    let sent = survey::send(
        ctx,
        SurveyOf {
            opening: opening.id.clone(),
        },
    )
    .await?;
    let answered = survey::answer(
        &world.handle,
        SurveyAnswer {
            token: sent[0].secret.clone(),
            answers: serde_json::from_value(serde_json::json!({
                "answer": "secret answer"
            }))
            .expect("answers"),
        },
    )
    .await?;
    assert_eq!(answered.score, 5);
    mail::reply(
        ctx,
        xlarge_module_recruitment::model::Replying {
            id: applicant.id.clone(),
            body: "Private reply".into(),
        },
    )
    .await?;
    Ok((opening.id, applicant.id))
}

async fn make_wall() -> Result<Wall> {
    let world = ready().await?;
    fill_company(&world, &world.a, "A applicant").await?;
    let b_tag = depth::add_tag(
        world.b.handle(),
        NewCatalogue {
            name: "B only".into(),
        },
    )
    .await?
    .id;
    let (b_opening, b_applicant) = fill_company(&world, &world.b, "B applicant").await?;
    Ok(Wall {
        world,
        b_opening,
        b_applicant,
        b_tag,
    })
}

#[tokio::test]
async fn one_company_cannot_read_change_or_reference_anothers_recruitment() -> Result<()> {
    let wall = make_wall().await?;
    let world = &wall.world;
    // Both companies have the same three names. Search must keep the company filter.
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_module_recruitment::actions::definitions())?;
    for (action, query) in [
        ("recruitment.sources", "FERR"),
        ("recruitment.degrees", "HEM"),
        ("recruitment.tags", "RIOR"),
    ] {
        let found = registry
            .call(&world.a, action, serde_json::json!({"query": query}))
            .await?;
        assert_eq!(found["rows"].as_array().map(Vec::len), Some(1), "{action}");
        assert_eq!(found["rows"][0]["company"], "the");
    }
    let a_openings = hiring::openings(&world.a, OpeningFilter::default()).await?;
    assert_eq!(a_openings.rows.len(), 1);
    assert_eq!(a_openings.rows[0].company, "the");
    assert!(
        hiring::opening_row(world.a.handle(), &wall.b_opening)
            .await
            .is_err()
    );
    assert!(
        hiring::applicant_row(world.a.handle(), &wall.b_applicant)
            .await
            .is_err()
    );
    assert!(
        survey::of_opening(world.a.handle(), &wall.b_opening)
            .await
            .is_err()
    );

    let b_shown = hiring::applicant(&world.multi, &wall.b_applicant).await?;
    assert_eq!(b_shown.row.company, "south");
    assert_eq!(b_shown.row.expected_kurus, Some(50_000));
    assert_eq!(b_shown.row.survey_score, Some(5));
    assert_eq!(b_shown.replies[0].body.as_deref(), Some("Private reply"));
    let both = hiring::openings(&world.multi, OpeningFilter::default()).await?;
    assert_eq!(both.rows.len(), 2);
    assert_eq!(hiring::stages(world.a.handle()).await?.len(), 6);
    assert_eq!(hiring::stages(world.multi.handle()).await?.len(), 12);

    let crossed =
        hiring::add_applicant(&world.a, applicant(&wall.b_opening, "Stolen applicant")).await;
    assert!(crossed.is_err());
    assert!(
        hiring::close_opening(
            &world.a,
            At {
                id: wall.b_opening.clone(),
                version: 1,
            },
        )
        .await
        .is_err()
    );
    assert!(
        hiring::hire(
            &world.a,
            At {
                id: wall.b_applicant.clone(),
                version: b_shown.row.version,
            },
        )
        .await
        .is_err()
    );
    assert!(
        mail::reply(
            &world.a,
            xlarge_module_recruitment::model::Replying {
                id: wall.b_applicant.clone(),
                body: "Stolen reply".into(),
            },
        )
        .await
        .is_err()
    );

    let a_id = hiring::opening(&world.a, &a_openings.rows[0].id, None)
        .await?
        .applicants[0]
        .id
        .clone();
    let a_current = hiring::applicant_row(world.a.handle(), &a_id).await?;
    let crossed_tag = depth::set_tags(
        &world.multi,
        ApplicantTags {
            id: a_id.clone(),
            version: a_current.version,
            tags: vec![wall.b_tag.clone()],
        },
    )
    .await;
    assert!(
        crossed_tag.is_err(),
        "a multi-company session cannot mix parents"
    );

    let public =
        hiring::add_applicant(&world.multi, applicant(&wall.b_opening, "Public B")).await?;
    assert_eq!(public.row.company, "south");
    assert_eq!(public.row.stage, "south:applied");
    assert_eq!(public.row.opening, wall.b_opening);

    let reading = world.a.handle().company_read();
    for table in TABLES {
        let mut response = reading
            .conn()
            .query(format!(
                "SELECT VALUE record::id(company ?? type::record('company', 'the')) FROM {table}"
            ))
            .await
            .map_err(AppError::from)?;
        let companies: Vec<String> = response.take(0).map_err(AppError::from)?;
        assert!(!companies.is_empty(), "{table}");
        assert!(companies.iter().all(|company| company == "the"), "{table}");
    }
    reading
        .conn()
        .query(
            "UPDATE type::record('applicant', $id)
             SET expected_kurus = 1, version = version + 1",
        )
        .bind(("id", wall.b_applicant.clone()))
        .await
        .ok();
    reading
        .conn()
        .query("DELETE type::record('applicant', $id)")
        .bind(("id", wall.b_applicant.clone()))
        .await
        .ok();
    let raw_create = reading
        .conn()
        .query(
            "CREATE applicant_reply SET company = company:south,
                 applicant = type::record('applicant', $applicant), body = 'Stolen',
                 by = type::record('app_user', $by)",
        )
        .bind(("applicant", a_id.clone()))
        .bind(("by", world.user.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let mut raw_create = raw_create;
    let created: Vec<serde_json::Value> = raw_create.take(0).map_err(AppError::from)?;
    assert!(created.is_empty());
    let kept = hiring::applicant(&world.multi, &wall.b_applicant).await?;
    assert_eq!(kept.row.expected_kurus, Some(50_000));
    assert_eq!(kept.replies.len(), 1);
    Ok(())
}

#[tokio::test]
async fn an_erasure_sweep_stays_inside_its_company() -> Result<()> {
    let wall = make_wall().await?;
    let world = &wall.world;
    let a_opening = hiring::openings(&world.a, OpeningFilter::default())
        .await?
        .rows[0]
        .id
        .clone();
    let a_version = hiring::opening_row(world.a.handle(), &a_opening)
        .await?
        .version;
    hiring::close_opening(
        &world.a,
        At {
            id: a_opening.clone(),
            version: a_version,
        },
    )
    .await?;
    let b_version = hiring::opening_row(world.b.handle(), &wall.b_opening)
        .await?
        .version;
    hiring::close_opening(
        &world.b,
        At {
            id: wall.b_opening.clone(),
            version: b_version,
        },
    )
    .await?;
    let a_id = hiring::opening(&world.a, &a_opening, None)
        .await?
        .applicants[0]
        .id
        .clone();

    let later = world
        .db
        .clone()
        .with_clock(Clock::fixed("2026-12-21T09:00:00Z").expect("an instant"));
    let a_later = open_again(&later, &world.handle, "a@example.com").await?;
    assert_eq!(hiring::sweep(&a_later).await?, 1);
    let erased = hiring::applicant(&world.a, &a_id).await?;
    assert!(erased.row.erased);
    assert!(erased.row.survey_score.is_none());
    assert_eq!(erased.replies[0].body, None);
    let other = hiring::applicant(&world.b, &wall.b_applicant).await?;
    assert!(!other.row.erased);
    assert_eq!(other.row.survey_score, Some(5));
    assert_eq!(other.replies[0].body.as_deref(), Some("Private reply"));
    Ok(())
}

#[tokio::test]
async fn old_openings_and_applicants_migrate_to_the_first_company() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "REMOVE FIELD IF EXISTS company ON job_opening;
             REMOVE FIELD IF EXISTS company ON applicant;
             REMOVE FIELD IF EXISTS company ON applicant_move;
             REMOVE FIELD IF EXISTS company ON applicant_reply;
             CREATE job_opening:old SET code = 'ILN-OLD', title = 'Old opening',
                 sought = 1, hired = 0, state = 'open', created_by = type::record('app_user', $by);
             CREATE applicant:old SET opening = job_opening:old, name = 'Old applicant',
                 email = 'old@example.com', stage = recruitment_stage:applied,
                 expected_kurus = 40000, created_by = type::record('app_user', $by);
             CREATE applicant_move:old SET applicant = applicant:old,
                 to_stage = recruitment_stage:applied, by = type::record('app_user', $by);
             CREATE applicant_reply:old SET applicant = applicant:old, body = 'Old reply',
                 by = type::record('app_user', $by);
             UPDATE _schema_version:recruitment SET fingerprint = NONE;",
        )
        .bind(("by", world.user.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_recruitment::migrate(&world.handle).await?;
    let old = hiring::opening_row(world.a.handle(), "old").await?;
    assert_eq!(old.company, "the");
    let applicant = hiring::applicant_row(world.a.handle(), "old").await?;
    assert_eq!(applicant.company, "the");
    assert_eq!(applicant.expected_kurus, Some(40_000));
    assert!(hiring::opening_row(world.b.handle(), "old").await.is_err());
    assert!(
        hiring::applicant_row(world.b.handle(), "old")
            .await
            .is_err()
    );
    let shown = hiring::applicant(&world.a, "old").await?;
    assert_eq!(shown.moves.len(), 1);
    assert_eq!(shown.replies[0].body.as_deref(), Some("Old reply"));
    let refused = world
        .handle
        .conn()
        .query("DELETE applicant_reply:old")
        .await
        .map_err(AppError::from)?
        .check();
    assert!(
        refused.is_err(),
        "the migration restored the append-only rule"
    );
    Ok(())
}
