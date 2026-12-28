//! An approval stays inside its company (specs 189 and 199).
//!
//! A request belongs to the company of the record it is about, or else to the
//! one it was asked in. Somebody who is not in that company neither sees it
//! nor decides it, on their own authority or on authority lent to them, and
//! authority lent by somebody outside the company decides nothing in it.

use xlarge_platform::approval;
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::delegation::{self, Lending};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

const PASSWORD: &str = "a long enough password";

static EFFECTS: [approval::EffectDef; 1] = [approval::EffectDef {
    action: "purchase.approve",
    subject: "purchase.order",
    summary: "Approve the order",
    body: "CREATE posted SET what = $about, by = $decider;",
}];

/// Two companies, the workspace's first and `south`; an owner and a manager in
/// each, and an asker and a manager in both, who work in the first. The order is
/// a stand-in for purchase's: a table behind the company wall, with one row in
/// `south`.
async fn ready(steps: &str) -> Result<(Db, Handle)> {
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
    xlarge_platform::entitlement::grant(&db, "acme", "purchase", None, None).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE company:south SET name = 'South';
             DEFINE TABLE posted SCHEMALESS;
             DEFINE TABLE purchase_order SCHEMALESS;
             CREATE purchase_order:southern SET company = company:south;
             CREATE approval_policy SET subject = 'purchase.order', steps = [$step];",
        )
        .bind(("step", steps.to_string()))
        .await?
        .check()?;
    for (email, role, companies) in [
        ("asker@example.com", Role::Operator, &["the", "south"][..]),
        ("both@example.com", Role::Manager, &["the", "south"][..]),
        ("first.manager@example.com", Role::Manager, &["the"][..]),
        ("first.owner@example.com", Role::Owner, &["the"][..]),
        ("south.manager@example.com", Role::Manager, &["south"][..]),
        ("south.owner@example.com", Role::Owner, &["south"][..]),
    ] {
        let user = identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some(PASSWORD.into()),
            },
        )
        .await?;
        for company in companies {
            identity::add_company_member(&handle, company, &user.id).await?;
        }
    }
    Ok((db, handle))
}

/// Signed in, a person of both companies working in the first.
async fn signed_in(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, PASSWORD).await?;
    let opened = Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await?;
    if opened.companies().len() < 2 {
        return Ok(opened);
    }
    let session = opened.principal().session.clone().unwrap_or_default();
    identity::set_current_company(handle, &session, &opened.principal().user, "the").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

/// Ask for an order's approval, and answer the request's first step.
async fn asked(ctx: &Ctx, handle: &Handle, about: Option<&str>) -> Result<String> {
    let request = approval::ask(
        ctx,
        approval::Asking {
            subject: "purchase.order",
            transition: None,
            about,
            amount: None,
            action: "purchase.approve",
            input: serde_json::json!({}),
        },
    )
    .await?;
    let steps: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM approval_step
             WHERE request = type::record('approval_request', $request)",
        )
        .bind(("request", request))
        .await?
        .take(0)?;
    Ok(steps[0].clone())
}

/// What waits for this person, by each of the three readers of one question.
async fn waits(ctx: &Ctx) -> Result<usize> {
    let person = &ctx.principal().user;
    let page = approval::inbox_page(ctx.handle(), person, &Page::default()).await?;
    let whole = approval::inbox(ctx.handle(), person).await?;
    let counted = approval::waiting_for(ctx.handle(), person).await?;
    assert_eq!(page.rows.len(), whole.len());
    assert_eq!(page.rows.len(), counted);
    Ok(counted)
}

fn lending(to: &str, from: &Ctx) -> Lending {
    Lending {
        delegate: to.into(),
        starts_on: from.today().to_string(),
        ends_on: from.today().to_string(),
        reason: "On leave".into(),
    }
}

