//! A course and the revision publishing freezes (spec 168): the code is one
//! when folded, the pass mark is 1 to 100, a published revision refuses a
//! change and a delete, the next draft is the next number, and a course is
//! put away rather than deleted. A method is refused where the laboratory
//! is not installed. Staff and an operator cannot do any of it.

use chrono::Months;
use xlarge_module_employees::model::{Linking, NewEmployee};
use xlarge_module_trainings::assign;
use xlarge_module_trainings::competence;
use xlarge_module_trainings::courses;
use xlarge_module_trainings::learning;
use xlarge_module_trainings::model::{
    Assign, AttemptAt, AttemptStart, Course, CourseAt, CourseChange, EvidenceFilter, Finish,
    Lesson, LessonAt, LessonSave, NewCompetence, NewCourse, NewTraining, Question, QuestionAt,
    QuestionSave, RecordFilter,
};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role, UserState};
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
    for module in ["trainings", "employees", "departments"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_trainings::migrate(&handle).await?;
    xlarge_module_trainings::seed(&handle).await?;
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

async fn direct(handle: &Handle, statement: &str, id: &str) -> Result<()> {
    handle
        .conn()
        .query(statement)
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

fn drafted(code: &str, mark: Option<i64>) -> NewCourse {
    NewCourse {
        code: code.into(),
        title: "Fire safety".into(),
        summary: None,
        training: None,
        method: None,
        iso: None,
        pass_mark: mark,
    }
}

fn change(id: &str, version: i64, title: Option<&str>) -> CourseChange {
    CourseChange {
        id: id.into(),
        version: Some(version),
        title: title.map(str::to_string),
        summary: None,
        training: None,
        method: None,
        iso: None,
        pass_mark: None,
    }
}

fn at(id: &str, version: i64) -> CourseAt {
    CourseAt {
        id: id.into(),
        version: Some(version),
    }
}

fn the(rows: &[Course], code: &str) -> Course {
    rows.iter()
        .find(|one| one.code == code)
        .unwrap_or_else(|| panic!("no {code}"))
        .clone()
}

async fn ask_five(ctx: &Ctx, course: &str) -> Result<Vec<Question>> {
    let mut rows = Vec::new();
    for n in 1..=5 {
        rows = learning::save_question(
            ctx,
            QuestionSave {
                course: course.into(),
                id: None,
                prompt: format!("Question {n}"),
                choices: "Yes\nNo".into(),
                correct: 0,
            },
        )
        .await?;
    }
    Ok(rows)
}

async fn card_for(handle: &Handle, by: &Ctx, person: &Ctx, name: &str) -> Result<()> {
    let made = xlarge_module_employees::actions::create(
        handle,
        by.actor(),
        NewEmployee {
            name: name.into(),
            phone: None,
            position: None,
            department: None,
            manager: None,
            hired_at: Some("2020-01-01".into()),
        },
    )
    .await?;
    xlarge_module_employees::actions::link_user(
        handle,
        Linking {
            id: made.id,
            version: made.version,
            user: Some(Some(person.actor().to_string())),
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_course_code_is_unique_when_folded_and_the_pass_mark_is_from_1_to_100() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    refused_with(
        learning::draft(&mia, drafted("low", Some(0))).await,
        "trainings.bad_pass_mark",
    );
    refused_with(
        learning::draft(&mia, drafted("high", Some(101))).await,
        "trainings.bad_pass_mark",
    );
    refused_with(
        learning::draft(
            &mia,
            NewCourse {
                iso: Some("iso-9001".into()),
                ..drafted("iso", None)
            },
        )
        .await,
        "trainings.no_such_iso",
    );
    let rows = learning::draft(&mia, drafted("fire-1", None)).await?;
    let course = the(&rows, "FIRE-1");
    assert_eq!(course.pass_mark, 80);
    assert_eq!(course.version, 1);
    assert_eq!(course.draft_number, 1);
    assert!(course.published.is_none());
    refused_with(
        learning::draft(&mia, drafted("FIRE-1", Some(90))).await,
        "trainings.code_taken",
    );
    Ok(())
}

#[tokio::test]
async fn a_staff_member_and_an_operator_cannot_draft_save_publish_or_archive() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let course = the(
        &learning::draft(&mia, drafted("fire-1", None)).await?,
        "FIRE-1",
    );
    for (email, role) in [
        ("ada@example.com", Role::Staff),
        ("oli@example.com", Role::Operator),
    ] {
        let person = signed_in(&db, &handle, "acme", email, role).await?;
        refused_with(
            learning::draft(&person, drafted("other", None)).await,
            "trainings.admin_only",
        );
        refused_with(
            learning::save(&person, change(&course.id, course.version, Some("No"))).await,
            "trainings.admin_only",
        );
        refused_with(
            learning::publish(&person, at(&course.id, course.version)).await,
            "trainings.admin_only",
        );
        refused_with(
            learning::archive(&person, at(&course.id, course.version)).await,
            "trainings.admin_only",
        );
    }
    Ok(())
}

#[tokio::test]
async fn publishing_freezes_the_revision_opens_the_next_and_archive_keeps_the_course() -> Result<()>
{
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let drafted = the(
        &learning::draft(&mia, drafted("fire-1", Some(80))).await?,
        "FIRE-1",
    );
    let first = drafted.draft.clone();
    ask_five(&mia, &drafted.id).await?;
    let published = the(
        &learning::publish(&mia, at(&drafted.id, drafted.version)).await?,
        "FIRE-1",
    );
    assert_eq!(published.version, drafted.version + 1);
    assert_eq!(published.published.as_deref(), Some(first.as_str()));
    assert_eq!(published.published_number, Some(1));
    assert_eq!(published.draft_number, 2);
    assert_ne!(published.draft, first);

    // Straight to the database: a published revision does not change and is
    // not deleted, and neither is the course. A second open draft collides.
    refused_with(
        direct(
            &handle,
            "UPDATE type::record('course_revision', $id) SET published_by = NONE",
            &first,
        )
        .await,
        "trainings.revision_frozen",
    );
    refused_with(
        direct(
            &handle,
            "DELETE type::record('course_revision', $id)",
            &first,
        )
        .await,
        "trainings.kept",
    );
    refused_with(
        direct(&handle, "DELETE type::record('course', $id)", &published.id).await,
        "trainings.kept",
    );
    refused_with(
        direct(
            &handle,
            "CREATE course_revision SET course = type::record('course', $id), number = 9",
            &published.id,
        )
        .await,
        "db.duplicate",
    );

    let saved = the(
        &learning::save(
            &mia,
            change(
                &published.id,
                published.version,
                Some("Fire safety, revised"),
            ),
        )
        .await?,
        "FIRE-1",
    );
    assert_eq!(saved.title, "Fire safety, revised");
    assert_eq!(saved.published_number, Some(1));
    assert_eq!(saved.published.as_deref(), Some(first.as_str()));
    assert_eq!(saved.draft_number, 2);
    let number: Vec<i64> = handle
        .conn()
        .query("SELECT VALUE number FROM type::record('course_revision', $id)")
        .bind(("id", first.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(number, vec![1]);

    let away = the(
        &learning::archive(&mia, at(&saved.id, saved.version)).await?,
        "FIRE-1",
    );
    assert!(away.archived);
    assert_eq!(away.id, published.id);
    refused_with(
        learning::save(&mia, change(&away.id, away.version, Some("After"))).await,
        "trainings.course_archived",
    );
    refused_with(
        learning::publish(&mia, at(&away.id, away.version)).await,
        "trainings.course_archived",
    );
    Ok(())
}

#[tokio::test]
async fn a_save_at_the_wrong_version_is_stale() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let course = the(
        &learning::draft(&mia, drafted("fire-1", None)).await?,
        "FIRE-1",
    );
    refused_with(
        learning::save(&mia, change(&course.id, 0, Some("Too late"))).await,
        "trainings.stale",
    );
    let saved = the(&learning::courses(&mia).await?, "FIRE-1");
    assert_eq!(saved.version, 1);
    assert_eq!(saved.title, "Fire safety");
    Ok(())
}

#[tokio::test]
async fn a_method_is_refused_where_there_are_no_laboratory_methods() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let mut naming = drafted("fire-1", None);
    naming.method = Some("ph".into());
    refused_with(
        learning::draft(&mia, naming).await,
        "trainings.no_methods_here",
    );
    let course = the(
        &learning::draft(&mia, drafted("fire-1", None)).await?,
        "FIRE-1",
    );
    let mut again = change(&course.id, course.version, None);
    again.method = Some("ph".into());
    refused_with(
        learning::save(&mia, again).await,
        "trainings.no_methods_here",
    );
    Ok(())
}

fn lesson(
    course: &str,
    kind: &str,
    title: &str,
    body: Option<&str>,
    file: Option<&str>,
) -> LessonSave {
    LessonSave {
        course: course.into(),
        id: None,
        title: title.into(),
        kind: kind.into(),
        body: body.map(str::to_string),
        file: file.map(str::to_string),
    }
}

async fn kept(ctx: &Ctx, name: &str, content_type: &str, bytes: &[u8]) -> Result<String> {
    let row = xlarge_platform::files::attach(
        ctx.handle(),
        ctx.files(),
        ctx.tenant(),
        ctx.actor(),
        xlarge_platform::files::NewAttachment {
            name,
            content_type,
            bytes: bytes.to_vec(),
            about: None,
            retention: xlarge_platform::files::Retention::Ordinary,
        },
    )
    .await?;
    Ok(row.id)
}

fn of_kind<'a>(rows: &'a [Lesson], kind: &str) -> &'a Lesson {
    rows.iter()
        .find(|one| one.kind == kind)
        .unwrap_or_else(|| panic!("no {kind}"))
}

#[tokio::test]
async fn lessons_keep_their_order_and_a_published_revision_freezes_them() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let course = the(
        &learning::draft(&mia, drafted("fire-1", None)).await?,
        "FIRE-1",
    );
    let pdf = kept(&mia, "notes.pdf", "application/pdf", b"%PDF-1.7\nnotes").await?;
    let video = kept(&mia, "drill.mp4", "video/mp4", b"\x00\x00\x00\x18ftypisom").await?;
    let rows = learning::save_lesson(
        &mia,
        lesson(
            &course.id,
            "text",
            "Leave",
            Some("Walk to the stairs."),
            None,
        ),
    )
    .await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].position, 1);
    learning::save_lesson(
        &mia,
        lesson(
            &course.id,
            "pdf",
            "The card",
            Some("Read this."),
            Some(&pdf),
        ),
    )
    .await?;
    learning::save_lesson(
        &mia,
        lesson(&course.id, "video", "The drill", None, Some(&video)),
    )
    .await?;
    let rows = learning::save_lesson(
        &mia,
        lesson(
            &course.id,
            "link",
            "The map",
            Some("https://example.com/map"),
            None,
        ),
    )
    .await?;
    assert_eq!(
        rows.iter()
            .map(|one| (one.position, one.kind.as_str()))
            .collect::<Vec<_>>(),
        vec![(1, "text"), (2, "pdf"), (3, "video"), (4, "link")]
    );
    let card = of_kind(&rows, "pdf").clone();
    assert_eq!(card.file.as_deref(), Some(pdf.as_str()));
    let changed = lesson(&course.id, "pdf", "The card, again", None, Some(&pdf));
    let changed = LessonSave {
        id: Some(card.id.clone()),
        ..changed
    };
    let rows = learning::save_lesson(&mia, changed).await?;
    assert_eq!(of_kind(&rows, "pdf").title, "The card, again");
    assert_eq!(of_kind(&rows, "pdf").position, 2);
    let rows = learning::remove_lesson(
        &mia,
        LessonAt {
            course: course.id.clone(),
            id: of_kind(&rows, "pdf").id.clone(),
        },
    )
    .await?;
    assert_eq!(
        rows.iter().map(|one| one.position).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert!(rows.iter().all(|one| one.kind != "pdf"));

    ask_five(&mia, &course.id).await?;
    let published = the(
        &learning::publish(&mia, at(&course.id, course.version)).await?,
        "FIRE-1",
    );
    let first = published.published.clone().expect("a published revision");
    let frozen = learning::lessons(&mia, &first).await?;
    assert_eq!(frozen.len(), 3);
    refused_with(
        direct(
            &handle,
            "UPDATE type::record('lesson', $id) SET title = 'Changed'",
            &frozen[0].id,
        )
        .await,
        "trainings.revision_frozen",
    );
    refused_with(
        direct(&handle, "DELETE type::record('lesson', $id)", &frozen[0].id).await,
        "trainings.revision_frozen",
    );
    refused_with(
        direct(
            &handle,
            "CREATE lesson SET revision = type::record('course_revision', $id), \
             position = 9, title = 'Late', kind = 'text', body = 'No'",
            &first,
        )
        .await,
        "trainings.revision_frozen",
    );
    refused_with(
        learning::save_lesson(
            &mia,
            LessonSave {
                id: Some(frozen[0].id.clone()),
                ..lesson(&course.id, "text", "After", Some("No"), None)
            },
        )
        .await,
        "trainings.revision_frozen",
    );
    let added = learning::save_lesson(
        &mia,
        lesson(
            &course.id,
            "text",
            "The next draft",
            Some("Still open."),
            None,
        ),
    )
    .await?;
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].position, 1);
    assert_eq!(learning::lessons(&mia, &first).await?.len(), 3);
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    assert_eq!(learning::lessons(&ada, &first).await?.len(), 3);
    refused_with(
        learning::lessons(&ada, &published.draft).await,
        "trainings.admin_only",
    );
    let away = the(
        &learning::archive(&mia, at(&published.id, published.version)).await?,
        "FIRE-1",
    );
    refused_with(
        learning::save_lesson(&mia, lesson(&away.id, "text", "After", Some("No"), None)).await,
        "trainings.course_archived",
    );
    Ok(())
}

