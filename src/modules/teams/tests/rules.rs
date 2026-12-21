//! Every rule this module promises (spec 111), with a test that tries to
//! break it.

use xlarge_module_teams::model::{Membership, NewTeam, TeamChange};
use xlarge_module_teams::{published, teams};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role, UserState};
use xlarge_platform::page::Page;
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
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_teams::migrate(&handle).await?;
    Ok(handle)
}

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.split('@').next().unwrap_or(email).into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

async fn someone(handle: &Handle, email: &str) -> Result<()> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.split('@').next().unwrap_or(email).into(),
            role: Role::Operator,
            password: None,
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_team_has_a_lead_and_members_once_each_counted_and_named_when_read() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com").await?;
    for email in ["ada@example.com", "ben@example.com", "cem@example.com"] {
        someone(&handle, email).await?;
    }
    let team = teams::create(
        &manager,
        NewTeam {
            name: "Night shift".into(),
            lead: Some("mia@example.com".into()),
            members: vec!["ada@example.com".into(), "ben@example.com".into()],
        },
    )
    .await?;
    assert_eq!(team.count, 2);
    assert_eq!(
        team.lead.as_ref().map(|lead| lead.email.as_str()),
        Some("mia@example.com")
    );
    let taken = teams::create(
        &manager,
        NewTeam {
            name: "  night SHIFT ".into(),
            lead: None,
            members: vec![],
        },
    )
    .await
    .expect_err("one of a name");
    assert_eq!(taken.code, "teams.name_taken");
    let add = |person: &str| Membership {
        id: team.id.clone(),
        person: person.into(),
    };
    let team = teams::add_member(&manager, add("cem@example.com")).await?;
    assert_eq!(team.count, 3);
    let again = teams::add_member(&manager, add("cem@example.com"))
        .await
        .expect_err("once");
    assert_eq!(again.code, "teams.already_member");
    // The database says the same of a write that went round the code.
    let Err(refused) = handle
        .guarded(format!(
            "UPDATE team:`{}` SET members = array::append(members, members[0]), version += 1",
            team.id
        ))
        .run()
        .await
    else {
        panic!("a member twice");
    };
    assert!(refused.code.starts_with("db."), "{}", refused.code);
    // A name changed on the account is the name the team shows: never copied.
    handle
        .conn()
        .query("UPDATE app_user SET name = 'Ada Lovelace' WHERE email = 'ada@example.com'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let read = teams::team(&handle, &team.id).await?;
    assert!(
        read.members
            .iter()
            .any(|member| member.name.as_deref() == Some("Ada Lovelace"))
    );
    // Who an event for the team is for: its members and its lead.
    let members = published::members_of(&handle, &team.id).await?;
    assert_eq!(members.len(), 4);
    Ok(())
}

#[tokio::test]
async fn taking_someone_off_says_whether_they_were_on_it() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com").await?;
    someone(&handle, "ada@example.com").await?;
    someone(&handle, "ben@example.com").await?;
    let team = teams::create(
        &manager,
        NewTeam {
            name: "Lab".into(),
            lead: None,
            members: vec!["ada@example.com".into()],
        },
    )
    .await?;
    let off = |person: &str| Membership {
        id: team.id.clone(),
        person: person.into(),
    };
    let first = teams::remove_member(&manager, off("ada@example.com")).await?;
    assert!(first.removed);
    assert_eq!(first.team.count, 0);
    let again = teams::remove_member(&manager, off("ada@example.com")).await?;
    assert!(!again.removed, "a second time is harmless and says so");
    assert_eq!(
        again.team.version, first.team.version,
        "and changes nothing"
    );
    let never = teams::remove_member(&manager, off("ben@example.com")).await?;
    assert!(!never.removed);
    let changed = teams::update(
        &manager,
        TeamChange {
            id: team.id.clone(),
            version: never.team.version,
            name: None,
            lead: Some(Some("ben@example.com".into())),
            active: Some(false),
        },
    )
    .await?;
    assert_eq!(changed.lead_email.as_deref(), Some("ben@example.com"));
    assert!(!changed.active);
    Ok(())
}