#[tokio::test]
async fn a_manager_of_another_company_neither_sees_nor_decides_a_request() -> Result<()> {
    let (db, handle) = ready("manager").await?;
    let asker = signed_in(&db, &handle, "asker@example.com").await?;
    let first = signed_in(&db, &handle, "first.manager@example.com").await?;
    let south = signed_in(&db, &handle, "south.manager@example.com").await?;

    // Asked in the first company, about no record of a company's.
    let step = asked(&asker, &handle, None).await?;
    assert_eq!(waits(&south).await?, 0);
    for decision in ["approved", "rejected"] {
        let refused = approval::decide(&south, &EFFECTS, &step, decision)
            .await
            .expect_err("another company's request");
        assert_eq!(refused.code, "approvals.of_another_company");
    }
    assert_eq!(waits(&first).await?, 1);
    approval::decide(&first, &EFFECTS, &step, "approved").await?;
    Ok(())
}

#[tokio::test]
async fn a_request_belongs_to_the_company_of_the_record_it_is_about() -> Result<()> {
    let (db, handle) = ready("manager").await?;
    let asker = signed_in(&db, &handle, "asker@example.com").await?;
    let first = signed_in(&db, &handle, "first.manager@example.com").await?;
    let south = signed_in(&db, &handle, "south.manager@example.com").await?;
    assert_eq!(asker.current_company().as_deref(), Some("the"));

    // Named as the modules name it, by its bare id, and as an erasure does.
    for about in ["southern", "purchase_order:southern"] {
        let step = asked(&asker, &handle, Some(about)).await?;
        assert_eq!(waits(&first).await?, 0, "{about}");
        let refused = approval::decide(&first, &EFFECTS, &step, "approved")
            .await
            .expect_err("south's order");
        assert_eq!(refused.code, "approvals.of_another_company");
        assert_eq!(waits(&south).await?, 1, "{about}");
        approval::decide(&south, &EFFECTS, &step, "approved").await?;
    }

    // And nobody asks about a record of a company they are not in.
    let refused = asked(&first, &handle, Some("southern"))
        .await
        .expect_err("south's order");
    assert_eq!(refused.code, "identity.not_in_company");
    Ok(())
}

/// Somebody of both companies decides either's requests from either. A write
/// gated as itself runs as whoever approves it, where they are working, so it
/// is seen and decided in its own company alone.
#[tokio::test]
async fn somebody_of_both_companies_decides_both_and_a_gated_write_in_its_own() -> Result<()> {
    let (db, handle) = ready("manager").await?;
    let asker = signed_in(&db, &handle, "asker@example.com").await?;
    let both = signed_in(&db, &handle, "both@example.com").await?;
    assert_eq!(both.current_company().as_deref(), Some("the"));
    let step = asked(&asker, &handle, Some("southern")).await?;
    assert_eq!(waits(&both).await?, 1);
    approval::decide(&both, &EFFECTS, &step, "approved").await?;

    handle
        .conn()
        .query("CREATE approval_policy SET subject = 'action:purchase.save', steps = ['manager']")
        .await?
        .check()?;
    let waiting = approval::asked_for_any(
        &asker,
        "purchase.save",
        &serde_json::json!({ "id": "southern" }),
    )
    .await?
    .expect("asked");
    let steps: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM approval_step
             WHERE request = type::record('approval_request', $request)",
        )
        .bind(("request", waiting["request"].as_str().map(str::to_string)))
        .await?
        .take(0)?;
    assert_eq!(waits(&both).await?, 0);
    let refused = approval::decide(&both, &EFFECTS, &steps[0], "approved")
        .await
        .expect_err("working in the other company");
    assert_eq!(refused.code, "approvals.of_another_company");
    let south = signed_in(&db, &handle, "south.manager@example.com").await?;
    assert_eq!(waits(&south).await?, 1);
    approval::decide(&south, &EFFECTS, &steps[0], "approved").await?;
    Ok(())
}

