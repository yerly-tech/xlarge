//! How a document's amounts are shared out is its company's (spec 189). The
//! posting run reads the shares of the company whose books it writes.

use serde_json::{Value, json};
use xlarge_module_accounting::{actions, intake, posting};
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::NewInvoice;
use xlarge_platform::books::kind;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;

use crate::analytic::{World, has, of, portions, ready};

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

struct Two {
    world: World,
    registry: Registry,
    first: Ctx,
    south: Ctx,
    both: Ctx,
    server: Ctx,
    alpha: String,
    beta: String,
}

async fn two() -> Result<Two> {
    let world = ready().await?;
    done(&world.handle, "CREATE company:south SET name = 'South'").await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "accounting", None, None).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    registry.about(actions::SUBJECTS)?;
    registry.say_write_companies(&actions::COMPANIES)?;
    let first = member(&world.db, &world.handle, &["the"]).await?;
    let south = member(&world.db, &world.handle, &["south"]).await?;
    let both = member(&world.db, &world.handle, &["the", "south"]).await?;
    let server = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    let plan = registry
        .call(
            &first,
            "accounting.add_analytic_plan",
            json!({ "code": "PROJ", "name": "Projects" }),
        )
        .await?;
    let mut opened = Vec::new();
    for code in ["ALPHA", "BETA"] {
        let input = json!({ "plan": plan["id"], "code": code, "name": code });
        let account = registry
            .call(&first, "accounting.add_analytic_account", input)
            .await?;
        opened.push(account["id"].as_str().expect("an id").to_string());
    }
    Ok(Two {
        world,
        registry,
        first,
        south,
        both,
        server,
        beta: opened.remove(1),
        alpha: opened.remove(0),
    })
}

impl Two {
    async fn draft(&self, who: &Ctx) -> Result<String> {
        let input = NewInvoice {
            partner: self.world.customer.clone(),
            currency: None,
            payment_days: None,
            note: None,
        };
        Ok(invoices::create(who, input).await?.row.id)
    }

    /// What sharing this document out answers, with the document and the new
    /// row's own id taken out.
    async fn shares(&self, who: &Ctx, document: &str, account: &str) -> String {
        let input = json!({ "document": document, "baseKurus": 10_000, "account": account });
        match self
            .registry
            .call(who, "accounting.set_distribution", input)
            .await
        {
            Ok(mut answer) => {
                answer["id"] = Value::Null;
                answer.to_string().replace(document, "*")
            }
            Err(err) => format!("{} {} {:?}", err.status, err.code, err.field),
        }
    }
}

#[tokio::test]
async fn a_distribution_is_its_document_s_company_s() -> Result<()> {
    let two = two().await?;
    let document = format!("invoice:{}", two.draft(&two.south).await?);
    two.shares(&two.south, &document, &two.beta).await;
    let theirs = two.shares(&two.first, &document, &two.alpha).await;
    let nobodys = two.shares(&two.first, "invoice:nobody", &two.alpha).await;
    assert_eq!(theirs, nobodys);
    // The books name a part of a document after its id: the cost of a bill, a
    // category of a claim. It is the document's company's all the same.
    let id = document.trim_start_matches("invoice:");
    // A record of the first company called by a word of that name answers
    // nothing for it.
    let own = two.draft(&two.first).await?;
    let word = format!(
        "INSERT INTO invoice (SELECT *, type::record('invoice', 'return') AS id
             FROM type::record('invoice', '{own}'));"
    );
    done(&two.world.handle, &word).await?;
    for part in [format!("{document}:cost"), format!("closing:return:{id}:0")] {
        two.shares(&two.both, &part, &two.beta).await;
        let of = "SELECT VALUE record::id(company) FROM analytic_distribution WHERE document = ";
        let of = rows(&two.world.handle, &format!("{of}'{part}'")).await?;
        assert_eq!(of, ["south"], "{part}");
    }
    let seen = "SELECT VALUE shares[0].account.code FROM analytic_distribution
                WHERE document = $document";
    let seen = seen.replace("$document", &format!("'{document}'"));
    let of_south = rows(&two.south.handle().company_read(), &seen).await?;
    assert_eq!(of_south, ["BETA"], "another company shared it out again");
    let due = json!({ "document": document, "kind": kind::EXPENSE_CLAIM, "day": "2026-09-30",
                      "reference": "EXP-1", "amount": "120.00", "vat": "20.00", "account": "770",
                      "company": "south" });
    intake::keep(&two.server, &due).await?;
    posting::run(&two.server).await?;
    let written = portions(&two.world.handle, &document).await?;
    assert_eq!(of(&written, "770").len(), 1);
    assert!(has(of(&written, "770"), &two.beta, 10_000), "{written:?}");
    // Somebody of both, working in the first company, writes over it.
    two.shares(&two.both, &document, &two.alpha).await;
    let of_south = rows(&two.south.handle().company_read(), &seen).await?;
    assert_eq!(of_south, ["ALPHA"]);
    Ok(())
}

/// A workspace of the version before: its distributions have no company. The
/// upgrade gives each its document's, once.
#[tokio::test]
async fn a_distribution_from_before_is_given_its_document_s_company() -> Result<()> {
    let two = two().await?;
    let handle = &two.world.handle;
    let of_south = two.draft(&two.south).await?;
    let own = two.draft(&two.first).await?;
    let due = json!({ "document": "receipt:one", "kind": kind::RECEIPT_STOCK, "day": "2026-09-30",
                      "reference": "R-1", "amount": "120.00", "company": "south" });
    intake::keep(&two.server, &due).await?;
    let mut old = String::from(
        "REMOVE FIELD company ON analytic_distribution;
         DEFINE TABLE OVERWRITE analytic_distribution SCHEMAFULL PERMISSIONS FOR select FULL;
         DEFINE INDEX OVERWRITE analytic_distribution_line ON analytic_distribution
             FIELDS document, line UNIQUE;",
    );
    for document in [
        &format!("invoice:{of_south}"),
        &format!("invoice:{own}"),
        &format!("supplier_invoice:{of_south}:cost"),
        &format!("closing:return:{of_south}:0"),
        "invoice:gone",
        "receipt:one",
        "bill:1",
    ] {
        old.push_str(&format!(
            "CREATE analytic_distribution SET document = '{document}', line = '1',
                 base_kurus = 1, shares = [{{ percent: 100dec,
                     account: type::record('analytic_account', '{}') }}];",
            two.alpha
        ));
    }
    old.push_str("UPDATE _schema_version:accounting SET version = 41, fingerprint = NONE;");
    done(handle, &old).await?;
    xlarge_module_accounting::migrate(handle).await?;
    let mut given: Vec<String> = rows(
        handle,
        "SELECT VALUE string::concat(document, ' ', record::id(company))
         FROM analytic_distribution",
    )
    .await?
    .iter()
    .map(|row| row.as_str().expect("words").to_string())
    .collect();
    given.sort();
    let mut wanted = vec![
        "bill:1 the".to_string(),
        "invoice:gone the".to_string(),
        "receipt:one south".to_string(),
        format!("invoice:{of_south} south"),
        format!("invoice:{own} the"),
        format!("supplier_invoice:{of_south}:cost south"),
        format!("closing:return:{of_south}:0 south"),
    ];
    wanted.sort();
    assert_eq!(given, wanted);
    Ok(())
}