#[tokio::test]
async fn a_lesson_refuses_a_bad_kind_a_bad_link_and_anyone_but_an_admin() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let course = the(
        &learning::draft(&mia, drafted("fire-1", None)).await?,
        "FIRE-1",
    );
    let pdf = kept(&mia, "notes.pdf", "application/pdf", b"%PDF-1.7\nnotes").await?;
    let page = kept(
        &mia,
        "page.html",
        "text/html",
        b"<!DOCTYPE html><script>alert(1)</script>",
    )
    .await?;
    for (email, role) in [
        ("ada@example.com", Role::Staff),
        ("oli@example.com", Role::Operator),
    ] {
        let person = signed_in(&db, &handle, "acme", email, role).await?;
        refused_with(
            learning::save_lesson(
                &person,
                lesson(&course.id, "text", "No", Some("Words."), None),
            )
            .await,
            "trainings.admin_only",
        );
        refused_with(
            learning::remove_lesson(
                &person,
                LessonAt {
                    course: course.id.clone(),
                    id: "missing".into(),
                },
            )
            .await,
            "trainings.admin_only",
        );
    }
    refused_with(
        learning::save_lesson(&mia, lesson(&course.id, "slide", "No", None, None)).await,
        "trainings.bad_lesson_kind",
    );
    refused_with(
        learning::save_lesson(&mia, lesson(&course.id, "text", "No", None, None)).await,
        "trainings.lesson_needs_words",
    );
    refused_with(
        learning::save_lesson(
            &mia,
            lesson(&course.id, "text", "No", Some("Words."), Some(&pdf)),
        )
        .await,
        "trainings.file_is_not_that_kind",
    );
    refused_with(
        learning::save_lesson(&mia, lesson(&course.id, "video", "No", None, Some(&pdf))).await,
        "trainings.file_is_not_that_kind",
    );
    refused_with(
        learning::save_lesson(&mia, lesson(&course.id, "video", "No", None, Some(&page))).await,
        "trainings.file_is_not_that_kind",
    );
    refused_with(
        learning::save_lesson(&mia, lesson(&course.id, "pdf", "No", None, None)).await,
        "trainings.lesson_needs_file",
    );
    refused_with(
        learning::save_lesson(
            &mia,
            lesson(&course.id, "pdf", "No", None, Some("attachment:missing")),
        )
        .await,
        "trainings.no_such_file",
    );
    refused_with(
        learning::save_lesson(&mia, lesson(&course.id, "link", "No", None, None)).await,
        "trainings.lesson_needs_link",
    );
    for bad in [
        "javascript:alert(1)",
        "data:text/html,hi",
        "file:///etc/passwd",
        "https://",
        "https://user:pass@example.com/map",
        "https://example.com/a b",
    ] {
        refused_with(
            learning::save_lesson(&mia, lesson(&course.id, "link", "No", Some(bad), None)).await,
            "trainings.link_refused",
        );
    }
    handle
        .conn()
        .query("UPDATE type::record('attachment', $id) SET removed_at = time::now()")
        .bind(("id", pdf.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    refused_with(
        learning::save_lesson(&mia, lesson(&course.id, "pdf", "No", None, Some(&pdf))).await,
        "trainings.no_such_file",
    );
    Ok(())
}

fn question(course: &str, prompt: &str) -> QuestionSave {
    QuestionSave {
        course: course.into(),
        id: None,
        prompt: prompt.into(),
        choices: "Yes\nNo".into(),
        correct: 0,
    }
}

fn hand_in(course: &str, answers: Vec<i64>) -> Finish {
    Finish {
        course: course.into(),
        answers,
    }
}

async fn competence_ids(handle: &Handle) -> Result<Vec<String>> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM competence_record")
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// Four of five is 80, which is the mark, so the course is passed and one
/// record is written. A second pass keeps its attempt and writes no second
/// record. A course with no method writes no competence row.
#[tokio::test]
async fn a_published_course_passes_at_the_mark_and_writes_one_record() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let training = courses::create_training(
        &mia,
        NewTraining {
            code: "FIRE".into(),
            title: "Fire safety training".into(),
            kind: "internal".into(),
            hours: None,
            validity_months: Some(12),
        },
    )
    .await?
    .into_iter()
    .find(|one| one.code == "FIRE")
    .expect("the training");
    let course = the(
        &learning::draft(
            &mia,
            NewCourse {
                training: Some(training.id.clone()),
                ..drafted("fire-1", Some(80))
            },
        )
        .await?,
        "FIRE-1",
    );
    for n in 1..=4 {
        learning::save_question(&mia, question(&course.id, &format!("Q{n}"))).await?;
    }
    refused_with(
        learning::publish(&mia, at(&course.id, course.version)).await,
        "trainings.quiz_size",
    );
    refused_with(
        direct(
            &handle,
            "UPDATE type::record('course_revision', $id) SET published_at = time::now()",
            &course.draft,
        )
        .await,
        "trainings.quiz_size",
    );
    let questions = learning::save_question(&mia, question(&course.id, "Q5")).await?;
    assert_eq!(questions.len(), 5);
    assert!(questions.iter().all(|one| one.correct == 0));
    let published = the(
        &learning::publish(&mia, at(&course.id, course.version)).await?,
        "FIRE-1",
    );
    let revision = published.published.clone().expect("published");
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    refused_with(
        learning::start(
            &ada,
            AttemptStart {
                course: course.id.clone(),
            },
        )
        .await,
        "trainings.no_staff_card",
    );
    card_for(&handle, &mia, &ada, "Ada").await?;
    let started = learning::start(
        &ada,
        AttemptStart {
            course: course.id.clone(),
        },
    )
    .await?;
    let again = learning::start(
        &ada,
        AttemptStart {
            course: course.id.clone(),
        },
    )
    .await?;
    assert_eq!(started.id, again.id);
    let passed = learning::finish(&ada, hand_in(&course.id, vec![0, 0, 0, 0, 1])).await?;
    assert_eq!(passed.score, Some(80));
    assert_eq!(passed.passed, Some(true));
    assert_eq!(passed.id, started.id);
    let kept = courses::records(&ada, RecordFilter::default()).await?;
    assert_eq!(kept.rows.len(), 1);
    let row = &kept.rows[0].row;
    let today = ada.today().date;
    let expires = today
        .checked_add_months(Months::new(12))
        .expect("a year on");
    assert_eq!(row.training.as_deref(), Some(training.id.as_str()));
    assert_eq!(row.course_revision.as_deref(), Some(revision.as_str()));
    assert_eq!(row.attempt.as_deref(), Some(passed.id.as_str()));
    assert_eq!(row.completed_on, today.format("%Y-%m-%d").to_string());
    let expires = expires.format("%Y-%m-%d").to_string();
    assert_eq!(row.expires_on.as_deref(), Some(expires.as_str()));
    assert!(competence_ids(&handle).await?.is_empty());
    let second = learning::start(
        &ada,
        AttemptStart {
            course: course.id.clone(),
        },
    )
    .await?;
    assert_ne!(second.id, passed.id);
    learning::finish(&ada, hand_in(&course.id, vec![0, 0, 0, 0, 1])).await?;
    let kept = courses::records(&ada, RecordFilter::default()).await?;
    assert_eq!(kept.rows.len(), 1);
    assert_eq!(
        kept.rows[0].row.attempt.as_deref(),
        Some(passed.id.as_str())
    );
    Ok(())
}