#[tokio::test]
async fn lent_authority_decides_nothing_outside_the_lenders_or_the_delegates_company() -> Result<()>
{
    let (db, handle) = ready("owner").await?;
    let asker = signed_in(&db, &handle, "asker@example.com").await?;
    let first_owner = signed_in(&db, &handle, "first.owner@example.com").await?;
    let south_owner = signed_in(&db, &handle, "south.owner@example.com").await?;
    let first = signed_in(&db, &handle, "first.manager@example.com").await?;
    let south = signed_in(&db, &handle, "south.manager@example.com").await?;
    let step = asked(&asker, &handle, Some("southern")).await?;

    // The first company's owner lends to south's manager: no authority in south.
    delegation::lend(
        &first_owner,
        lending("south.manager@example.com", &first_owner),
    )
    .await?;
    assert_eq!(waits(&south).await?, 0);
    let refused = approval::decide(&south, &EFFECTS, &step, "approved")
        .await
        .expect_err("authority from outside the company");
    assert_eq!(refused.code, "approvals.not_senior_enough");

    // South's owner lends to the first company's manager: still not in south.
    delegation::lend(
        &south_owner,
        lending("first.manager@example.com", &south_owner),
    )
    .await?;
    assert_eq!(waits(&first).await?, 0);
    let refused = approval::decide(&first, &EFFECTS, &step, "approved")
        .await
        .expect_err("a delegate outside the company");
    assert_eq!(refused.code, "approvals.of_another_company");

    // Inside the company it decides.
    delegation::lend(
        &south_owner,
        lending("south.manager@example.com", &south_owner),
    )
    .await?;
    assert_eq!(waits(&south).await?, 1);
    approval::decide(&south, &EFFECTS, &step, "approved").await?;
    Ok(())
}

#[tokio::test]
async fn the_table_refuses_a_decider_and_a_lender_outside_the_company() -> Result<()> {
    let (db, handle) = ready("owner").await?;
    let asker = signed_in(&db, &handle, "asker@example.com").await?;
    let first_owner = signed_in(&db, &handle, "first.owner@example.com").await?;
    let step = asked(&asker, &handle, Some("southern")).await?;
    delegation::lend(
        &first_owner,
        lending("south.manager@example.com", &first_owner),
    )
    .await?;
    for (who, lender) in [
        ("first.owner@example.com", None),
        ("south.manager@example.com", Some("first.owner@example.com")),
    ] {
        let refused = handle
            .conn()
            .query(
                "LET $who = (SELECT VALUE id FROM app_user WHERE email = $decider)[0];
                 LET $lent = (SELECT VALUE id FROM app_user WHERE email = $lender)[0];
                 UPDATE type::record('approval_step', $step) SET
                     decided_by = $who, on_behalf_of = $lent,
                     decision = 'approved', decided_at = time::now()",
            )
            .bind(("step", step.clone()))
            .bind(("decider", who))
            .bind(("lender", lender.unwrap_or_default()))
            .await?
            .check()
            .map_err(AppError::from)
            .expect_err("outside the company");
        assert_eq!(refused.code, "approvals.of_another_company", "{who}");
    }
    Ok(())
}

#[tokio::test]
async fn a_request_nobody_in_its_company_could_decide_is_refused() -> Result<()> {
    let (db, handle) = ready("owner").await?;
    let asker = signed_in(&db, &handle, "asker@example.com").await?;
    handle
        .conn()
        .query("DELETE company_member WHERE user.email = 'south.owner@example.com'")
        .await?
        .check()?;
    let refused = asked(&asker, &handle, Some("southern"))
        .await
        .expect_err("the only owners are elsewhere");
    assert_eq!(refused.code, "approvals.nobody_could_decide_this");
    Ok(())
}

/// A request from before requests had a company takes its record's on the
/// upgrade, and one about no company's record its asker's only company.
#[tokio::test]
async fn an_old_request_gets_its_company_from_the_record_it_is_about() -> Result<()> {
    let (db, handle) = ready("manager").await?;
    let asker = signed_in(&db, &handle, "asker@example.com").await?;
    let south = signed_in(&db, &handle, "south.manager@example.com").await?;
    let first = signed_in(&db, &handle, "first.manager@example.com").await?;
    let owner = signed_in(&db, &handle, "south.owner@example.com").await?;
    asked(&asker, &handle, Some("southern")).await?;
    asked(&owner, &handle, None).await?;
    handle
        .conn()
        .query(
            "UPDATE approval_request SET company = NONE;
             UPDATE _schema_version SET version = 101 WHERE module = 'identity';",
        )
        .await?
        .check()?;

    identity::migrate(&handle).await?;
    assert_eq!(waits(&south).await?, 2);
    assert_eq!(waits(&first).await?, 0);
    Ok(())
}

