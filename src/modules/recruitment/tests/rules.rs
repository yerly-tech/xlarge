//! Every rule this module promises (spec 119), with a test that tries to break
//! it: an opening for two filled by two hires, each a staff card, closing
//! itself; applicants moved one stage at a time from the stage read,
//! rejected with a reason; hired once; kept the period after their opening
//! closed and swept, their CV with them; and one workspace's never another's.

use xlarge_module_recruitment::hiring;
use xlarge_module_recruitment::model::{At, NewApplicant, NewOpening, Pooling, Rejecting};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::{self, NewAttachment, Retention, Store};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["recruitment", "employees", "departments"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_employees::seed(&handle).await?;
    xlarge_module_recruitment::migrate(&handle).await?;
    xlarge_module_recruitment::seed(&handle).await?;
    Ok(handle)
}

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

async fn on(day: &str) -> Result<(Db, Handle, Ctx)> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed(&format!("{day}T09:00:00Z")).expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    Ok((db, handle, manager))
}

fn an_applicant(opening: &str, name: &str) -> NewApplicant {
    NewApplicant {
        opening: Some(opening.into()),
        id: None,
        name: name.into(),
        email: Some(format!(
            "{}@example.com",
            name.to_lowercase().replace(' ', ".")
        )),
        phone: Some("0555 000 00 00".into()),
        notes: None,
        cv: None,
    }
}

fn at(id: &str, version: i64) -> At {
    At {
        id: id.into(),
        version,
    }
}

/// From the first stage to the last, one at a time.
async fn to_the_last_stage(ctx: &Ctx, id: &str) -> Result<i64> {
    let mut shown = hiring::applicant(ctx, id).await?;
    while shown.may_advance {
        shown = hiring::advance(ctx, at(id, shown.row.version)).await?;
    }
    Ok(shown.row.version)
}

#[tokio::test]
async fn an_opening_for_two_is_filled_by_two_hires_and_closes_itself() -> Result<()> {
    let (_db, handle, mia) = on("2026-10-14").await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Laboratory technician".into(),
            department: None,
            position: Some("ENGINEER".into()),
            sought: 2,
            description: None,
        },
    )
    .await?;
    assert!(
        opening.row.code.starts_with("ILN-2026-"),
        "{}",
        opening.row.code
    );
    assert_eq!(opening.row.state, "open");
    let id = opening.row.id.clone();
    let mut people = Vec::new();
    for name in ["Ada Lovelace", "Bob Kahn", "Cem Kaya"] {
        let added = hiring::add_applicant(&mia, an_applicant(&id, name)).await?;
        assert_eq!(added.row.stage, "applied");
        people.push(added.row.id.clone());
    }
    // One stage at a time, from the stage read: a move read before another
    // is refused.
    let ada = hiring::applicant(&mia, &people[0]).await?;
    hiring::advance(&mia, at(&ada.row.id, ada.row.version)).await?;
    refused_with(
        hiring::advance(&mia, at(&ada.row.id, ada.row.version)).await,
        "recruitment.stale",
    );
    let screening = hiring::applicant(&mia, &people[0]).await?;
    assert_eq!(screening.row.stage, "screening");
    // Hired only from the last stage.
    refused_with(
        hiring::hire(&mia, at(&people[0], screening.row.version)).await,
        "recruitment.cannot_hire",
    );
    // Cem is rejected with the reason; a rejection is not moved on.
    let cem = hiring::applicant(&mia, &people[2]).await?;
    refused_with(
        hiring::reject(
            &mia,
            Rejecting {
                id: people[2].clone(),
                version: cem.row.version,
                reason: " ".into(),
            },
        )
        .await,
        "recruitment.say_why",
    );
    let rejected = hiring::reject(
        &mia,
        Rejecting {
            id: people[2].clone(),
            version: cem.row.version,
            reason: "Another fit better".into(),
        },
    )
    .await?;
    assert_eq!(rejected.row.stage, "rejected");
    assert!(!rejected.may_advance && !rejected.may_hire && !rejected.may_reject);
    let waiting = hiring::add_applicant(&mia, an_applicant(&id, "Dee")).await?;
    let candidate = &waiting.row.id;
    let version = to_the_last_stage(&mia, candidate).await?;
    let screen = include_str!("../surfaces/applicant.toml");
    let hire = screen
        .split("[[components]]")
        .find(|c| c.contains("action = \"recruitment.hire\""))
        .expect("hire button");
    assert!(hire.contains("when = \"/applicant/mayHire\""));
    assert!(hiring::applicant(&mia, candidate).await?.may_hire);
    // Ada and Bob hired, each with a staff card in the opening's position.
    for person in &people[..2] {
        let version = to_the_last_stage(&mia, person).await?;
        let hired = hiring::hire(&mia, at(person, version)).await?;
        assert_eq!(hired.row.stage, "hired");
        let card = hired.row.card.clone().expect("a staff card");
        let staff = xlarge_module_employees::actions::get(&handle, &card).await?;
        assert_eq!(staff.name, hired.row.name);
        assert_eq!(staff.position.as_deref(), Some("ENGINEER"));
        assert_eq!(staff.hired_at.as_deref(), Some("2026-10-14"));
        // Hired once.
        refused_with(
            hiring::hire(&mia, at(person, hired.row.version)).await,
            "recruitment.cannot_hire",
        );
        assert_eq!(
            hired.moves.last().map(|one| one.to_stage.as_str()),
            Some("recruitment.stage.hired")
        );
    }
    let filled = hiring::opening(&mia, &id, None).await?;
    assert_eq!((filled.row.hired, filled.row.state.as_str()), (2, "closed"));
    assert_eq!(filled.row.closed_on.as_deref(), Some("2026-10-14"));
    assert!(!hiring::applicant(&mia, candidate).await?.may_hire);
    refused_with(
        hiring::hire(&mia, at(candidate, version)).await,
        "recruitment.opening_closed",
    );
    refused_with(
        hiring::add_applicant(&mia, an_applicant(&id, "Dan Brown")).await,
        "recruitment.opening_closed",
    );
    Ok(())
}