/// Three of five is 60, which is short of 80. The attempt stays, with its
/// answers, and no record is written until a retake passes.
#[tokio::test]
async fn a_failed_attempt_is_kept_and_a_retake_can_pass() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let course = the(
        &learning::draft(&mia, drafted("fire-1", Some(80))).await?,
        "FIRE-1",
    );
    ask_five(&mia, &course.id).await?;
    learning::publish(&mia, at(&course.id, course.version)).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    card_for(&handle, &mia, &ada, "Ada").await?;
    refused_with(
        learning::finish(&ada, hand_in(&course.id, vec![0, 0, 0, 1, 1])).await,
        "trainings.not_started",
    );
    learning::start(
        &ada,
        AttemptStart {
            course: course.id.clone(),
        },
    )
    .await?;
    refused_with(
        learning::finish(&ada, hand_in(&course.id, vec![0, 0, 9])).await,
        "trainings.bad_answer",
    );
    refused_with(
        learning::finish(&ada, hand_in(&course.id, vec![0, 0, 0, 0, 9])).await,
        "trainings.bad_answer",
    );
    let failed = learning::finish(&ada, hand_in(&course.id, vec![0, 0, 0, 1, 1])).await?;
    assert_eq!(failed.score, Some(60));
    assert_eq!(failed.passed, Some(false));
    assert_eq!(failed.answers.as_deref(), Some(&[0, 0, 0, 1, 1][..]));
    assert!(
        courses::records(&ada, RecordFilter::default())
            .await?
            .rows
            .is_empty()
    );
    refused_with(
        direct(
            &handle,
            "UPDATE type::record('attempt', $id) SET score = 100",
            &failed.id,
        )
        .await,
        "trainings.attempt_finished",
    );
    refused_with(
        direct(&handle, "DELETE type::record('attempt', $id)", &failed.id).await,
        "trainings.kept",
    );
    learning::start(
        &ada,
        AttemptStart {
            course: course.id.clone(),
        },
    )
    .await?;
    let passed = learning::finish(&ada, hand_in(&course.id, vec![0, 0, 0, 0, 1])).await?;
    assert_eq!(passed.score, Some(80));
    assert_eq!(passed.passed, Some(true));
    let kept = courses::records(&ada, RecordFilter::default()).await?;
    assert_eq!(kept.rows.len(), 1);
    assert_eq!(
        kept.rows[0].row.attempt.as_deref(),
        Some(passed.id.as_str())
    );
    Ok(())
}