/// How a workspace from before requests had a company reaches this build.
#[derive(Clone, Copy, Debug)]
enum Arrives {
    /// Upgraded in place: the identity schema one version back.
    Upgraded,
    /// Restored from a takeout, which says nothing about what was applied.
    Restored,
}

/// A workspace that never had `company` on a request: the field is not
/// defined, the rows lack it, and nothing records that the field was looked
/// at. Each pending request keeps its own company through the upgrade and
/// through a restore, rather than taking the workspace's first.
#[tokio::test]
async fn requests_from_before_the_field_keep_their_own_company() -> Result<()> {
    for arrives in [Arrives::Upgraded, Arrives::Restored] {
        let (db, handle) = ready("manager").await?;
        let asker = signed_in(&db, &handle, "asker@example.com").await?;
        let owner = signed_in(&db, &handle, "south.owner@example.com").await?;
        asked(&asker, &handle, Some("southern")).await?;
        asked(&owner, &handle, None).await?;
        asked(&asker, &handle, None).await?;
        handle
            .conn()
            .query(
                "UPDATE approval_request SET company = NONE;
                 REMOVE FIELD company ON approval_request;
                 DELETE type::record('_default_filled', ['approval_request', 'company']);",
            )
            .await?
            .check()?;
        match arrives {
            Arrives::Upgraded => {
                handle
                    .conn()
                    .query("UPDATE _schema_version SET version = 101 WHERE module = 'identity'")
                    .await?
                    .check()?;
            }
            Arrives::Restored => {
                xlarge_platform::schema::carried_before(&handle, &["identity".into()]).await?;
            }
        }

        identity::migrate(&handle).await?;
        let mut companies: Vec<String> = handle
            .conn()
            .query("SELECT VALUE record::id(company) FROM approval_request WHERE company != NONE")
            .await?
            .take(0)?;
        companies.sort();
        assert_eq!(companies, vec!["south", "south", "the"], "{arrives:?}");
        let south = signed_in(&db, &handle, "south.manager@example.com").await?;
        let first = signed_in(&db, &handle, "first.manager@example.com").await?;
        assert_eq!(waits(&south).await?, 2, "{arrives:?}");
        assert_eq!(waits(&first).await?, 1, "{arrives:?}");
    }
    Ok(())
}

/// A till's table has no company of its own: it is read by the till's company.
#[tokio::test]
async fn a_line_is_read_by_the_company_of_the_record_it_hangs_on() -> Result<()> {
    let (db, handle) = ready("manager").await?;
    handle
        .conn()
        .query(
            "DEFINE TABLE pos_till SCHEMALESS;
             DEFINE TABLE pos_table SCHEMALESS;
             CREATE pos_till:southern SET company = company:south;
             CREATE pos_table:one SET till = pos_till:southern;",
        )
        .await?
        .check()?;
    assert_eq!(
        company::reads_record(&handle, "pos_table", "one").await?,
        Some(Some("south".to_string()))
    );
    assert_eq!(
        company::reads_record(&handle, "pos_table", "gone").await?,
        Some(None)
    );
    let first = signed_in(&db, &handle, "first.manager@example.com").await?;
    let south = signed_in(&db, &handle, "south.manager@example.com").await?;
    assert!(!company::may_read_record(first.handle(), "pos_table", "one").await?);
    assert!(company::may_read_record(south.handle(), "pos_table", "one").await?);
    Ok(())
}

