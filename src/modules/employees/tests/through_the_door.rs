//! The rules that only exist at the door: who may call what, what the audit
//! chain keeps of a card, and what the directory shows to somebody who is not
//! a manager.
//!
//! These go through the registry with real sessions, because what is under
//! test is the path a caller takes, not the function at the end of it.

use serde_json::{Value, json};
use xlarge_platform::audit;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role, UserState};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

struct World {
    db: Db,
    handle: Handle,
    registry: Registry,
}

impl World {
    async fn new() -> Result<Self> {
        let db = Db::in_memory().await?;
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
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        identity::migrate(&handle).await?;
        xlarge_module_departments::migrate(&handle).await?;
        xlarge_module_employees::migrate(&handle).await?;
        xlarge_module_employees::seed(&handle).await?;
        for module in ["departments", "employees"] {
            xlarge_platform::entitlement::grant(
                &db,
                "acme",
                module,
                Some("for a test".into()),
                None,
            )
            .await?;
        }
        // The owner first: the schema never leaves a workspace without one.
        for (email, role) in [
            ("owner@acme.test", Role::Owner),
            ("manager@acme.test", Role::Manager),
            ("operator@acme.test", Role::Operator),
            ("staff@acme.test", Role::Staff),
        ] {
            identity::create_user(
                &handle,
                NewUser {
                    email: email.into(),
                    name: format!("{role:?}"),
                    role,
                    password: Some("a long enough password".into()),
                },
            )
            .await?;
        }
        let mut registry = Registry::new();
        registry.add(xlarge_module_employees::actions::definitions())?;
        registry.add(xlarge_module_departments::actions::definitions())?;
        Ok(Self {
            db,
            handle,
            registry,
        })
    }

    async fn as_(&self, who: &str) -> Result<Ctx> {
        let grant = identity::sign_in(
            &self.handle,
            &format!("{who}@acme.test"),
            "a long enough password",
        )
        .await?;
        Ctx::open(&self.db, &Store::in_memory(), "acme", &grant.token).await
    }

    async fn call(&self, ctx: &Ctx, action: &str, input: Value) -> Result<Value> {
        self.registry.call(ctx, action, input).await
    }

    async fn account(&self, who: &str) -> Result<String> {
        Ok(
            identity::get_user(&self.handle, &format!("{who}@acme.test"))
                .await?
                .id,
        )
    }