/// A client that names a score is refused before anything is marked. The
/// questions a learner reads carry no correct index. Four correct answers
/// are stored as 80, not as the 100 the client claimed and not as the count 4.
#[tokio::test]
async fn the_quiz_never_sends_the_answer_and_refuses_a_client_score() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let course = the(
        &learning::draft(&mia, drafted("fire-1", Some(80))).await?,
        "FIRE-1",
    );
    ask_five(&mia, &course.id).await?;
    learning::publish(&mia, at(&course.id, course.version)).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    card_for(&handle, &mia, &ada, "Ada").await?;
    let questions = learning::open_questions(&ada).await?;
    assert_eq!(questions.len(), 5);
    let shown = serde_json::to_value(&questions).expect("questions");
    assert!(
        shown
            .as_array()
            .expect("a list")
            .iter()
            .all(|row| row.get("correct").is_none())
    );
    refused_with(
        xlarge_platform::wire::read::<Finish>(serde_json::json!({
            "course": course.id,
            "answers": [0, 0, 0, 0, 1],
            "score": 100,
        })),
        "action.bad_input",
    );
    learning::start(
        &ada,
        AttemptStart {
            course: course.id.clone(),
        },
    )
    .await?;
    let stored = learning::finish(&ada, hand_in(&course.id, vec![0, 0, 0, 0, 1])).await?;
    assert_eq!(stored.score, Some(80));
    Ok(())
}

