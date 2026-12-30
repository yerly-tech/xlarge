//! Recruitment depth (spec 178, C46): interviewers on an opening, an interview
//! on the calendar, one rating from each interviewer, a source, tags, a degree,
//! salaries in whole kurus, and the talent pool of refused applicants who
//! consented to be kept.

use xlarge_module_employees::model::NewEmployee;
use xlarge_module_recruitment::model::{
    ApplicantTags, NewApplicant, NewCatalogue, NewInterview, NewOpening, NewRating, Particulars,
    Pooling, Rejecting, SetInterviewers,
};
use xlarge_module_recruitment::{depth, hiring};
use xlarge_platform::clock::LocalDay;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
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

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

fn card(name: &str) -> NewEmployee {
    NewEmployee {
        name: name.into(),
        phone: None,
        position: None,
        department: None,
        manager: None,
        hired_at: None,
    }
}

fn refused(result: Result<impl Sized>) -> String {
    match result {
        Ok(_) => panic!("expected a refusal"),
        Err(err) => err.code,
    }
}

#[tokio::test]
async fn an_opening_s_interview_is_rated_once_and_a_refused_applicant_stays_in_the_pool()
-> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com").await?;

    let ada = xlarge_module_employees::actions::create(&handle, mia.actor(), card("Ada")).await?;
    let ben = xlarge_module_employees::actions::create(&handle, mia.actor(), card("Ben")).await?;
    let cam = xlarge_module_employees::actions::create(&handle, mia.actor(), card("Cam")).await?;

    let opening = hiring::create_opening(
        &mia,
        NewOpening {
            title: "Laboratory technician".into(),
            department: None,
            position: None,
            sought: 1,
            description: None,
        },
    )
    .await?;
    let set = depth::set_interviewers(
        &mia,
        SetInterviewers {
            id: opening.row.id.clone(),
            version: opening.row.version,
            interviewers: vec![ada.id.clone(), ada.id.clone(), ben.id.clone()],
        },
    )
    .await?;
    let mut got = set.interviewers.clone();
    got.sort();
    let mut want = vec![ada.id.clone(), ben.id.clone()];
    want.sort();
    assert_eq!(got, want);
    assert_eq!(set.version, opening.row.version + 1);
    assert_eq!(
        refused(
            depth::set_interviewers(
                &mia,
                SetInterviewers {
                    id: opening.row.id.clone(),
                    version: opening.row.version,
                    interviewers: vec![ada.id.clone()],
                },
            )
            .await
        ),
        "recruitment.stale"
    );
    let mut still = depth::interviewers(&handle, &opening.row.id).await?;
    still.sort();
    assert_eq!(still, want);
    assert_eq!(
        refused(
            depth::set_interviewers(
                &mia,
                SetInterviewers {
                    id: opening.row.id.clone(),
                    version: set.version,
                    interviewers: vec!["nobody".into()],
                },
            )
            .await
        ),
        "recruitment.no_such_interviewer"
    );

    let grace = hiring::add_applicant(
        &mia,
        NewApplicant {
            opening: Some(opening.row.id.clone()),
            id: None,
            name: "Grace Hopper".into(),
            email: Some("grace@example.com".into()),
            phone: None,
            notes: None,
            cv: None,
        },
    )
    .await?;

    assert_eq!(
        refused(depth::add_source(&handle, NewCatalogue { name: "  ".into() }).await),
        "recruitment.catalogue_name"
    );
    let source = depth::add_source(
        &handle,
        NewCatalogue {
            name: "Referral".into(),
        },
    )
    .await?;
    assert_eq!(
        refused(
            depth::add_source(
                &handle,
                NewCatalogue {
                    name: " referral ".into(),
                },
            )
            .await
        ),
        "recruitment.catalogue_taken"
    );
    let degree = depth::add_degree(
        &handle,
        NewCatalogue {
            name: "Bachelor".into(),
        },
    )
    .await?;
    assert_eq!(
        refused(
            depth::set_particulars(
                &mia,
                Particulars {
                    id: grace.row.id.clone(),
                    version: grace.row.version,
                    source: Some(source.id.clone()),
                    degree: Some(degree.id.clone()),
                    expected_kurus: Some(-1),
                    offered_kurus: Some(3_000_000),
                },
            )
            .await
        ),
        "recruitment.bad_pay"
    );
    let offered = depth::set_particulars(
        &mia,
        Particulars {
            id: grace.row.id.clone(),
            version: grace.row.version,
            source: Some(source.id.clone()),
            degree: Some(degree.id.clone()),
            expected_kurus: Some(2_500_000),
            offered_kurus: Some(3_000_000),
        },
    )
    .await?;
    assert_eq!(offered.row.source.as_deref(), Some(source.id.as_str()));
    assert_eq!(offered.row.degree.as_deref(), Some(degree.id.as_str()));
    assert_eq!(offered.row.expected_kurus, Some(2_500_000));
    assert_eq!(offered.row.offered_kurus, Some(3_000_000));
    assert_eq!(offered.row.version, grace.row.version + 1);

    let shift = depth::add_tag(
        &handle,
        NewCatalogue {
            name: "Shift".into(),
        },
    )
    .await?;
    let night = depth::add_tag(
        &handle,
        NewCatalogue {
            name: "Night".into(),
        },
    )
    .await?;
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_module_recruitment::actions::definitions())?;
    let mut ignored = Vec::new();
    for (action, piece) in [
        ("recruitment.sources", " FERR "),
        ("recruitment.degrees", "CHEL"),
        ("recruitment.tags", "IGHT"),
    ] {
        for (query, wanted) in [(piece, 1), ("absent", 0)] {
            let answer = registry
                .call(&mia, action, serde_json::json!({"query": query}))
                .await?;
            if answer["rows"].as_array().map(Vec::len) != Some(wanted) {
                ignored.push((action, query));
            }
        }
    }
    assert!(ignored.is_empty(), "{ignored:?}");

    let tagged = depth::set_tags(
        &mia,
        ApplicantTags {
            id: grace.row.id.clone(),
            version: offered.row.version,
            tags: vec![shift.id.clone(), shift.id.clone(), night.id.clone()],
        },
    )
    .await?;
    let mut tags = tagged.row.tags.clone();
    tags.sort();
    let mut expected_tags = vec![shift.id.clone(), night.id.clone()];
    expected_tags.sort();
    assert_eq!(tags, expected_tags);
    let only_night = depth::set_tags(
        &mia,
        ApplicantTags {
            id: grace.row.id.clone(),
            version: tagged.row.version,
            tags: vec![night.id.clone()],
        },
    )
    .await?;
    assert_eq!(only_night.row.tags, vec![night.id.clone()]);
    assert_eq!(
        refused(
            depth::set_tags(
                &mia,
                ApplicantTags {
                    id: grace.row.id.clone(),
                    version: tagged.row.version,
                    tags: vec![shift.id.clone()],
                },
            )
            .await
        ),
        "recruitment.stale"
    );
    assert_eq!(
        hiring::applicant(&mia, &grace.row.id).await?.row.tags,
        vec![night.id.clone()]
    );

    assert_eq!(
        refused(
            depth::add_interview(
                &mia,
                NewInterview {
                    applicant: grace.row.id.clone(),
                    starts: "2026-11-16T10:00:00Z".into(),
                    ends: "2026-11-16T09:00:00Z".into(),
                    note: None,
                },
            )
            .await
        ),
        "recruitment.interview_span"
    );
    let interview = depth::add_interview(
        &mia,
        NewInterview {
            applicant: grace.row.id.clone(),
            starts: "2026-11-16T09:00:00Z".into(),
            ends: "2026-11-16T10:00:00Z".into(),
            note: Some("First conversation".into()),
        },
    )
    .await?;
    let day = LocalDay::of(interview.starts_at, mia.timezone())
        .date
        .format("%Y-%m-%d")
        .to_string();
    assert_eq!(interview.day, day);
    assert_eq!(interview.applicant, grace.row.id);
    let month = depth::calendar(
        &mia,
        xlarge_platform::calendar::Range {
            from: "2026-11-01".into(),
            to: "2026-11-30".into(),
        },
    )
    .await?;
    let rows = month["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"].as_str(), Some(interview.id.as_str()));
    assert_eq!(rows[0]["day"].as_str(), Some(day.as_str()));
    assert_eq!(rows[0]["title"].as_str(), Some("Grace Hopper"));
    assert_eq!(
        rows[0]["screen"].as_str(),
        Some("screen:recruitment.applicant")
    );
    let empty = depth::calendar(
        &mia,
        xlarge_platform::calendar::Range {
            from: "2026-12-01".into(),
            to: "2026-12-31".into(),
        },
    )
    .await?;
    assert!(empty["rows"].as_array().expect("rows").is_empty());

    assert_eq!(
        refused(
            depth::rate(
                &mia,
                NewRating {
                    interview: interview.id.clone(),
                    employee: ada.id.clone(),
                    rating: 0,
                    note: None,
                },
            )
            .await
        ),
        "recruitment.bad_rating"
    );
    let adas = depth::rate(
        &mia,
        NewRating {
            interview: interview.id.clone(),
            employee: ada.id.clone(),
            rating: 4,
            note: None,
        },
    )
    .await?;
    assert_eq!(adas.rating, 4);
    let bens = depth::rate(
        &mia,
        NewRating {
            interview: interview.id.clone(),
            employee: ben.id.clone(),
            rating: 5,
            note: Some("Strong".into()),
        },
    )
    .await?;
    assert_eq!(bens.rating, 5);
    assert_eq!(
        refused(
            depth::rate(
                &mia,
                NewRating {
                    interview: interview.id.clone(),
                    employee: cam.id.clone(),
                    rating: 3,
                    note: None,
                },
            )
            .await
        ),
        "recruitment.not_an_interviewer"
    );
    assert_eq!(
        refused(
            depth::rate(
                &mia,
                NewRating {
                    interview: interview.id.clone(),
                    employee: ada.id.clone(),
                    rating: 2,
                    note: None,
                },
            )
            .await
        ),
        "recruitment.rated_already"
    );
    assert_eq!(depth::ratings(&handle, &interview.id).await?.len(), 2);

    assert!(
        depth::pool(&mia, &xlarge_platform::page::Page::default())
            .await?
            .rows
            .is_empty()
    );
    let rejected = hiring::reject(
        &mia,
        Rejecting {
            id: grace.row.id.clone(),
            version: only_night.row.version,
            reason: "The seat went to somebody else".into(),
        },
    )
    .await?;
    assert!(
        depth::pool(&mia, &xlarge_platform::page::Page::default())
            .await?
            .rows
            .is_empty()
    );
    let pooled = hiring::pool_consent(
        &mia,
        Pooling {
            id: grace.row.id.clone(),
            version: rejected.row.version,
            given_on: "2026-11-01".into(),
            how: "Signed the pool form".into(),
        },
    )
    .await?;
    let pool = depth::pool(&mia, &xlarge_platform::page::Page::default()).await?;
    assert_eq!(pool.rows.len(), 1);
    assert_eq!(pool.rows[0].id, grace.row.id);
    assert_eq!(pool.rows[0].expected_kurus, Some(2_500_000));
    hiring::pool_withdraw(
        &mia,
        xlarge_module_recruitment::model::At {
            id: grace.row.id.clone(),
            version: pooled.row.version,
        },
    )
    .await?;
    assert!(
        depth::pool(&mia, &xlarge_platform::page::Page::default())
            .await?
            .rows
            .is_empty()
    );
    Ok(())
}