    async fn chain(&self) -> Result<String> {
        let entries = audit::all(&self.handle).await?;
        Ok(entries
            .iter()
            .map(|e| {
                format!(
                    "{} input={} before={} after={}",
                    e.action,
                    e.input.clone().unwrap_or(Value::Null),
                    e.before.clone().unwrap_or(Value::Null),
                    e.after.clone().unwrap_or(Value::Null)
                )
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }

    async fn entries(&self, action: &str) -> Result<Vec<audit::Entry>> {
        Ok(audit::all(&self.handle)
            .await?
            .into_iter()
            .filter(|e| e.action == action)
            .collect())
    }
}

fn version(card: &Value) -> i64 {
    card["version"].as_i64().expect("a version")
}

fn id(card: &Value) -> String {
    card["id"].as_str().expect("an id").to_string()
}

#[tokio::test]
async fn a_personal_field_reaches_the_audit_chain_as_changed_never_as_its_value() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let first = "0212 111 11 11";
    let second = "0212 222 22 22";

    let card = world
        .call(
            &owner,
            "employees.create",
            json!({"name": "Ayla", "phone": first, "hiredAt": "2024-01-02"}),
        )
        .await?;
    let card = world
        .call(
            &owner,
            "employees.update",
            json!({"id": id(&card), "version": version(&card), "phone": first, "name": "Ayla D"}),
        )
        .await?;
    let card = world
        .call(
            &owner,
            "employees.update",
            json!({"id": id(&card), "version": version(&card), "phone": second}),
        )
        .await?;
    world
        .call(
            &owner,
            "employees.leave",
            json!({"id": id(&card), "version": version(&card), "leftAt": "2026-01-31"}),
        )
        .await?;

    let chain = world.chain().await?;
    for number in [first, second, "0212", "111 11", "222 22"] {
        assert!(
            !chain.contains(number),
            "the chain holds {number}:\n{chain}"
        );
    }

    // What it does say, write by write.
    let created = &world.entries("employees.create").await?[0];
    assert_eq!(created.input.as_ref().unwrap()["phone"], "[personal]");
    assert_eq!(created.after.as_ref().unwrap()["phone"], "[personal]");
    let updates = world.entries("employees.update").await?;
    assert_eq!(
        updates[0].after.as_ref().unwrap()["phone"],
        "[personal: unchanged]"
    );
    assert_eq!(updates[0].before.as_ref().unwrap()["phone"], "[personal]");
    assert_eq!(
        updates[1].after.as_ref().unwrap()["phone"],
        "[personal: changed]"
    );
    let left = &world.entries("employees.leave").await?[0];
    assert_eq!(left.before.as_ref().unwrap()["phone"], "[personal]");
    assert_eq!(
        left.after.as_ref().unwrap()["phone"],
        Value::Null,
        "cleared, and the chain says so"
    );

    // The chain is still whole.
    let verdict = audit::verify(&world.handle).await?;
    assert!(verdict.is_whole(), "{verdict:?}");
    Ok(())
}

#[tokio::test]
async fn a_payload_in_the_previous_system_s_shape_is_refused_and_leaves_nothing_in_the_chain()
-> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let err = world
        .call(
            &owner,
            "employees.create",
            json!({"name": "Ayla", "bloodGroup": "0 Rh+", "birthDate": "1990-04-01",
                   "emergencyContactPhone": "0555 999 99 99"}),
        )
        .await
        .expect_err("fields this edition does not keep");
    assert_eq!(err.code, "action.bad_input");
    let chain = world.chain().await?;
    for value in ["0 Rh+", "1990-04-01", "0555 999 99 99"] {
        assert!(!chain.contains(value), "the chain holds {value}");
    }
    assert!(world.entries("employees.create").await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn leaving_clears_the_phone_and_leaves_the_account_open() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let card = world
        .call(
            &owner,
            "employees.create",
            json!({"name": "Mert", "phone": "0212 333 33 33"}),
        )
        .await?;
    let card = world
        .call(
            &owner,
            "employees.link_user",
            json!({"id": id(&card), "version": version(&card), "user": world.account("manager").await?}),
        )
        .await?;
    let gone = world
        .call(
            &owner,
            "employees.leave",
            json!({"id": id(&card), "version": version(&card), "leftAt": "2026-03-01"}),
        )
        .await?;
    assert_eq!(gone["archived"], true);
    assert_eq!(gone["leftAt"], "2026-03-01");
    assert_eq!(gone["phone"], Value::Null);
    // The answer still names the account, so whoever left can see it is open.
    assert_eq!(gone["userEmail"], "manager@acme.test");
    let account = identity::get_user(&world.handle, "manager@acme.test").await?;
    assert_eq!(
        account.state()?,
        UserState::Active,
        "leaving does not close the account"
    );
    Ok(())
}

#[tokio::test]
async fn an_employee_row_names_the_user_who_is_that_person() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    // Deliberately a name and an address that do not match: the link is a
    // fact somebody stated, not a guess from the e-mail.
    let card = world
        .call(&owner, "employees.create", json!({"name": "Zeynep Kaya"}))
        .await?;
    let operator = world.account("operator").await?;
    world
        .call(
            &owner,
            "employees.link_user",
            json!({"id": id(&card), "version": version(&card), "user": operator}),
        )
        .await?;
    let card = world
        .call(&owner, "employees.get", json!({"id": id(&card)}))
        .await?;
    assert_eq!(card["user"], operator.as_str());
    assert_eq!(card["userEmail"], "operator@acme.test");

    // A second card cannot take the same account.
    let other = world
        .call(&owner, "employees.create", json!({"name": "Somebody else"}))
        .await?;
    let err = world
        .call(
            &owner,
            "employees.link_user",
            json!({"id": id(&other), "version": version(&other), "user": operator}),
        )
        .await
        .expect_err("one account on two cards");
    assert_eq!(err.code, "employees.account_already_linked");
    assert_eq!(err.field.as_deref(), Some("user"));

    // Leaving `user` out is not unlinking: the key is required.
    let err = world
        .call(
            &owner,
            "employees.link_user",
            json!({"id": id(&card), "version": version(&card)}),
        )
        .await
        .expect_err("no account named");
    assert_eq!(err.code, "action.bad_input");
    Ok(())
}

#[tokio::test]
async fn a_user_with_no_employee_record_is_reported_as_such_rather_than_passed_over() -> Result<()>
{
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let unlinked = |listing: &Value| -> Vec<(String, bool)> {
        listing["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| {
                (
                    row["email"].as_str().unwrap_or_default().to_string(),
                    row["left"].as_bool().unwrap_or_default(),
                )
            })
            .collect()
    };