/// Staff and an operator can read trainings, and still cannot read somebody
/// else's score. A manager holds admin, and can.
#[tokio::test]
async fn staff_and_an_operator_cannot_read_somebody_elses_score() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let course = the(
        &learning::draft(&mia, drafted("fire-1", Some(80))).await?,
        "FIRE-1",
    );
    ask_five(&mia, &course.id).await?;
    learning::publish(&mia, at(&course.id, course.version)).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    card_for(&handle, &mia, &ada, "Ada").await?;
    learning::start(
        &ada,
        AttemptStart {
            course: course.id.clone(),
        },
    )
    .await?;
    let paper = learning::finish(&ada, hand_in(&course.id, vec![0, 0, 0, 0, 1])).await?;
    let ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Staff).await?;
    card_for(&handle, &mia, &ben, "Ben").await?;
    let oli = signed_in(&db, &handle, "acme", "oli@example.com", Role::Operator).await?;
    card_for(&handle, &mia, &oli, "Oli").await?;
    for person in [&ben, &oli] {
        refused_with(
            learning::attempt(
                person,
                AttemptAt {
                    id: paper.id.clone(),
                },
            )
            .await,
            "trainings.not_your_score",
        );
        let seen = learning::offered(person).await?;
        assert!(seen.iter().all(|one| one.score.is_none()));
    }
    let ada_sees = learning::offered(&ada).await?;
    assert_eq!(ada_sees[0].score, Some(80));
    let read = learning::attempt(&mia, AttemptAt { id: paper.id }).await?;
    assert_eq!(read.score, Some(80));
    let own = learning::attempt(&ada, AttemptAt { id: read.id }).await?;
    assert_eq!(own.score, Some(80));
    Ok(())
}

/// A published revision refuses a changed lesson or question and a delete.
/// A completion still names the revision it passed, after the next draft
/// has moved on.
#[tokio::test]
async fn a_published_revision_is_frozen_and_a_completion_keeps_its_revision() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let course = the(
        &learning::draft(&mia, drafted("fire-1", Some(80))).await?,
        "FIRE-1",
    );
    learning::save_lesson(
        &mia,
        lesson(&course.id, "text", "The way out", Some("Walk."), None),
    )
    .await?;
    let questions = ask_five(&mia, &course.id).await?;
    let published = the(
        &learning::publish(&mia, at(&course.id, course.version)).await?,
        "FIRE-1",
    );
    let revision = published.published.clone().expect("published");
    let frozen = &questions[0];
    refused_with(
        direct(
            &handle,
            "UPDATE type::record('question', $id) SET prompt = 'Changed'",
            &frozen.id,
        )
        .await,
        "trainings.revision_frozen",
    );
    refused_with(
        direct(&handle, "DELETE type::record('question', $id)", &frozen.id).await,
        "trainings.revision_frozen",
    );
    let lessons = learning::lessons(&mia, &revision).await?;
    refused_with(
        direct(
            &handle,
            "UPDATE type::record('lesson', $id) SET title = 'Changed'",
            &lessons[0].id,
        )
        .await,
        "trainings.revision_frozen",
    );
    refused_with(
        direct(
            &handle,
            "DELETE type::record('lesson', $id)",
            &lessons[0].id,
        )
        .await,
        "trainings.revision_frozen",
    );
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    card_for(&handle, &mia, &ada, "Ada").await?;
    learning::start(
        &ada,
        AttemptStart {
            course: course.id.clone(),
        },
    )
    .await?;
    learning::finish(&ada, hand_in(&course.id, vec![0, 0, 0, 0, 1])).await?;
    learning::save_question(&mia, question(&course.id, "The next draft")).await?;
    let kept = courses::records(&ada, RecordFilter::default()).await?;
    assert_eq!(kept.rows.len(), 1);
    assert_eq!(
        kept.rows[0].row.course_revision.as_deref(),
        Some(revision.as_str())
    );
    refused_with(
        learning::remove_question(
            &mia,
            QuestionAt {
                course: course.id,
                id: frozen.id.clone(),
            },
        )
        .await,
        "trainings.revision_frozen",
    );
    Ok(())
}

async fn attempts(handle: &Handle) -> Result<i64> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM course_attempt")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(i64::try_from(rows.len()).unwrap_or(i64::MAX))
}