#[tokio::test]
async fn an_applicant_is_kept_thirty_days_after_the_opening_closed_and_then_swept() -> Result<()> {
    let (db, handle, mia) = on("2026-01-10").await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Driver".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let cv = files::attach(
        &handle,
        mia.files(),
        &TenantId::parse("acme")?,
        mia.actor(),
        NewAttachment {
            name: "cv.pdf",
            content_type: "application/pdf",
            bytes: b"%PDF-1.4 a CV".to_vec(),
            about: None,
            retention: Retention::Ordinary,
        },
    )
    .await?;
    let mut asking = an_applicant(&opening.row.id, "Eve Long");
    asking.cv = Some(cv.id.clone());
    let eve = hiring::add_applicant(&mia, asking).await?;
    assert_eq!(
        files::get(&handle, &cv.id).await?.about.as_deref(),
        Some(format!("applicant:{}", eve.row.id).as_str())
    );
    // Still open: nothing is swept, however long.
    assert_eq!(hiring::sweep(&mia).await?, 0);
    hiring::close_opening(&mia, at(&opening.row.id, opening.row.version)).await?;
    // 29 days after it closed: kept; 31: erased, the CV with it, once.
    // Later days, with the store the CV is in.
    let later = |day: &str| {
        let db = db
            .clone()
            .with_clock(Clock::fixed(&format!("{day}T09:00:00Z")).expect("an instant"));
        let handle = handle.clone();
        let store = mia.files().clone();
        async move {
            let grant =
                identity::sign_in(&handle, "mia@example.com", "a long enough password").await?;
            Ctx::open(&db, &store, "acme", &grant.token).await
        }
    };
    assert_eq!(hiring::sweep(&later("2026-02-08").await?).await?, 0);
    let sweeper = later("2026-02-10").await?;
    assert_eq!(hiring::sweep(&sweeper).await?, 1);
    let gone = hiring::applicant(&mia, &eve.row.id).await?;
    assert!(gone.row.erased);
    assert_eq!(gone.row.name, "Erased");
    assert!(gone.row.email.is_none() && gone.row.phone.is_none() && gone.row.cv.is_none());
    assert!(
        files::get(&handle, &cv.id).await.is_err(),
        "the CV is still there"
    );
    assert_eq!(hiring::sweep(&sweeper).await?, 0);
    Ok(())
}