    let all = world
        .call(&owner, "employees.unlinked_accounts", json!({}))
        .await?;
    assert_eq!(
        all["rows"].as_array().map(Vec::len),
        Some(4),
        "every account, none with a card"
    );
    for row in all["rows"].as_array().expect("rows") {
        let mut keys: Vec<&str> = row
            .as_object()
            .expect("a row")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["email", "id", "label", "left", "state"],
            "nothing more about an account"
        );
    }

    // Linked to an open card: gone from the report.
    let card = world
        .call(&owner, "employees.create", json!({"name": "Staff Person"}))
        .await?;
    let card = world
        .call(
            &owner,
            "employees.link_user",
            json!({"id": id(&card), "version": version(&card), "user": world.account("staff").await?}),
        )
        .await?;
    let now = unlinked(
        &world
            .call(&owner, "employees.unlinked_accounts", json!({}))
            .await?,
    );
    assert!(!now.iter().any(|(email, _)| email == "staff@acme.test"));
    assert_eq!(now.len(), 3);

    // Left, with the account still open: back on the report, marked.
    world
        .call(
            &owner,
            "employees.leave",
            json!({"id": id(&card), "version": version(&card), "leftAt": "2026-04-01"}),
        )
        .await?;
    let now = unlinked(
        &world
            .call(&owner, "employees.unlinked_accounts", json!({}))
            .await?,
    );
    assert!(
        now.contains(&("staff@acme.test".to_string(), true)),
        "a leaver whose account is still open is reported: {now:?}"
    );

    // Closed: nobody can sign in with it, so there is nothing to act on.
    identity::set_state(&world.handle, "staff@acme.test", UserState::Disabled).await?;
    let now = unlinked(
        &world
            .call(&owner, "employees.unlinked_accounts", json!({}))
            .await?,
    );
    assert!(!now.iter().any(|(email, _)| email == "staff@acme.test"));
    Ok(())
}

#[tokio::test]
async fn an_employee_s_user_link_cannot_be_changed_by_an_update() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let operator = world.account("operator").await?;

    let err = world
        .call(
            &owner,
            "employees.create",
            json!({"name": "Ayla", "user": operator}),
        )
        .await
        .expect_err("an account named at creation");
    assert_eq!(err.code, "action.bad_input");
    assert_eq!(err.field.as_deref(), Some("user"));

    let card = world
        .call(&owner, "employees.create", json!({"name": "Ayla"}))
        .await?;
    let err = world
        .call(
            &owner,
            "employees.update",
            json!({"id": id(&card), "version": version(&card), "user": operator}),
        )
        .await
        .expect_err("an account named in an update");
    assert_eq!(err.code, "action.bad_input");
    assert_eq!(err.field.as_deref(), Some("user"));
    assert_eq!(
        world
            .call(&owner, "employees.get", json!({"id": id(&card)}))
            .await?["user"],
        Value::Null
    );
    assert!(
        world.entries("employees.update").await?.is_empty(),
        "a refused write is not recorded"
    );

    // Nor the leaving day, nor the archive: each is its own act.
    for key in ["leftAt", "archived"] {
        let err = world
            .call(
                &owner,
                "employees.update",
                json!({"id": id(&card), "version": version(&card), key: "2026-01-01"}),
            )
            .await
            .expect_err(key);
        assert_eq!(err.code, "action.bad_input", "{key}");
    }
    Ok(())
}