/// Renaming onto a name another team already has is the same refusal as
/// creating one, and it happens before the row moves.
#[tokio::test]
async fn renaming_onto_a_taken_name_says_name_taken() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com").await?;
    teams::create(
        &manager,
        NewTeam {
            name: "Night shift".into(),
            lead: None,
            members: vec![],
        },
    )
    .await?;
    let lab = teams::create(
        &manager,
        NewTeam {
            name: "Lab".into(),
            lead: None,
            members: vec![],
        },
    )
    .await?;
    let taken = teams::update(
        &manager,
        TeamChange {
            id: lab.id.clone(),
            version: lab.version,
            name: Some("  night SHIFT ".into()),
            lead: None,
            active: None,
        },
    )
    .await
    .expect_err("one of a name");
    assert_eq!(taken.code, "teams.name_taken");
    assert_eq!(taken.field.as_deref(), Some("name"));
    let still = teams::team(&handle, &lab.id).await?;
    assert_eq!(still.name, "Lab");
    assert_eq!(still.version, lab.version);
    // This team's own name, in another case, is not taken by someone else.
    let same = teams::update(
        &manager,
        TeamChange {
            id: lab.id,
            version: lab.version,
            name: Some("  lab ".into()),
            lead: None,
            active: None,
        },
    )
    .await?;
    assert_eq!(same.name, "lab");
    Ok(())
}

/// A disabled account may not sign in, so it cannot lead or join a team.
#[tokio::test]
async fn a_disabled_account_cannot_lead_or_join() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com").await?;
    someone(&handle, "ada@example.com").await?;
    identity::set_state(&handle, "ada@example.com", UserState::Disabled).await?;
    let lead = teams::create(
        &manager,
        NewTeam {
            name: "Night shift".into(),
            lead: Some("ada@example.com".into()),
            members: vec![],
        },
    )
    .await
    .expect_err("a disabled account does not lead");
    assert_eq!(lead.code, "teams.no_such_person");
    let joined = teams::create(
        &manager,
        NewTeam {
            name: "Night shift".into(),
            lead: None,
            members: vec!["ada@example.com".into()],
        },
    )
    .await
    .expect_err("a disabled account is not a member");
    assert_eq!(joined.code, "teams.no_such_person");
    let open = teams::create(
        &manager,
        NewTeam {
            name: "Lab".into(),
            lead: None,
            members: vec![],
        },
    )
    .await?;
    let added = teams::add_member(
        &manager,
        Membership {
            id: open.id.clone(),
            person: "ada@example.com".into(),
        },
    )
    .await
    .expect_err("still disabled");
    assert_eq!(added.code, "teams.no_such_person");
    let changed = teams::update(
        &manager,
        TeamChange {
            id: open.id,
            version: open.version,
            name: None,
            lead: Some(Some("ada@example.com".into())),
            active: None,
        },
    )
    .await
    .expect_err("a disabled account is not a lead either");
    assert_eq!(changed.code, "teams.no_such_person");
    Ok(())
}

/// The two-hundredth person is the last. The next one is a teams refusal,
/// before the database's own cap.
#[tokio::test]
async fn the_two_hundred_and_first_member_is_refused() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com").await?;
    for n in 0..200 {
        someone(&handle, &format!("m{n}@example.com")).await?;
    }
    let team = teams::create(
        &manager,
        NewTeam {
            name: "Night shift".into(),
            lead: None,
            members: vec![],
        },
    )
    .await?;
    handle
        .guarded(
            "UPDATE type::record('team', $id) SET
                 members = (SELECT VALUE id FROM app_user WHERE role = 'operator' ORDER BY id LIMIT 200),
                 version = version + 1",
        )
        .bind("id", &team.id)
        .run()
        .await?;
    let filled = teams::team(&handle, &team.id).await?;
    assert_eq!(filled.count, 200);
    let full = teams::add_member(
        &manager,
        Membership {
            id: team.id.clone(),
            person: "mia@example.com".into(),
        },
    )
    .await
    .expect_err("two hundred is the cap");
    assert_eq!(full.code, "teams.full");
    assert_eq!(full.field.as_deref(), Some("person"));
    let still = teams::team(&handle, &team.id).await?;
    assert_eq!(still.count, 200);
    assert_eq!(still.version, filled.version);
    Ok(())
}