#[tokio::test]
async fn one_workspace_s_openings_and_applicants_are_another_s_never() -> Result<()> {
    let (db, _handle, mia) = on("2026-10-14").await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Chemist".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let ada = hiring::add_applicant(&mia, an_applicant(&opening.row.id, "Ada Lovelace")).await?;
    let other = workspace(&db, "globex").await?;
    let stranger = signed_in(&db, &other, "globex", "sam@example.com", Role::Owner).await?;
    refused_with(
        hiring::opening(&stranger, &opening.row.id, None).await,
        "recruitment.no_such_opening",
    );
    refused_with(
        hiring::applicant(&stranger, &ada.row.id).await,
        "recruitment.no_such_applicant",
    );
    assert!(
        hiring::openings(&stranger, Default::default())
            .await?
            .rows
            .is_empty()
    );
    // Staff of the same workspace see the opening, not who applied.
    let staff = signed_in(&db, &_handle, "acme", "sam@example.com", Role::Staff).await?;
    assert!(
        hiring::opening(&staff, &opening.row.id, None)
            .await?
            .applicants
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn the_stages_are_the_workspace_s_own_and_an_applicant_walks_them_in_order() -> Result<()> {
    use xlarge_module_recruitment::model::{NewStage, StageChange};
    let (db, handle, mia) = on("2026-10-14").await?;
    let sown = hiring::stages(&handle).await?;
    let keys: Vec<&str> = sown.iter().map(|stage| stage.id.as_str()).collect();
    assert_eq!(
        keys,
        [
            "applied",
            "screening",
            "interview",
            "offer",
            "hired",
            "rejected"
        ]
    );
    assert_eq!(sown[0].label, "recruitment.stage.applied");
    // Staff may not change them.
    let staff = signed_in(&db, &handle, "acme", "sam@example.com", Role::Staff).await?;
    refused_with(
        hiring::add_stage(
            &staff,
            NewStage {
                name: "Test day".into(),
            },
        )
        .await,
        "recruitment.admin_only",
    );
    // A stage of the owner's after interview; screening put away; interview
    // renamed.
    let added = hiring::add_stage(
        &mia,
        NewStage {
            name: "Test day".into(),
        },
    )
    .await?;
    let test_day = added
        .iter()
        .find(|stage| stage.label == "Test day")
        .expect("added")
        .clone();
    hiring::update_stage(
        &mia,
        StageChange {
            id: test_day.id.clone(),
            version: None,
            name: None,
            position: Some(35),
        },
    )
    .await?;
    let screening = sown
        .iter()
        .find(|stage| stage.id == "screening")
        .expect("sown");
    hiring::archive_stage(&mia, at("screening", screening.version), true).await?;
    let interview = sown
        .iter()
        .find(|stage| stage.id == "interview")
        .expect("sown");
    let renamed = hiring::update_stage(
        &mia,
        StageChange {
            id: "interview".into(),
            version: Some(interview.version),
            name: Some("First interview".into()),
            position: None,
        },
    )
    .await?;
    assert!(renamed.iter().any(|stage| stage.label == "First interview"));
    // Applied, first interview, test day, offer: then hired.
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Chemist".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let ada = hiring::add_applicant(&mia, an_applicant(&opening.row.id, "Ada Lovelace")).await?;
    let mut walked = vec![ada.row.stage_label.clone()];
    let mut shown = ada;
    while shown.may_advance {
        shown = hiring::advance(&mia, at(&shown.row.id, shown.row.version)).await?;
        walked.push(shown.row.stage_label.clone());
    }
    assert_eq!(
        walked,
        [
            "recruitment.stage.applied",
            "First interview",
            "Test day",
            "recruitment.stage.offer"
        ]
    );
    assert!(shown.may_hire);
    Ok(())
}

#[tokio::test]
async fn a_rejected_applicant_goes_thirty_days_on_unless_they_consented_to_the_pool() -> Result<()>
{
    let (db, handle, mia) = on("2026-01-10").await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Chemist".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let ada = hiring::add_applicant(&mia, an_applicant(&opening.row.id, "Ada Lovelace")).await?;
    let bob = hiring::add_applicant(&mia, an_applicant(&opening.row.id, "Bob Ross")).await?;
    let rejecting = |id: &str, version: i64| Rejecting {
        id: id.into(),
        version,
        reason: "Not this time".into(),
    };
    let ada = hiring::reject(&mia, rejecting(&ada.row.id, ada.row.version)).await?;
    assert_eq!(ada.row.rejected_on.as_deref(), Some("2026-01-10"));
    // Bob agrees to be kept for later openings, in writing.
    let bob = hiring::reject(&mia, rejecting(&bob.row.id, bob.row.version)).await?;
    let pooled = hiring::pool_consent(
        &mia,
        Pooling {
            id: bob.row.id.clone(),
            version: bob.row.version,
            given_on: "2026-01-10".into(),
            how: "Signed the pool form".into(),
        },
    )
    .await?;
    assert!(pooled.pooled);
    refused_with(
        hiring::pool_consent(
            &mia,
            Pooling {
                id: bob.row.id.clone(),
                version: pooled.row.version,
                given_on: "2026-01-10".into(),
                how: "Again".into(),
            },
        )
        .await,
        "recruitment.cannot_pool",
    );
    let later = |day: &str| {
        let db = db
            .clone()
            .with_clock(Clock::fixed(&format!("{day}T09:00:00Z")).expect("an instant"));
        let handle = handle.clone();
        let store = mia.files().clone();
        async move {
            let grant =
                identity::sign_in(&handle, "mia@example.com", "a long enough password").await?;
            Ctx::open(&db, &store, "acme", &grant.token).await
        }
    };
    // The opening still open: Ada goes 31 days after her rejection; Bob, in
    // the pool, stays.
    let sweeper = later("2026-02-11").await?;
    assert_eq!(hiring::sweep(&sweeper).await?, 1);
    assert!(hiring::applicant(&mia, &ada.row.id).await?.row.erased);
    assert!(!hiring::applicant(&mia, &bob.row.id).await?.row.erased);
    // Bob withdraws: kept the period after, then erased.
    let withdrawn = hiring::pool_withdraw(&sweeper, at(&bob.row.id, pooled.row.version)).await?;
    assert!(!withdrawn.pooled);
    assert_eq!(hiring::sweep(&later("2026-03-10").await?).await?, 0);
    assert_eq!(hiring::sweep(&later("2026-03-14").await?).await?, 1);
    // The keeping is 30 days at most.
    let olga = signed_in(&db, &handle, "acme", "olga@example.com", Role::Owner).await?;
    refused_with(
        hiring::set_settings(
            &olga,
            serde_json::from_value(serde_json::json!({ "version": 0, "keepDays": 180 }))
                .expect("a change"),
        )
        .await,
        "recruitment.bad_keep_days",
    );
    Ok(())
}

/// The link write is the step after the staff card exists. When it fails,
/// the card stays named on the applicant and the next hire finishes, without
/// a second card or a second seat.
#[tokio::test]
async fn a_hire_whose_link_fails_is_finished_by_the_next_hire() -> Result<()> {
    let (_db, handle, mia) = on("2026-10-14").await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Chemist".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let added = hiring::add_applicant(&mia, an_applicant(&opening.row.id, "Ada Lovelace")).await?;
    let version = to_the_last_stage(&mia, &added.row.id).await?;
    handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE hire_link_fails ON TABLE applicant_move \
             WHEN $event = 'CREATE' THEN { THROW '{\"code\":\"recruitment.link_failed\"}' };",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let failed = hiring::hire(&mia, at(&added.row.id, version)).await;
    assert!(failed.is_err(), "the link was refused: {failed:?}");
    let stuck = hiring::applicant(&mia, &added.row.id).await?;
    let card = stuck
        .row
        .card
        .clone()
        .expect("the card is kept on the applicant");
    assert_eq!(stuck.row.stage, "offer");
    assert!(stuck.may_hire, "the next hire can finish");
    let cards: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM employees")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(cards, vec![card.clone()]);
    handle
        .conn()
        .query("REMOVE EVENT hire_link_fails ON TABLE applicant_move")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let hired = hiring::hire(&mia, at(&added.row.id, stuck.row.version)).await?;
    assert_eq!(hired.row.stage, "hired");
    assert_eq!(hired.row.card.as_deref(), Some(card.as_str()));
    let cards: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM employees")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(cards.len(), 1);
    let filled = hiring::opening(&mia, &opening.row.id, None).await?;
    assert_eq!((filled.row.hired, filled.row.state.as_str()), (1, "closed"));
    Ok(())
}

/// The sweep clears the copies of what the applicant wrote, not only the
/// applicant row and the CV. Reply and survey rows stay for anonymous counts.
#[tokio::test]
async fn a_sweep_clears_the_copies_of_what_the_applicant_wrote() -> Result<()> {
    use xlarge_module_recruitment::depth;
    use xlarge_module_recruitment::mail;
    use xlarge_module_recruitment::model::{
        NewApplicantSkill, NewInterview, NewOpeningSurvey, Replying, SurveyAnswer, SurveyOf,
        SurveyQuestion,
    };
    use xlarge_module_recruitment::skills;
    use xlarge_module_recruitment::survey;

    let (db, handle, mia) = on("2026-01-10").await?;
    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Driver".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let eve = hiring::add_applicant(&mia, an_applicant(&opening.row.id, "Eve Long")).await?;
    let letter = files::attach(
        &handle,
        mia.files(),
        &TenantId::parse("acme")?,
        mia.actor(),
        NewAttachment {
            name: "letter.pdf",
            content_type: "application/pdf",
            bytes: b"%PDF-1.4 a letter".to_vec(),
            about: Some(format!("applicant:{}", eve.row.id)),
            retention: Retention::Ordinary,
        },
    )
    .await?;
    skills::set(
        &mia,
        NewApplicantSkill {
            applicant: Some(eve.row.id.clone()),
            id: None,
            version: None,
            skill: Some("HPLC".into()),
            skill_code: None,
            level: 3,
            note: Some("trained on the night shift".into()),
        },
    )
    .await?;
    depth::add_interview(
        &mia,
        NewInterview {
            applicant: eve.row.id.clone(),
            starts: "2026-01-10T09:00:00Z".into(),
            ends: "2026-01-10T10:00:00Z".into(),
            note: Some("asked about the night shift".into()),
        },
    )
    .await?;
    survey::save(
        &mia,
        NewOpeningSurvey {
            opening: opening.row.id.clone(),
            title: "A few questions".into(),
            pass_score: Some(0),
            stage: None,
            questions: vec![SurveyQuestion {
                id: "q1".into(),
                text: "Ready?".into(),
                kind: "text".into(),
                options: Vec::new(),
                after: String::new(),
                when: String::new(),
                points: 0,
                correct: String::new(),
            }],
        },
    )
    .await?;
    let sent = survey::send(
        &mia,
        SurveyOf {
            opening: opening.row.id.clone(),
        },
    )
    .await?;
    survey::answer(
        &handle,
        SurveyAnswer {
            token: sent[0].secret.clone(),
            answers: serde_json::from_value(serde_json::json!({"q1": "private answer"}))
                .expect("answers"),
        },
    )
    .await?;
    mail::reply(
        &mia,
        Replying {
            id: eve.row.id.clone(),
            body: "Thank you for applying.".into(),
        },
    )
    .await?;
    hiring::close_opening(&mia, at(&opening.row.id, opening.row.version)).await?;
    let later = db
        .clone()
        .with_clock(Clock::fixed("2026-02-10T09:00:00Z").expect("an instant"));
    let grant = identity::sign_in(&handle, "mia@example.com", "a long enough password").await?;
    let sweeper = Ctx::open(&later, mia.files(), "acme", &grant.token).await?;
    assert_eq!(hiring::sweep(&sweeper).await?, 1);
    let gone = hiring::applicant(&mia, &eve.row.id).await?;
    assert!(gone.row.erased);
    assert!(gone.row.survey_score.is_none());
    assert!(gone.row.survey_passed.is_none());
    assert!(gone.row.survey_answered_at.is_none());
    assert_eq!(gone.replies.len(), 1);
    assert_eq!(gone.replies[0].body, None);
    let mails =
        xlarge_platform::outgoing::page(&handle, &xlarge_platform::page::Page::default()).await?;
    let ours: Vec<_> = mails
        .rows
        .iter()
        .filter(|mail| mail.kind.starts_with("recruitment."))
        .collect();
    assert_eq!(ours.len(), 2, "the reply and the survey mail");
    for mail in ours {
        assert!(
            mail.body.is_empty(),
            "the outbox still holds the words: {mail:?}"
        );
        assert!(
            mail.address.is_none(),
            "the outbox still holds the address: {mail:?}"
        );
    }
    let skills = skills::of(&handle, &eve.row.id).await?;
    assert_eq!(skills.len(), 1);
    assert!(skills[0].note.is_none());
    let mut notes = handle
        .conn()
        .query(
            "SELECT note FROM interview WHERE applicant = type::record('applicant', $id);
             SELECT sent_to, link_hash, answered_at, score, passed
             FROM applicant_survey WHERE applicant = type::record('applicant', $id);",
        )
        .bind(("id", eve.row.id.clone()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let interviews: Vec<serde_json::Value> = notes
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let surveys: Vec<serde_json::Value> = notes
        .take(1)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert!(interviews.iter().all(|row| row["note"].is_null()));
    assert_eq!(surveys.len(), 1, "the anonymous survey count survives");
    for row in &surveys {
        for field in ["sent_to", "answered_at", "score", "passed"] {
            assert!(row[field].is_null(), "{field}: {row}");
        }
        assert_ne!(row["link_hash"], sent[0].secret, "the old link is retired");
        assert!(
            row["link_hash"]
                .as_str()
                .is_some_and(|hash| hash.starts_with("erased:")),
            "{row}"
        );
    }
    refused_with(
        survey::open(&handle, &sent[0].secret).await,
        "recruitment.no_such_survey_link",
    );
    assert!(
        files::get(&handle, &letter.id).await.is_err(),
        "the other file is still there"
    );
    assert_eq!(hiring::sweep(&sweeper).await?, 0, "a repeat is safe");
    Ok(())
}