#[tokio::test]
async fn only_the_owner_in_person_may_link_an_account() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let card = world
        .call(&owner, "employees.create", json!({"name": "Ayla"}))
        .await?;
    let link = json!({"id": id(&card), "version": version(&card), "user": world.account("operator").await?});

    for who in ["manager", "operator", "staff"] {
        let ctx = world.as_(who).await?;
        let err = world
            .call(&ctx, "employees.link_user", link.clone())
            .await
            .expect_err(who);
        assert_eq!(err.code, "action.not_allowed", "{who}");
    }

    // The machine holds the owner's role and is not a person.
    let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    let err = world
        .call(&machine, "employees.link_user", link.clone())
        .await
        .expect_err("the machine");
    assert_eq!(err.code, "employees.a_person_links");

    // An agent carries the owner's authority and is not the owner in person:
    // its call is kept as a proposal the owner decides, and links nothing
    // (spec 211 §3).
    let grant = identity::issue_agent_session(&world.handle, "owner@acme.test").await?;
    let agent = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let kept = world
        .call(&agent, "employees.link_user", link.clone())
        .await?;
    assert_eq!(kept["status"], "waiting_for_approval", "an agent: {kept}");

    world.call(&owner, "employees.link_user", link).await?;
    Ok(())
}

// invariant 511
#[tokio::test]
async fn the_directory_can_never_return_a_salary_a_blood_group_or_a_birth_date() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let card = world
        .call(
            &owner,
            "employees.create",
            json!({"name": "Ayla", "phone": "0212 444 44 44", "hiredAt": "2024-05-06"}),
        )
        .await?;
    world
        .call(
            &owner,
            "employees.link_user",
            json!({"id": id(&card), "version": version(&card), "user": world.account("operator").await?}),
        )
        .await?;

    // What year two's hr would add to this table, added here the way an
    // extension would: fields on `employees` that this module never names.
    world
        .handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE hr_salary ON employees TYPE option<string>;
             DEFINE FIELD OVERWRITE hr_blood_group ON employees TYPE option<string>;
             DEFINE FIELD OVERWRITE hr_birth_date ON employees TYPE option<string>;
             UPDATE employees SET hr_salary = 'SALARY-95000', hr_blood_group = 'BLOOD-0RH',
                 hr_birth_date = 'BIRTH-1990', version += 1;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let staff = world.as_("staff").await?;
    let listing = world.call(&staff, "employees.directory", json!({})).await?;
    let text = listing.to_string();
    for secret in [
        "SALARY",
        "BLOOD",
        "BIRTH",
        "hr_",
        "2024-05-06",
        "operator@acme.test",
    ] {
        assert!(
            !text.contains(secret),
            "the directory shows {secret}: {text}"
        );
    }
    let row = &listing["rows"][0];
    let mut keys: Vec<&str> = row
        .as_object()
        .expect("a row")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "archived",
            "department",
            "id",
            "manager",
            "name",
            "phone",
            "position"
        ],
        "the directory is an allow-list"
    );
    assert_eq!(
        row["phone"], "0212 444 44 44",
        "and it is a directory: the work phone is there"
    );
    Ok(())
}

#[tokio::test]
async fn the_dates_and_the_account_link_are_shown_to_an_owner_and_a_manager_and_nobody_else()
-> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let card = world
        .call(&owner, "employees.create", json!({"name": "Ayla"}))
        .await?;

    for who in ["operator", "staff"] {
        let ctx = world.as_(who).await?;
        world.call(&ctx, "employees.directory", json!({})).await?;
        for (action, input) in [
            ("employees.list", json!({})),
            ("employees.get", json!({"id": id(&card)})),
            ("employees.unlinked_accounts", json!({})),
            (
                "employees.create",
                json!({"name": "By somebody who may not"}),
            ),
        ] {
            let err = world
                .call(&ctx, action, input)
                .await
                .expect_err(&format!("{who} {action}"));
            assert_eq!(err.code, "action.not_allowed", "{who} {action}");
        }
    }
    let manager = world.as_("manager").await?;
    for (action, input) in [
        ("employees.directory", json!({})),
        ("employees.list", json!({})),
        ("employees.get", json!({"id": id(&card)})),
        ("employees.unlinked_accounts", json!({})),
    ] {
        world.call(&manager, action, input).await?;
    }
    Ok(())
}