/// A stock place hangs on its warehouse: it is read by the warehouse's
/// company. A shelf with no warehouse is `company:the`, as stock reads it. A
/// stocktake keeps the company of its shelf itself. A live
/// chat is a kind named apart from its table.
#[tokio::test]
async fn a_record_reached_through_its_warehouse_is_read_by_that_company() -> Result<()> {
    let (db, handle) = ready("manager").await?;
    handle
        .conn()
        .query(
            "DEFINE TABLE stock_warehouse SCHEMALESS;
             DEFINE TABLE stock_location SCHEMALESS;
             DEFINE TABLE stock_count SCHEMALESS;
             DEFINE TABLE livechat_conversation SCHEMALESS;
             CREATE stock_warehouse:southern SET company = company:south;
             CREATE stock_location:shelf SET warehouse = stock_warehouse:southern;
             CREATE stock_location:loose;
             CREATE stock_count:one SET location = stock_location:shelf, company = company:south;
             CREATE livechat_conversation:chat SET company = company:south;",
        )
        .await?
        .check()?;
    let south = Some(Some("south".to_string()));
    assert_eq!(
        company::reads_record(&handle, "stock_location", "shelf").await?,
        south
    );
    assert_eq!(
        company::reads_record(&handle, "stock_count", "one").await?,
        south
    );
    assert_eq!(
        company::reads_record(&handle, "livechat", "chat").await?,
        south
    );
    assert_eq!(
        company::reads_record(&handle, "stock_location", "loose").await?,
        Some(Some("the".to_string()))
    );
    assert_eq!(
        company::reads_record(&handle, "stock_location", "gone").await?,
        Some(None)
    );
    let first = signed_in(&db, &handle, "first.manager@example.com").await?;
    let south = signed_in(&db, &handle, "south.manager@example.com").await?;
    for (kind, id) in [
        ("stock_location", "shelf"),
        ("stock_count", "one"),
        ("livechat", "chat"),
    ] {
        assert!(
            !company::may_read_record(first.handle(), kind, id).await?,
            "{kind}"
        );
        assert!(
            company::may_read_record(south.handle(), kind, id).await?,
            "{kind}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn outcomes_and_waiting_inputs_stay_in_their_company() -> Result<()> {
    let (db, handle) = ready("manager").await?;
    let asker = signed_in(&db, &handle, "asker@example.com").await?;
    let first = signed_in(&db, &handle, "first.manager@example.com").await?;
    let south = signed_in(&db, &handle, "south.manager@example.com").await?;
    let step = asked(&asker, &handle, Some("purchase_order:southern")).await?;
    let id = approval::waiting_on(&handle, &step).await?.request;
    let ids = std::slice::from_ref(&id);
    assert!(approval::outcomes(first.handle(), ids).await?.is_empty());
    assert!(
        approval::waiting_under(first.handle(), "purchase.order")
            .await?
            .is_empty()
    );
    let rows = approval::waiting_under_with_company(south.handle(), "purchase.order").await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].company, "south");
    assert_eq!(rows[0].input, serde_json::json!({}));
    assert_eq!(
        approval::outcomes(south.handle(), ids).await?[&id],
        approval::RequestOutcome::Waiting
    );
    approval::decide(&south, &EFFECTS, &step, "rejected").await?;
    assert!(approval::outcomes(first.handle(), ids).await?.is_empty());
    assert_eq!(
        approval::outcomes(south.handle(), ids).await?[&id],
        approval::RequestOutcome::Rejected
    );
    Ok(())
}

#[tokio::test]
async fn outcomes_and_inputs_require_the_readers_module_and_a_session() -> Result<()> {
    let (db, handle) = ready("manager").await?;
    let asker = signed_in(&db, &handle, "asker@example.com").await?;
    let step = asked(&asker, &handle, None).await?;
    let id = approval::waiting_on(&handle, &step).await?.request;
    let ids = std::slice::from_ref(&id);
    handle
        .conn()
        .query("UPDATE app_user SET modules = ['stock'] WHERE email = 'asker@example.com'")
        .await?
        .check()?;
    let narrowed = signed_in(&db, &handle, "asker@example.com").await?;
    let stranger = Ctx::stranger(&db, &Store::in_memory(), "acme").await?;
    let pass =
        identity::open_guest_pass(&handle, "table_session:4F", chrono::Duration::hours(1)).await?;
    let guest = Ctx::open(&db, &Store::in_memory(), "acme", &pass.token).await?;
    for ctx in [&narrowed, &stranger, &guest] {
        assert!(approval::outcomes(ctx.handle(), ids).await?.is_empty());
        assert!(
            approval::waiting_under_with_company(ctx.handle(), "purchase.order")
                .await?
                .is_empty()
        );
        assert!(
            approval::waiting_under(ctx.handle(), "purchase.order")
                .await?
                .is_empty()
        );
    }
    Ok(())
}