/// A published course's questions can be read by code, without the correct
/// index and without writing an attempt. A draft has none (spec 190).
#[tokio::test]
async fn a_published_quiz_is_read_without_the_correct_index_and_writes_nothing() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "sheet").await?;
    let mia = signed_in(&db, &handle, "sheet", "mia@example.com", Role::Manager).await?;
    let course = the(
        &learning::draft(&mia, drafted("safety", Some(80))).await?,
        "SAFETY",
    );
    for n in 1..=5 {
        learning::save_question(&mia, question(&course.id, &format!("Q{n}"))).await?;
    }
    assert!(
        xlarge_module_trainings::published::questions(&handle, "SAFETY")
            .await?
            .is_none()
    );
    learning::publish(&mia, at(&course.id, course.version)).await?;
    let before = attempts(&handle).await?;
    let sheet = xlarge_module_trainings::published::questions(&handle, "safety")
        .await?
        .expect("the published quiz");
    assert_eq!(sheet.len(), 5);
    assert_eq!(sheet[0].prompt, "Q1");
    assert_eq!(sheet[0].choices, ["Yes", "No"]);
    assert_eq!(attempts(&handle).await?, before);
    assert!(
        xlarge_module_trainings::published::questions(&handle, "NOPE")
            .await?
            .is_none()
    );
    Ok(())
}

async fn managed_card(
    handle: &Handle,
    name: &str,
    manager: Option<&str>,
    of: Option<&Ctx>,
) -> Result<String> {
    let made = xlarge_module_employees::actions::create(
        handle,
        "system",
        NewEmployee {
            name: name.into(),
            phone: None,
            position: None,
            department: None,
            manager: manager.map(str::to_string),
            hired_at: Some("2020-01-01".into()),
        },
    )
    .await?;
    if let Some(person) = of {
        xlarge_module_employees::actions::link_user(
            handle,
            Linking {
                id: made.id.clone(),
                version: made.version,
                user: Some(Some(person.actor().to_string())),
            },
        )
        .await?;
    }
    Ok(made.id)
}

async fn told(handle: &Handle, user: &str) -> Result<Vec<String>> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE code FROM notification WHERE user = $user ORDER BY code")
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let codes: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(codes)
}

fn account(email: &str, role: Role) -> NewUser {
    NewUser {
        email: email.into(),
        name: email.into(),
        role,
        password: Some("a long enough password".into()),
    }
}