#[tokio::test]
async fn changing_an_employee_nobody_has_says_not_found_and_adds_no_row() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let err = world
        .call(
            &owner,
            "employees.update",
            json!({"id": "nobody", "version": 1, "department": null}),
        )
        .await
        .expect_err("a card nobody has");
    assert_eq!(err.code, "employees.not_found");
    let listing = world
        .call(&owner, "employees.list", json!({"includeArchived": true}))
        .await?;
    assert_eq!(listing["rows"].as_array().map(Vec::len), Some(0));
    Ok(())
}

// invariant 555
#[tokio::test]
async fn updating_a_position_changes_what_it_names_and_an_unknown_id_adds_no_row() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let made = world
        .call(
            &owner,
            "employees.add_position",
            json!({"code": "lab_x", "name": "Lab", "collar": "white"}),
        )
        .await?;
    assert_eq!(made["code"], "LAB_X");
    let changed = world
        .call(
            &owner,
            "employees.update_position",
            json!({"id": id(&made), "version": version(&made), "name": "Laboratory",
                   "collar": "other", "sortOrder": 5}),
        )
        .await?;
    assert_eq!(changed["name"], "Laboratory");
    assert_eq!(changed["collar"], "other");
    assert_eq!(changed["sortOrder"], 5);

    let before = world
        .call(
            &owner,
            "employees.positions",
            json!({"includeArchived": true, "limit": 100}),
        )
        .await?["rows"]
        .as_array()
        .map(Vec::len);
    let err = world
        .call(
            &owner,
            "employees.update_position",
            json!({"id": "nothing", "version": 1, "name": "Ghost"}),
        )
        .await
        .expect_err("a position nobody has");
    assert_eq!(err.code, "employees.position_not_found");
    let after = world
        .call(
            &owner,
            "employees.positions",
            json!({"includeArchived": true, "limit": 100}),
        )
        .await?["rows"]
        .as_array()
        .map(Vec::len);
    assert_eq!(before, after);

    // A code cannot be sent in an update at all.
    let err = world
        .call(
            &owner,
            "employees.update_position",
            json!({"id": id(&changed), "version": version(&changed), "code": "LAB_Y"}),
        )
        .await
        .expect_err("moving a code");
    assert_eq!(err.code, "action.bad_input");
    Ok(())
}

// invariant 491
#[tokio::test]
async fn an_employee_s_creator_is_a_link_and_the_e_mail_is_read_through_it_never_copied()
-> Result<()> {
    let world = World::new().await?;
    let manager = world.as_("manager").await?;
    let card = world
        .call(&manager, "employees.create", json!({"name": "Ayla"}))
        .await?;
    assert_eq!(card["createdBy"], world.account("manager").await?.as_str());
    assert_eq!(card["createdByEmail"], "manager@acme.test");

    // Read through the link: a new address shows on the card at once.
    world
        .handle
        .conn()
        .query("UPDATE app_user SET email = 'boss@acme.test', version += 1 WHERE email = 'manager@acme.test'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let owner = world.as_("owner").await?;
    let card = world
        .call(&owner, "employees.get", json!({"id": id(&card)}))
        .await?;
    assert_eq!(card["createdByEmail"], "boss@acme.test");
    Ok(())
}

#[tokio::test]
async fn staff_pick_a_name_without_reading_the_account_or_the_card() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let staff = world.as_("staff").await?;
    let card = world
        .call(&owner, "employees.create", json!({"name": "Ada"}))
        .await?;
    world
        .call(
            &owner,
            "employees.link_user",
            json!({
                "id": id(&card), "version": version(&card), "user": world.account("operator").await?
            }),
        )
        .await?;
    let read = || world.call(&staff, "employees.available", json!({"query": "ada"}));
    assert_eq!(
        read().await?["rows"],
        json!([{"id":id(&card),"name":"Ada"}])
    );
    identity::set_state(&world.handle, "operator@acme.test", UserState::Disabled).await?;
    assert_eq!(read().await?["rows"], json!([]));
    let directory = world
        .call(&staff, "employees.directory", json!({"query":"ada"}))
        .await?;
    assert_eq!(directory["rows"][0]["name"], "Ada");
    assert!(directory["rows"][0].get("user").is_none());
    identity::set_state(&world.handle, "operator@acme.test", UserState::Active).await?;
    assert_eq!(read().await?["rows"].as_array().map(Vec::len), Some(1));
    Ok(())
}