#[tokio::test]
async fn outcomes_are_private_to_the_module_even_when_the_person_reads_both() -> Result<()> {
    use xlarge_platform::registry::{ActionDef, ActionKind, Registry};
    let (db, handle) = ready("manager").await?;
    xlarge_platform::entitlement::grant(&db, "acme", "stock", None, None).await?;
    let asker = signed_in(&db, &handle, "asker@example.com").await?;
    let step = asked(&asker, &handle, None).await?;
    let id = approval::waiting_on(&handle, &step).await?.request;
    let mut registry = Registry::new();
    for (name, permission) in [
        ("stock.status", "stock.read"),
        ("purchase.status", "purchase.read"),
    ] {
        registry.add([ActionDef {
            name,
            permission,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            personal: &[],
            summary: "Read an approval",
            handler: |ctx, input| {
                Box::pin(async move {
                    let ids = [input["id"].as_str().unwrap().to_owned()];
                    let results = approval::outcomes(ctx.handle(), &ids).await?;
                    let inputs =
                        approval::waiting_under_with_company(ctx.handle(), "purchase.order")
                            .await?;
                    Ok(serde_json::json!([results.len(), inputs.len()]))
                })
            },
        }])?;
    }
    for (name, n) in [("stock.status", 0), ("purchase.status", 1)] {
        assert_eq!(
            registry
                .call(&asker, name, serde_json::json!({"id":id}))
                .await?,
            serde_json::json!([n, n])
        );
    }
    Ok(())
}

#[tokio::test]
async fn gated_crm_company_name() -> Result<()> {
    gated_name("crm.create", "Northwind Ltd").await
}

#[tokio::test]
async fn gated_crm_company_matching_another_company() -> Result<()> {
    gated_name("crm.create", "south").await
}

#[tokio::test]
async fn gated_visitor_company() -> Result<()> {
    gated_name("visitors.expect", "south").await
}

