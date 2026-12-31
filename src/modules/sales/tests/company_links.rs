//! What hangs from a quote, an order, a lead or a deal, and what a person is to
//! sell in a month, is one company's (spec 189). Two companies, one person in
//! each, one in both and the server.

use serde_json::{Value, json};
use xlarge_module_sales::actions;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;

use crate::rules::{World, ready};

const PASSWORD: &str = "a long enough password";

/// Somebody of these companies and of no other, working in the first one named.
async fn member(db: &Db, handle: &Handle, companies: &[&str]) -> Result<Ctx> {
    let email = format!("{}@acme.test", companies.join("-"));
    let user = identity::create_user(
        handle,
        NewUser {
            email: email.clone(),
            name: "Somebody".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    for company in companies {
        identity::add_company_member(handle, company, &user.id).await?;
    }
    let grant = identity::sign_in(handle, &email, PASSWORD).await?;
    rows(
        handle,
        &format!(
            "UPDATE session SET current_company = type::record('company', '{}')
             WHERE user = type::record('app_user', '{}') RETURN NONE",
            companies[0], user.id
        ),
    )
    .await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn rows(handle: &Handle, sql: &str) -> Result<Vec<Value>> {
    let mut response = handle.conn().query(sql).await.map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn done(handle: &Handle, sql: &str) -> Result<()> {
    handle
        .conn()
        .query(sql)
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

/// What an answer says, its refusal included, with what was asked about taken
/// out: two that read the same tell the asker the same.
async fn said(registry: &Registry, who: &Ctx, action: &str, input: &Value, about: &str) -> String {
    let words = match registry.call(who, action, input.clone()).await {
        Ok(answer) => answer.to_string(),
        Err(err) => format!(
            "{} {} {:?} {:?}",
            err.status, err.code, err.field, err.params
        ),
    };
    words.replace(about, "*")
}

struct Two {
    world: World,
    registry: Registry,
    first: Ctx,
    south: Ctx,
    both: Ctx,
    server: Ctx,
}

async fn two() -> Result<Two> {
    let world = ready().await?;
    xlarge_module_crm::migrate(&world.handle).await?;
    xlarge_module_crm::seed(&world.handle).await?;
    done(&world.handle, "CREATE company:south SET name = 'South'").await?;
    for module in ["sales", "crm"] {
        xlarge_platform::entitlement::grant(&world.db, "acme", module, None, None).await?;
    }
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    registry.about(actions::SUBJECTS)?;
    registry.say_write_companies(&actions::COMPANIES)?;
    let first = member(&world.db, &world.handle, &["the"]).await?;
    let south = member(&world.db, &world.handle, &["south"]).await?;
    let both = member(&world.db, &world.handle, &["the", "south"]).await?;
    let server = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    Ok(Two {
        world,
        registry,
        first,
        south,
        both,
        server,
    })
}

impl Two {
    async fn asks(&self, who: &Ctx, action: &str, input: Value) -> Result<Value> {
        self.registry.call(who, action, input).await
    }

    async fn team(&self, name: &str) -> Result<String> {
        let team = self
            .asks(&self.south, "sales.add_team", json!({ "name": name }))
            .await?;
        Ok(team["id"].as_str().expect("an id").to_string())
    }

    /// A lead of south's, in a stage of its own.
    async fn lead(&self) -> Result<String> {
        done(
            &self.world.handle,
            "OPTION IMPORT;
             CREATE crm_stage:south SET name = 'New', position = 0, company_ref = company:south;
             CREATE crm_lead:south SET title = 'A lead', stage = crm_stage:south,
                 company_ref = company:south;",
        )
        .await?;
        Ok("south".into())
    }

    async fn quote(&self, who: &Ctx) -> Result<String> {
        let input = json!({ "partner": self.world.customer });
        let quote = self.asks(who, "sales.create_quote", input).await?;
        Ok(quote["id"].as_str().expect("an id").to_string())
    }

    async fn order(&self, who: &Ctx) -> Result<String> {
        let input = json!({ "partner": self.world.customer });
        let order = self.asks(who, "sales.create_order", input).await?;
        Ok(order["id"].as_str().expect("an id").to_string())
    }
}

/// A team named on a record is told to the people of the record's company.
/// Somebody else is answered as for a record that is not there, and what they
/// write leaves the team where it was.
#[tokio::test]
async fn a_team_on_a_record_is_read_in_the_record_s_company() -> Result<()> {
    let two = two().await?;
    let north = two.team("North").await?;
    let other = two.team("Other").await?;
    let mut wrong = Vec::new();
    for (kind, id) in [
        ("lead", two.lead().await?),
        ("quote", two.quote(&two.south).await?),
        ("order", two.order(&two.south).await?),
    ] {
        let of = json!({ "kind": kind, "id": id });
        let put = json!({ "kind": kind, "id": id, "team": north });
        two.asks(&two.south, "sales.assign_team", put).await?;
        for (action, team) in [
            ("sales.team_of", None),
            ("sales.assign_team", Some(json!(other))),
            ("sales.team_of", None),
            ("sales.assign_team", Some(Value::Null)),
        ] {
            let nobody = format!("nobody-s-{kind}");
            let mut theirs = of.clone();
            let mut nobodys = json!({ "kind": kind, "id": nobody });
            if let Some(team) = team {
                theirs["team"] = team.clone();
                nobodys["team"] = team;
            }
            let theirs = said(&two.registry, &two.first, action, &theirs, &id).await;
            let nobodys = said(&two.registry, &two.first, action, &nobodys, &nobody).await;
            if theirs != nobodys {
                wrong.push(format!("{action} {kind}: {theirs}, and not {nobodys}"));
            }
        }
        for (who, name) in [
            (&two.south, "south"),
            (&two.both, "both"),
            (&two.server, "the server"),
        ] {
            let read = two.asks(who, "sales.team_of", of.clone()).await?;
            if read["teamName"] != "North" {
                wrong.push(format!("{kind}: {name} reads {read}"));
            }
        }
        // Somebody of both changes it from the other company.
        let put = json!({ "kind": kind, "id": id, "team": other });
        two.asks(&two.both, "sales.assign_team", put).await?;
        let read = two.asks(&two.south, "sales.team_of", of).await?;
        if read["teamName"] != "Other" {
            wrong.push(format!("{kind}: changed by both, south reads {read}"));
        }
    }
    let seen = rows(
        &two.first.handle().company_read(),
        "SELECT VALUE kind FROM sales_team_on",
    )
    .await?;
    if !seen.is_empty() {
        wrong.push(format!("the first company's session reads {seen:?}"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A quote's team goes onto its order and its revision, in their company.
#[tokio::test]
async fn a_quote_s_team_goes_on_in_its_company() -> Result<()> {
    let two = two().await?;
    let north = two.team("North").await?;
    let quote = two.quote(&two.south).await?;
    let line = json!({ "id": quote, "description": "A visit", "qty": "1", "unitPrice": "100",
                       "vatCode": "KDV20" });
    two.asks(&two.south, "sales.add_line", line).await?;
    let put = json!({ "kind": "quote", "id": quote, "team": north });
    two.asks(&two.south, "sales.assign_team", put).await?;
    // Somebody of both does it, working in the first company.
    let version = async |id: &str| {
        two.asks(&two.both, "sales.quote", json!({ "id": id }))
            .await
            .map(|quote| quote["version"].clone())
    };
    let at = json!({ "id": quote, "version": version(&quote).await? });
    two.asks(&two.both, "sales.send", at).await?;
    let at = json!({ "id": quote, "version": version(&quote).await? });
    let revision = two.asks(&two.both, "sales.revise", at).await?;
    let revision = revision["id"].as_str().expect("an id").to_string();
    let at = json!({ "id": revision, "version": version(&revision).await? });
    two.asks(&two.both, "sales.send", at).await?;
    let at = json!({ "id": revision, "version": version(&revision).await? });
    two.asks(&two.both, "sales.accept", at).await?;
    let order = two
        .asks(
            &two.both,
            "sales.order_from_quote",
            json!({ "id": revision }),
        )
        .await?;
    for (kind, id) in [("quote", json!(revision)), ("order", order["id"].clone())] {
        let read = two
            .asks(
                &two.south,
                "sales.team_of",
                json!({ "kind": kind, "id": id }),
            )
            .await?;
        assert_eq!(read["teamName"], "North", "{kind}");
    }
    let kept = rows(
        &two.world.handle,
        "SELECT VALUE record::id(company) FROM sales_team_on",
    )
    .await?;
    assert_eq!(kept, ["south", "south", "south"]);
    Ok(())
}

/// A target is the company's it was set in: what its orders are weighed
/// against, and nobody else's.
#[tokio::test]
async fn a_target_is_the_company_s_it_was_set_in() -> Result<()> {
    let two = two().await?;
    let target = |amount: &str, rate: &str| {
        json!({ "person": "the-south@acme.test", "month": "2026-09", "amount": amount,
                "commissionRate": rate })
    };
    two.asks(&two.first, "sales.set_target", target("1000", "10"))
        .await?;
    two.asks(&two.south, "sales.set_target", target("500", "20"))
        .await?;
    // Written over in its own company, one row still.
    two.asks(&two.south, "sales.set_target", target("400", "20"))
        .await?;
    let order = two.order(&two.south).await?;
    let line = json!({ "id": order, "description": "A visit", "qty": "1", "unitPrice": "100",
                       "vatCode": "KDV20" });
    two.asks(&two.south, "sales.add_order_line", line).await?;
    let read = two
        .asks(&two.south, "sales.order", json!({ "id": order }))
        .await?;
    let sold = json!({ "id": order, "version": read["version"],
                       "salesperson": "the-south@acme.test" });
    let read = two.asks(&two.south, "sales.update_order", sold).await?;
    let at = json!({ "id": order, "version": read["version"] });
    two.asks(&two.south, "sales.confirm_order", at).await?;
    let mut wrong = Vec::new();
    for (who, name, amount, commission) in [
        (&two.first, "the first", "1000", "0.00"),
        (&two.south, "south", "400", "20.00"),
        (&two.both, "both", "1400", "20.00"),
        (&two.server, "the server", "1400", "20.00"),
    ] {
        let month = two
            .asks(who, "sales.performance", json!({ "month": "2026-09" }))
            .await?;
        let row = &month["rows"][0];
        if row["target"] != amount || row["commission"] != commission {
            wrong.push(format!("{name}: {row}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A target is set for somebody of its own company, and its picker offers
/// nobody else, whichever others whoever sets it is in.
#[tokio::test]
async fn a_target_is_set_for_the_people_of_its_own_company() -> Result<()> {
    let two = two().await?;
    let target = |person: &str| json!({ "person": person, "month": "2026-09", "amount": "10" });
    let refused = two
        .asks(&two.both, "sales.set_target", target("south@acme.test"))
        .await
        .expect_err("somebody of south alone");
    assert_eq!(refused.code, "sales.no_such_person");
    assert_eq!(refused.field.as_deref(), Some("person"));
    two.asks(&two.both, "sales.set_target", target("the@acme.test"))
        .await?;
    let offered = two
        .asks(&two.both, "sales.salespeople", json!({ "target": true }))
        .await?;
    let mut offered: Vec<&str> = offered["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["email"].as_str())
        .collect();
    offered.sort_unstable();
    assert_eq!(offered, ["the-south@acme.test", "the@acme.test"]);
    Ok(())
}

/// A workspace of the version before: its teams on records and its targets
/// have no company. The upgrade gives each its record's, and a target the
/// company its person sold in that month, or is in.
#[tokio::test]
async fn a_row_from_before_is_given_its_company() -> Result<()> {
    let two = two().await?;
    let handle = &two.world.handle;
    let north = two.team("North").await?;
    let quote = two.quote(&two.south).await?;
    let order = two.order(&two.south).await?;
    let lead = two.lead().await?;
    let own = two.quote(&two.first).await?;
    let sold = two.order(&two.both).await?;
    let mut old = format!(
        "REMOVE FIELD company ON sales_team_on;
         REMOVE FIELD company ON sales_target;
         DEFINE TABLE OVERWRITE sales_team_on SCHEMAFULL PERMISSIONS FOR select FULL;
         DEFINE TABLE OVERWRITE sales_target SCHEMAFULL PERMISSIONS FOR select FULL;
         DEFINE INDEX OVERWRITE sales_team_on_one ON sales_team_on FIELDS kind, document UNIQUE;
         DEFINE INDEX OVERWRITE sales_target_one ON sales_target FIELDS person, month UNIQUE;
         UPDATE type::record('sales_order', '{sold}') SET state = 'confirmed',
             confirmed_on = '2026-07-15', version = version + 1;"
    );
    for (kind, document) in [
        ("quote", quote.as_str()),
        ("order", &order),
        ("lead", &lead),
        ("quote", &own),
        ("deal", "gone"),
    ] {
        old.push_str(&format!(
            "CREATE type::record('sales_team_on', ['{kind}', '{document}']) SET
                 kind = '{kind}', document = '{document}',
                 team = type::record('sales_team', '{north}');"
        ));
    }
    for (email, month) in [
        ("south@acme.test", "2026-07"),
        ("the-south@acme.test", "2026-07"),
        ("the-south@acme.test", "2026-08"),
        ("the@acme.test", "2026-08"),
    ] {
        old.push_str(&format!(
            "LET $who = (SELECT VALUE id FROM app_user WHERE email = '{email}')[0];
             CREATE type::record('sales_target', [record::id($who), '{month}']) SET
                 person = $who, month = '{month}', amount = 5dec;"
        ));
    }
    old.push_str("UPDATE _schema_version:sales SET version = 21, fingerprint = NONE;");
    done(handle, &old).await?;
    xlarge_module_sales::migrate(handle).await?;
    let mut given: Vec<String> = rows(
        handle,
        "RETURN array::concat(
            (SELECT VALUE string::concat(kind, ' ', record::id(company)) FROM sales_team_on),
            (SELECT VALUE string::concat(person.email, ' ', month, ' ', record::id(company))
                FROM sales_target))",
    )
    .await?
    .iter()
    .map(|row| row.as_str().expect("words").to_string())
    .collect();
    given.sort();
    assert_eq!(
        given,
        [
            "deal the",
            "lead south",
            "order south",
            "quote south",
            "quote the",
            "south@acme.test 2026-07 south",
            "the-south@acme.test 2026-07 the",
            "the-south@acme.test 2026-08 the",
            "the@acme.test 2026-08 the",
        ]
    );
    // The row keeps its place: it is written over, not beside.
    let again = json!({ "person": "south@acme.test", "month": "2026-07", "amount": "7" });
    two.asks(&two.south, "sales.set_target", again).await?;
    let put = json!({ "kind": "lead", "id": lead, "team": null });
    two.asks(&two.south, "sales.assign_team", put).await?;
    let kept = rows(
        handle,
        "RETURN [count(SELECT id FROM sales_team_on), count(SELECT id FROM sales_target)]",
    )
    .await?;
    assert_eq!(kept, [4, 4]);
    Ok(())
}