/// An assignment to operator enrols every active operator with a staff card,
/// once. A second save adds nobody twice. The day after the due day, with
/// no pass, it is overdue and rings that person and their manager once.
#[tokio::test]
async fn an_assignment_reaches_a_role_once_and_is_overdue_the_next_day() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let dan = signed_in(&db, &handle, "acme", "dan@example.com", Role::Operator).await?;
    let cem = signed_in(&db, &handle, "acme", "cem@example.com", Role::Staff).await?;
    identity::create_user(&handle, account("bob@example.com", Role::Operator)).await?;
    identity::create_user(&handle, account("eve@example.com", Role::Operator)).await?;
    identity::set_state(&handle, "eve@example.com", UserState::Disabled).await?;
    let boss = managed_card(&handle, "Mia Manager", None, Some(&mia)).await?;
    let ada_card = managed_card(&handle, "Ada Lovelace", Some(&boss), Some(&ada)).await?;
    let dan_card = managed_card(&handle, "Dan Kahn", Some(&boss), Some(&dan)).await?;
    let cem_card = managed_card(&handle, "Cem Kaya", None, Some(&cem)).await?;
    let course = the(
        &learning::draft(&mia, drafted("ops-1", Some(80))).await?,
        "OPS-1",
    );
    ask_five(&mia, &course.id).await?;
    learning::publish(&mia, at(&course.id, course.version)).await?;
    let due = mia.today().date.to_string();
    let handing = Assign {
        course: course.id.clone(),
        target: "role:operator".into(),
        due_on: due.clone(),
        note: None,
    };
    refused_with(
        assign::assign(&ada, handing.clone()).await,
        "trainings.admin_only",
    );
    refused_with(
        assign::assign(&cem, handing.clone()).await,
        "trainings.admin_only",
    );
    refused_with(assign::course_results(&ada).await, "trainings.admin_only");
    refused_with(assign::course_results(&cem).await, "trainings.admin_only");
    refused_with(
        assign::assign(
            &mia,
            Assign {
                target: "role:intern".into(),
                ..handing.clone()
            },
        )
        .await,
        "trainings.assignment_target",
    );
    let first = assign::assign(&mia, handing.clone()).await?;
    assert_eq!(first.added, 2);
    assert_eq!(first.skipped, 1);
    assert_eq!(first.enrolled, 2);
    assert_eq!(first.target, "role:operator");
    let again = assign::assign(&mia, handing).await?;
    assert_eq!(again.id, first.id);
    assert_eq!(again.added, 0);
    assert_eq!(again.skipped, 1);
    assert_eq!(again.enrolled, 2);
    let results = assign::course_results(&mia).await?;
    let mut enrolled: Vec<&str> = results.iter().map(|row| row.employee.as_str()).collect();
    enrolled.sort();
    let mut want = vec![ada_card.as_str(), dan_card.as_str()];
    want.sort();
    assert_eq!(enrolled, want);
    assert!(results.iter().all(|row| !row.late && !row.passed));
    let listed = assign::assignments(&mia).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].skipped, 1);
    assert_eq!(listed[0].target, "role:operator");
    let mine = assign::my_training(&ada).await?;
    assert_eq!(mine.len(), 1);
    assert!(!mine[0].late);
    assert!(assign::my_training(&cem).await?.is_empty());

    // Due today: the seven-day bell, once, and not the overdue bell.
    xlarge_platform::notify::evaluate(&mia).await?;
    xlarge_platform::notify::evaluate(&mia).await?;
    assert_eq!(
        told(&handle, ada.actor()).await?,
        ["trainings.alert.course_due"]
    );
    assert_eq!(
        told(&handle, dan.actor()).await?,
        ["trainings.alert.course_due"]
    );
    assert_eq!(
        told(&handle, mia.actor()).await?,
        [
            "trainings.alert.course_due_theirs",
            "trainings.alert.course_due_theirs"
        ]
    );

    // Dan passes the revision published now, so the next day is not his.
    learning::start(
        &dan,
        AttemptStart {
            course: course.id.clone(),
        },
    )
    .await?;
    let passed = learning::finish(&dan, hand_in(&course.id, vec![0, 0, 0, 0, 0])).await?;
    assert_eq!(passed.passed, Some(true));
    db.advance_days(1);
    let after = assign::my_training(&ada).await?;
    assert!(after[0].late);
    assert!(!after[0].passed);
    let dan_after = assign::my_training(&dan).await?;
    assert!(!dan_after[0].late);
    assert!(dan_after[0].passed);
    assert_eq!(dan_after[0].score, Some(100));
    xlarge_platform::notify::evaluate(&mia).await?;
    xlarge_platform::notify::evaluate(&mia).await?;
    assert_eq!(
        told(&handle, ada.actor()).await?,
        [
            "trainings.alert.course_due",
            "trainings.alert.course_overdue"
        ]
    );
    assert_eq!(
        told(&handle, dan.actor()).await?,
        ["trainings.alert.course_due"]
    );
    assert_eq!(
        told(&handle, mia.actor()).await?,
        [
            "trainings.alert.course_due_theirs",
            "trainings.alert.course_due_theirs",
            "trainings.alert.course_overdue_theirs"
        ]
    );

    // One staff card, not a role. A second save adds nobody. A day far
    // enough ahead is neither due nor overdue, so the bell stays as it was.
    let later = mia
        .today()
        .date
        .checked_add_signed(chrono::TimeDelta::days(30))
        .expect("a day")
        .to_string();
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/course_results.toml"))
        .expect("valid screen");
    let field = &screen
        .components
        .iter()
        .find(|c| c.id == "assign_person")
        .expect("person picker")
        .properties;
    assert_eq!(field["input"].as_str(), Some("record"));
    let read = xlarge_module_employees::actions::definitions()
        .into_iter()
        .find(|a| Some(a.name) == field["from"].as_str())
        .expect("delivery value");
    let options = (read.handler)(mia.clone(), serde_json::json!({"query": "Cem"})).await?;
    let card = &options["rows"][0];
    assert_eq!(
        card[field["show"].as_str().expect("display field")],
        "Cem Kaya"
    );
    let save = xlarge_module_trainings::actions::definitions()
        .into_iter()
        .find(|a| a.name == "trainings.assign")
        .expect("registered action");
    let mut form = serde_json::json!({
        "course": course.id, "dueOn": later,
        (field["field"].as_str().expect("input name")): card[field["value"].as_str().expect("stored field")]
    });
    form["target"] = "role:operator".into();
    assert_eq!(
        (save.handler)(mia.clone(), form.clone())
            .await
            .unwrap_err()
            .code,
        "trainings.assignment_target"
    );
    form["target"] = "".into();
    let personal = (save.handler)(mia.clone(), form).await?;
    assert_eq!(personal["target"], format!("person:{cem_card}"));
    assert_eq!(personal["added"], 1);
    assert_eq!(personal["skipped"], 0);
    assert_eq!(personal["enrolled"], 1);
    let personal_again = assign::assign(
        &mia,
        Assign {
            course: course.id.clone(),
            target: format!("person:{cem_card}"),
            due_on: later,
            note: None,
        },
    )
    .await?;
    assert_eq!(personal_again.id, personal["id"]);
    assert_eq!(personal_again.added, 0);
    let cem_mine = assign::my_training(&cem).await?;
    assert_eq!(cem_mine.len(), 1);
    assert!(!cem_mine[0].late);
    xlarge_platform::notify::evaluate(&mia).await?;
    assert_eq!(told(&handle, cem.actor()).await?, Vec::<String>::new());
    assert_eq!(
        told(&handle, ada.actor()).await?,
        [
            "trainings.alert.course_due",
            "trainings.alert.course_overdue"
        ]
    );
    refused_with(
        direct(
            &handle,
            "DELETE type::record('course_assignment', $id)",
            &first.id,
        )
        .await,
        "trainings.kept",
    );
    refused_with(
        direct(
            &handle,
            "DELETE type::record('course_enrolment', $id)",
            &mine[0].id,
        )
        .await,
        "trainings.kept",
    );
    Ok(())
}

/// A workspace that also has a laboratory's methods, so a course can name one.
/// The laboratory left the core (spec 207 step 2.5), so the test stands in for
/// it: the table a course links to, one method in it, and the answer trainings
/// asks for by name (`lab_methods.by_id`, step 1.4). Whether a pass authorises
/// the method is the laboratory's rule, and its own tests hold it.
async fn laboratory(db: &Db, key: &str) -> Result<Handle> {
    let handle = workspace(db, key).await?;
    xlarge_platform::entitlement::grant(db, key, "lab_methods", None, None).await?;
    handle
        .conn()
        .query(
            "DEFINE TABLE OVERWRITE test_method SCHEMALESS;
             CREATE test_method:ph1 SET code = 'PH-1', name = 'Acidity';",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_platform::lookup::answer("lab_methods.by_id", method_by_id);
    Ok(handle)
}

fn method_by_id(
    handle: &Handle,
    question: serde_json::Value,
) -> xlarge_platform::readings_sink::Answer<'_, serde_json::Value> {
    Box::pin(async move {
        let id = xlarge_platform::lookup::field(&question, "id")?.to_string();
        let found: Vec<serde_json::Value> = handle
            .conn()
            .query("SELECT record::id(id) AS id, code, name FROM test_method WHERE record::id(id) = $id")
            .bind(("id", id))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        Ok(found.into_iter().next().unwrap_or_default())
    })
}

fn evidence_for(employee: &str, title: Option<&str>, assessed_on: &str) -> NewCompetence {
    NewCompetence {
        employee: employee.into(),
        method: None,
        title: title.map(str::to_string),
        assessed_on: assessed_on.into(),
        expires_on: None,
        iso: None,
        note: None,
        file: None,
        corrects: None,
    }
}