// invariant 984
// invariant 1018
#[tokio::test]
async fn another_workspace_lists_and_finds_none_of_these_teams() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com").await?;
    let team = teams::create(
        &manager,
        NewTeam {
            name: "Night shift".into(),
            lead: None,
            members: vec![],
        },
    )
    .await?;
    let elsewhere = workspace(&db, "globex").await?;
    let searched = Page {
        query: Some("night".into()),
        ..Page::default()
    };
    assert!(
        teams::list(&elsewhere, searched.clone())
            .await?
            .rows
            .is_empty()
    );
    assert_eq!(teams::list(&handle, searched).await?.rows.len(), 1);
    assert!(teams::team(&elsewhere, &team.id).await.is_err());
    Ok(())
}

// turkish-on-purpose: the dotted capital and the dotless small i are the
// two letters the search folds together and the stored key used not to.
/// `ISIK` and `ısık` are one team, on create and on a rename, and a search
/// for either finds it.
#[tokio::test]
async fn a_dotless_i_is_the_same_team_as_its_capital() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com").await?;
    let made = teams::create(
        &manager,
        NewTeam {
            name: "ISIK".into(),
            lead: None,
            members: vec![],
        },
    )
    .await?;
    let taken = teams::create(
        &manager,
        NewTeam {
            name: "ısık".into(),
            lead: None,
            members: vec![],
        },
    )
    .await
    .expect_err("one name, whatever the i");
    assert_eq!(taken.code, "teams.name_taken");
    assert_eq!(taken.field.as_deref(), Some("name"));
    let found = teams::list(
        &handle,
        Page {
            query: Some("ısık".into()),
            ..Page::default()
        },
    )
    .await?;
    assert_eq!(found.rows.len(), 1);
    assert_eq!(found.rows[0].id, made.id);
    let lab = teams::create(
        &manager,
        NewTeam {
            name: "Lab".into(),
            lead: None,
            members: vec![],
        },
    )
    .await?;
    let renamed = teams::update(
        &manager,
        TeamChange {
            id: lab.id.clone(),
            version: lab.version,
            name: Some("  ısık ".into()),
            lead: None,
            active: None,
        },
    )
    .await
    .expect_err("a rename folds the same way");
    assert_eq!(renamed.code, "teams.name_taken");
    assert_eq!(renamed.field.as_deref(), Some("name"));
    let still = teams::team(&handle, &lab.id).await?;
    assert_eq!(still.name, "Lab");
    assert_eq!(still.version, lab.version);
    Ok(())
}

// turkish-on-purpose: the row this test writes is the letter the old fold
// kept and the new one does not.
/// A team written before the name was folded keeps its name, and afterwards
/// the capital of that name is refused.
#[tokio::test]
async fn an_old_name_key_is_refolded_and_the_team_stays() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    let old = xlarge_module_teams::SCHEMA.replace(
        "VALUE fn::fold_key(name);",
        "VALUE string::lowercase(string::trim(name));",
    );
    assert_ne!(
        old,
        xlarge_module_teams::SCHEMA,
        "the file still folds the old way"
    );
    let marker = format!("\n{}\n", xlarge_platform::schema::RECOMPUTE_MARKER);
    let old = old.split(&marker).next().expect("the definitions");
    assert!(
        old.contains("DEFINE TABLE"),
        "the old file kept its definitions"
    );
    assert!(xlarge_platform::schema::apply(&handle, "teams", 1, old).await?);
    handle
        .conn()
        .query("CREATE team:one SET name = 'ısık'")
        .await?
        .check()?;
    assert!(
        xlarge_module_teams::migrate(&handle).await?,
        "the new file is applied"
    );
    let still = teams::team(&handle, "one").await?;
    assert_eq!(still.name, "ısık");
    assert_eq!(still.version, 2, "the recompute moved the version once");
    let manager = signed_in(&db, &handle, "acme", "mia@example.com").await?;
    let taken = teams::create(
        &manager,
        NewTeam {
            name: "ISIK".into(),
            lead: None,
            members: vec![],
        },
    )
    .await
    .expect_err("the stored key was brought forward");
    assert_eq!(taken.code, "teams.name_taken");
    assert_eq!(taken.field.as_deref(), Some("name"));
    Ok(())
}