async fn gated_name(action: &str, name: &str) -> Result<()> {
    let (db, handle) = ready("manager").await?;
    let module = action.split_once('.').expect("module.action").0;
    xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    let asker = signed_in(&db, &handle, "asker@example.com").await?;
    let south = signed_in(&db, &handle, "south.manager@example.com").await?;
    let subject = format!("action:{action}");
    approval::ensure_default_policy(&handle, &subject, &["manager"]).await?;
    let input = serde_json::json!({"company":name});
    let answer = approval::asked_for_any(&asker, action, &input)
        .await?
        .expect("gated create");
    let ids = [answer["request"].as_str().expect("request id").to_owned()];
    let rows = approval::waiting_under_with_company(asker.handle(), &subject).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].company, "the");
    assert_eq!(rows[0].input, input);
    assert!(approval::outcomes(south.handle(), &ids).await?.is_empty());
    assert!(
        approval::waiting_under_with_company(south.handle(), &subject)
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn gated_deleted_company_cannot_receive_a_request() -> Result<()> {
    let (db, handle) = ready("manager").await?;
    let asker = signed_in(&db, &handle, "south.owner@example.com").await?;
    handle.conn().query("DELETE company:south").await?.check()?;
    let error = asked(&asker, &handle, None)
        .await
        .expect_err("deleted while signed in");
    assert_eq!(error.code, "identity.not_in_company");
    assert!(
        approval::waiting_under(&handle, "purchase.order")
            .await?
            .is_empty()
    );
    Ok(())
}

async fn mail_gate() -> Result<(Db, Handle, xlarge_platform::registry::Registry)> {
    let (db, handle) = ready("manager").await?;
    for module in ["mail", "approvals"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    approval::ensure_default_policy(&handle, "action:mail.set_reply_to", &["manager"]).await?;
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_platform::outgoing::definitions())?;
    registry.declare_write_companies(xlarge_platform::outgoing::WRITE_COMPANIES)?;
    registry.add(approval::definitions(&EFFECTS))?;
    Ok((db, handle, registry))
}

#[tokio::test]
async fn routing_mail_follows_the_company_being_changed() -> Result<()> {
    let (db, handle, registry) = mail_gate().await?;
    let both = signed_in(&db, &handle, "both@example.com").await?;
    let first = signed_in(&db, &handle, "first.manager@example.com").await?;
    let input = serde_json::json!({"company":"south","address":"reply@example.com"});
    registry
        .call(&both, "mail.set_reply_to", input.clone())
        .await?;
    let rows = approval::waiting_under_with_company(&handle, "action:mail.set_reply_to").await?;
    assert_eq!(rows[0].company, "south");
    let refused = registry
        .call(&first, "mail.set_reply_to", input)
        .await
        .expect_err("foreign company");
    assert_eq!(refused.code, "identity.not_in_company");
    assert_eq!(
        approval::waiting_under(&handle, "action:mail.set_reply_to")
            .await?
            .len(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn routing_old_mail_request_cannot_change_a_different_company() -> Result<()> {
    let (db, handle, registry) = mail_gate().await?;
    let both = signed_in(&db, &handle, "both@example.com").await?;
    let first = signed_in(&db, &handle, "first.manager@example.com").await?;
    // Before the declaration, the request was filed in the current company.
    let id = approval::ask_in(
        &first,
        approval::Asking {
            subject: "action:mail.set_reply_to",
            transition: None,
            about: None,
            amount: None,
            action: "mail.set_reply_to",
            input: serde_json::json!({"company":"south","address":"reply@example.com"}),
        },
        Some("the"),
    )
    .await?;
    let steps: Vec<String> = handle.conn().query("SELECT VALUE record::id(id) FROM approval_step WHERE request = type::record('approval_request', $request)").bind(("request",id.clone())).await?.take(0)?;
    let answer = registry
        .call(
            &both,
            "approvals.decide",
            serde_json::json!({"step":steps[0],"decision":"approved"}),
        )
        .await?;
    assert_eq!(answer["ran"], "approvals.write_company_changed");
    let changed: Vec<String> = handle
        .conn()
        .query("SELECT VALUE reply_to FROM company WHERE reply_to != NONE")
        .await?
        .take(0)?;
    assert!(changed.is_empty());
    assert_eq!(
        approval::outcomes(&handle, std::slice::from_ref(&id)).await?[&id],
        approval::RequestOutcome::Refused {
            code: "approvals.write_company_changed".into()
        }
    );
    Ok(())
}

#[tokio::test]
async fn routing_approved_create_cannot_use_the_deciders_other_membership() -> Result<()> {
    use xlarge_platform::registry::{ActionDef, ActionKind, Registry};
    let (db, handle) = ready("manager").await?;
    xlarge_platform::entitlement::grant(&db, "acme", "approvals", None, None).await?;
    let both = signed_in(&db, &handle, "both@example.com").await?;
    let first = signed_in(&db, &handle, "first.manager@example.com").await?;
    approval::ensure_default_policy(&handle, "action:purchase.child", &["manager"]).await?;
    let mut registry = Registry::new();
    registry.add(approval::definitions(&EFFECTS))?;
    registry.add([ActionDef {
        name: "purchase.child",
        permission: "purchase.write",
        kind: ActionKind::Write,
        confirm: false,
        script_safe: false,
        personal: &[],
        summary: "Write under an order",
        handler: |ctx, input| {
            Box::pin(async move {
                let id = input["order"].as_str().expect("order");
                let parent = company::reads_record(ctx.handle(), "purchase_order", id)
                    .await?
                    .flatten()
                    .expect("order company");
                company::write_company(ctx.handle(), Some(&parent))?;
                ctx.handle()
                    .guarded("CREATE posted SET what = 'child'")
                    .run()
                    .await?;
                Ok(serde_json::json!({}))
            })
        },
    }])?;
    registry
        .call(
            &first,
            "purchase.child",
            serde_json::json!({"order":"southern"}),
        )
        .await?;
    let steps: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM approval_step")
        .await?
        .take(0)?;
    let answer = registry
        .call(
            &both,
            "approvals.decide",
            serde_json::json!({"step":steps[0],"decision":"approved"}),
        )
        .await?;
    assert_eq!(answer["ran"], "identity.not_in_company");
    let posted: Vec<String> = handle
        .conn()
        .query("SELECT VALUE what FROM posted")
        .await?
        .take(0)?;
    assert!(posted.is_empty());
    assert_eq!(both.companies().len(), 2);
    Ok(())
}