/// A passed course that names a method writes one competence row, naming the
/// method, and nothing else of the laboratory's. A second pass writes no
/// second row.
#[tokio::test]
async fn a_passed_course_that_names_a_method_writes_one_competence_record() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = laboratory(&db, "acme").await?;
    let method = "ph1";
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let course = the(
        &learning::draft(
            &mia,
            NewCourse {
                method: Some(method.to_string()),
                iso: Some("iso-iec-17025".into()),
                ..drafted("ph-1", Some(80))
            },
        )
        .await?,
        "PH-1",
    );
    ask_five(&mia, &course.id).await?;
    learning::publish(&mia, at(&course.id, course.version)).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    card_for(&handle, &mia, &ada, "Ada").await?;
    let ada_card = xlarge_module_employees::published::of_user(&handle, ada.actor())
        .await?
        .expect("Ada's card")
        .id;
    refused_with(
        competence::record(&ada, evidence_for(&ada_card, Some("Acidity"), "2026-01-15")).await,
        "trainings.write_only",
    );
    learning::start(
        &ada,
        AttemptStart {
            course: course.id.clone(),
        },
    )
    .await?;
    let passed = learning::finish(&ada, hand_in(&course.id, vec![0, 0, 0, 0, 0])).await?;
    assert_eq!(passed.passed, Some(true));
    let rows = competence::list(&mia, EvidenceFilter::default()).await?;
    assert_eq!(rows.rows.len(), 1);
    let evidence = &rows.rows[0];
    assert_eq!(evidence.employee, ada_card);
    assert_eq!(evidence.method.as_deref(), Some(method));
    assert_eq!(evidence.method_code.as_deref(), Some("PH-1"));
    assert_eq!(evidence.iso.as_deref(), Some("iso-iec-17025"));
    assert_eq!(evidence.attempt.as_deref(), Some(passed.id.as_str()));
    assert_eq!(evidence.standing, "lasting");
    learning::start(
        &ada,
        AttemptStart {
            course: course.id.clone(),
        },
    )
    .await?;
    learning::finish(&ada, hand_in(&course.id, vec![0, 0, 0, 0, 0])).await?;
    let rows = competence::list(&ada, EvidenceFilter::default()).await?;
    assert_eq!(rows.rows.len(), 1);
    assert_eq!(competence_ids(&handle).await?.len(), 1);
    let on_card = courses::of_card(&mia, &ada_card).await?;
    assert_eq!(on_card.competence.len(), 1);
    assert_eq!(on_card.competence[0].id, evidence.id);
    Ok(())
}

/// A free title with an expiry in the past stands as expired. Correcting it
/// writes a new row and leaves the old one, once. Staff may not record it.
#[tokio::test]
async fn an_expired_competence_record_stands_as_expired() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    card_for(&handle, &mia, &ada, "Ada").await?;
    let ada_card = xlarge_module_employees::published::of_user(&handle, ada.actor())
        .await?
        .expect("Ada's card")
        .id;
    refused_with(
        competence::record(
            &ada,
            evidence_for(&ada_card, Some("Forklift"), "2020-01-15"),
        )
        .await,
        "trainings.write_only",
    );
    refused_with(
        competence::record(&mia, evidence_for(&ada_card, None, "2020-01-15")).await,
        "trainings.competence_names_what",
    );
    refused_with(
        competence::record(
            &mia,
            NewCompetence {
                method: Some("test_method:missing".into()),
                title: Some("Both".into()),
                ..evidence_for(&ada_card, None, "2020-01-15")
            },
        )
        .await,
        "trainings.competence_names_what",
    );
    refused_with(
        competence::record(
            &mia,
            NewCompetence {
                iso: Some("iso-9001".into()),
                ..evidence_for(&ada_card, Some("Forklift"), "2020-01-15")
            },
        )
        .await,
        "trainings.no_such_iso",
    );
    refused_with(
        competence::record(
            &mia,
            NewCompetence {
                method: Some("test_method:missing".into()),
                ..evidence_for(&ada_card, None, "2020-01-15")
            },
        )
        .await,
        "trainings.no_methods_here",
    );
    let recorded = competence::record(
        &mia,
        NewCompetence {
            expires_on: Some("2020-06-01".into()),
            iso: Some("iso-15189".into()),
            ..evidence_for(&ada_card, Some("Forklift"), "2020-01-15")
        },
    )
    .await?;
    assert_eq!(recorded.standing, "expired");
    assert_eq!(recorded.iso.as_deref(), Some("iso-15189"));
    assert!(recorded.method.is_none());
    let expired = competence::list(
        &mia,
        EvidenceFilter {
            standing: Some("expired".into()),
            ..EvidenceFilter::default()
        },
    )
    .await?;
    assert_eq!(expired.rows.len(), 1);
    let corrected = competence::record(
        &mia,
        NewCompetence {
            corrects: Some(recorded.id.clone()),
            expires_on: Some("2027-06-01".into()),
            ..evidence_for(&ada_card, Some("Forklift"), "2020-01-15")
        },
    )
    .await?;
    assert_eq!(corrected.corrects.as_deref(), Some(recorded.id.as_str()));
    assert_eq!(corrected.standing, "valid");
    let standing = competence::list(&mia, EvidenceFilter::default()).await?;
    assert_eq!(standing.rows.len(), 1);
    assert_eq!(standing.rows[0].id, corrected.id);
    assert_eq!(competence_ids(&handle).await?.len(), 2);
    refused_with(
        competence::record(
            &mia,
            NewCompetence {
                corrects: Some(recorded.id.clone()),
                ..evidence_for(&ada_card, Some("Forklift again"), "2020-01-15")
            },
        )
        .await,
        "trainings.replaced_already",
    );
    refused_with(
        direct(
            &handle,
            "DELETE type::record('competence_record', $id)",
            &recorded.id,
        )
        .await,
        "trainings.kept",
    );
    let on_card = courses::of_card(&ada, &ada_card).await?;
    assert_eq!(on_card.competence.len(), 1);
    assert_eq!(on_card.competence[0].standing, "valid");
    Ok(())
}
