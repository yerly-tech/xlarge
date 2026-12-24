//! A missing country is the only way the old seeds still run. `tr` loads
//! the chart, the rates and the export position through the doors that
//! already exist, and a second load adds nothing.

use rust_decimal::Decimal;
use xlarge_module_accounting::published::LEN;
use xlarge_module_country::package::{self, STATEMENTS};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

const RATES: [&str; 8] = [
    "KDV0", "KDV0A", "KDV1", "KDV10", "KDV10A", "KDV1A", "KDV20", "KDV20A",
];

async fn open(key: &str, base_currency: Option<&str>) -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: base_currency.map(str::to_string),
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_sales::migrate(&handle).await?;
    xlarge_module_sales::extend(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_country::migrate(&handle).await?;
    xlarge_module_country::extend(&handle).await?;
    Ok((db, handle))
}

async fn count(handle: &Handle, table: &str) -> Result<i64> {
    let mut response = handle
        .conn()
        .query(format!("SELECT count() FROM {table} GROUP ALL"))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .first()
        .and_then(|row| row.get("count"))
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0))
}

async fn rate_codes(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE code FROM tax ORDER BY code")
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn chart(handle: &Handle) -> Result<Vec<serde_json::Value>> {
    let mut response = handle
        .conn()
        .query("SELECT code, name FROM account ORDER BY code")
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn exemption(handle: &Handle) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE exemption_code FROM type::record('fiscal_position', 'export')")
        .await
        .map_err(AppError::from)?;
    let found: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next().flatten())
}

#[test]
fn the_package_names_the_statements_the_ledger_already_computes() {
    let names: Vec<&str> = xlarge_module_accounting::actions::definitions()
        .iter()
        .map(|definition| definition.name)
        .collect();
    for statement in STATEMENTS {
        assert!(names.contains(&statement), "{statement}");
    }
}

/// No country: the chart, the rates and the export position still arrive
/// from the seeds that always sowed them.
#[tokio::test]
async fn a_missing_country_still_runs_the_old_seeds() -> Result<()> {
    let (_db, handle) = open("plain", None).await?;
    assert_eq!(xlarge_platform::country::chosen(&handle).await?, None);

    xlarge_module_accounting::seed(&handle).await?;
    xlarge_module_tax::seed(&handle).await?;
    xlarge_module_invoice::seed(&handle).await?;

    assert_eq!(
        count(&handle, "account").await?,
        i64::try_from(LEN).expect("fits")
    );
    assert_eq!(rate_codes(&handle).await?, RATES);
    assert_eq!(exemption(&handle).await?.as_deref(), Some("301"));
    Ok(())
}

/// `tr` moves those three loads onto the package. The old seeds add nothing,
/// and loading the package again adds nothing either.
#[tokio::test]
async fn tr_loads_the_package_and_a_second_load_adds_nothing() -> Result<()> {
    let (db, handle) = open("chosen", None).await?;
    let platform = db.platform().await?;
    let refused = tenant::set_country(&platform, "chosen", "de")
        .await
        .expect_err("de");
    assert_eq!(refused.code, "country.unknown");
    assert_eq!(tenant::get(&db, "chosen").await?.country, None);
    let refused = xlarge_platform::country::remember(&handle, "de")
        .await
        .expect_err("de");
    assert_eq!(refused.code, "country.unknown");
    assert_eq!(xlarge_platform::country::chosen(&handle).await?, None);

    let tenant = tenant::set_country(&platform, "chosen", " tr ").await?;
    assert_eq!(tenant.country.as_deref(), Some("tr"));
    assert_eq!(
        xlarge_platform::country::remember(&handle, "TR").await?,
        "tr"
    );
    assert_eq!(
        xlarge_platform::country::chosen(&handle).await?.as_deref(),
        Some("tr")
    );

    xlarge_module_accounting::seed(&handle).await?;
    assert_eq!(xlarge_module_tax::seed(&handle).await?, None);
    xlarge_module_invoice::seed(&handle).await?;
    assert_eq!(count(&handle, "account").await?, 0);
    assert_eq!(count(&handle, "tax").await?, 0);
    assert_eq!(exemption(&handle).await?, None);

    let first = package::apply(&handle).await?;
    assert_eq!(first.chart_added, LEN);
    assert_eq!(first.chart_total, LEN);
    assert_eq!(first.taxes_added, 8);
    assert!(first.fiscal);
    assert_eq!(
        count(&handle, "account").await?,
        i64::try_from(LEN).expect("fits")
    );
    assert_eq!(rate_codes(&handle).await?, RATES);
    assert_eq!(exemption(&handle).await?.as_deref(), Some("301"));

    let again = package::apply(&handle).await?;
    assert_eq!(again.chart_added, 0);
    assert_eq!(again.taxes_added, 0);
    assert!(again.fiscal);
    assert_eq!(
        count(&handle, "account").await?,
        i64::try_from(LEN).expect("fits")
    );
    assert_eq!(exemption(&handle).await?.as_deref(), Some("301"));
    Ok(())
}

// turkish-on-purpose: The official source's own name is measured here.
/// The screen's choose stores `tr` and loads the package in that same call.
/// The chart, the rates, the export position and the GİB rows are asserted
/// through `country.choose`. Choosing `tr` again adds nothing already stored.
#[tokio::test]
async fn choosing_tr_on_the_screen_loads_the_package() -> Result<()> {
    let (db, handle) = open("screen", None).await?;
    xlarge_platform::entitlement::grant(&db, "screen", "country", None, None).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@screen.test".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@screen.test", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "screen", &grant.token).await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_country::actions::definitions())?;

    assert_eq!(count(&handle, "account").await?, 0);
    assert_eq!(count(&handle, "tax").await?, 0);
    assert_eq!(exemption(&handle).await?, None);
    assert_eq!(count(&handle, "country_exemption").await?, 0);
    assert_eq!(count(&handle, "invoice_withholding").await?, 0);

    let chosen = registry
        .call(&ctx, "country.choose", serde_json::json!({"country": "tr"}))
        .await?;
    assert_eq!(chosen["country"], "tr");
    assert_eq!(
        xlarge_platform::country::chosen(&handle).await?.as_deref(),
        Some("tr")
    );
    let list = xlarge_module_country::gib::list();
    assert_eq!(
        count(&handle, "account").await?,
        i64::try_from(LEN).expect("fits")
    );
    assert_eq!(rate_codes(&handle).await?, RATES);
    assert_eq!(exemption(&handle).await?.as_deref(), Some("301"));
    assert_eq!(
        count(&handle, "country_exemption").await?,
        i64::try_from(list.exemptions.len()).expect("fits")
    );
    assert_eq!(
        count(&handle, "invoice_withholding").await?,
        i64::try_from(list.withholdings.len()).expect("fits")
    );

    let again = registry
        .call(
            &ctx,
            "country.choose",
            serde_json::json!({"country": " tr "}),
        )
        .await?;
    assert_eq!(again["country"], "tr");
    assert_eq!(
        count(&handle, "country_exemption").await?,
        i64::try_from(list.exemptions.len()).expect("fits")
    );
    assert_eq!(
        count(&handle, "invoice_withholding").await?,
        i64::try_from(list.withholdings.len()).expect("fits")
    );
    Ok(())
}

/// A book that already exists, in a currency other than TRY, is marked `tr`.
/// The mark writes the choice. It does not rename `100`, does not remove
/// `120.01`, and does not change a rate or the export position. Loading the
/// package afterwards adds nothing that is already there.
#[tokio::test]
async fn an_existing_book_is_marked_tr_and_keeps_its_chart() -> Result<()> {
    let (db, handle) = open("kept", Some("EUR")).await?;
    let before = tenant::get(&db, "kept").await?;
    assert_eq!(before.base_currency, "EUR");
    assert_eq!(before.country, None);

    xlarge_module_accounting::seed(&handle).await?;
    xlarge_module_tax::seed(&handle).await?;
    xlarge_module_invoice::seed(&handle).await?;
    handle
        .guarded("UPDATE account SET name = $name, version = version + 1 WHERE code = $code")
        .bind("name", "Cash desk")
        .bind("code", "100")
        .run()
        .await?;
    handle
        .guarded("CREATE account SET code = $code, name = $name, kind = $kind")
        .bind("code", "120.01")
        .bind("name", "Sub account")
        .bind("kind", "asset")
        .run()
        .await?;

    let before_chart = chart(&handle).await?;
    let before_rates = rate_codes(&handle).await?;
    let before_exemption = exemption(&handle).await?;
    assert_eq!(
        count(&handle, "account").await?,
        i64::try_from(LEN).expect("fits") + 1
    );
    assert!(before_chart.iter().any(|row| {
        row.get("code").and_then(serde_json::Value::as_str) == Some("100")
            && row.get("name").and_then(serde_json::Value::as_str) == Some("Cash desk")
    }));
    assert!(before_chart.iter().any(|row| {
        row.get("code").and_then(serde_json::Value::as_str) == Some("120.01")
            && row.get("name").and_then(serde_json::Value::as_str) == Some("Sub account")
    }));
    assert_eq!(before_rates, RATES);
    assert_eq!(before_exemption.as_deref(), Some("301"));

    assert!(xlarge_platform::country::mark_existing(&db, &handle, "kept").await?);
    let marked = tenant::get(&db, "kept").await?;
    assert_eq!(marked.country.as_deref(), Some("tr"));
    assert_eq!(marked.base_currency, "EUR");
    assert_eq!(marked.version, before.version + 1);
    assert_eq!(
        xlarge_platform::country::chosen(&handle).await?.as_deref(),
        Some("tr")
    );
    assert_eq!(chart(&handle).await?, before_chart);
    assert_eq!(rate_codes(&handle).await?, before_rates);
    assert_eq!(exemption(&handle).await?, before_exemption);

    assert!(!xlarge_platform::country::mark_existing(&db, &handle, "kept").await?);
    assert_eq!(tenant::get(&db, "kept").await?.version, marked.version);

    let again = package::apply(&handle).await?;
    assert_eq!(again.chart_added, 0);
    assert_eq!(again.taxes_added, 0);
    assert!(again.fiscal);
    assert_eq!(chart(&handle).await?, before_chart);
    assert_eq!(exemption(&handle).await?.as_deref(), Some("301"));
    Ok(())
}

// turkish-on-purpose: The list's official title is checked verbatim.
/// GİB UBL-TR Kod Listeleri V1.43 (file date 2026-07-27, in force 2026-09-14).
/// 301 and 233 are the list's own rows. 601 withholds 4/10. 339 is on page
/// 11/22 of this version, so the package keeps it. A second load adds nothing.
#[tokio::test]
async fn tr_copies_the_gib_list_and_a_second_load_adds_nothing() -> Result<()> {
    let (_db, handle) = open("listed", None).await?;
    xlarge_platform::country::remember(&handle, "tr").await?;

    let first = package::apply(&handle).await?;
    let list = xlarge_module_country::gib::list();
    assert_eq!(first.exemptions_added, list.exemptions.len());
    assert_eq!(first.withholdings_added, list.withholdings.len());
    assert_eq!(
        count(&handle, "country_exemption").await?,
        i64::try_from(list.exemptions.len()).expect("fits")
    );
    assert_eq!(
        count(&handle, "invoice_withholding").await?,
        i64::try_from(list.withholdings.len()).expect("fits")
    );

    // turkish-on-purpose: The assertion compares the official source row verbatim.
    assert_eq!(
        exemption_row(&handle, "tam", "301").await?.as_deref(),
        Some("11/1-a Mal İhracatı")
    );
    // turkish-on-purpose: The assertion compares the official source row verbatim.
    assert_eq!(
        exemption_row(&handle, "kismi", "233").await?.as_deref(),
        Some(
            "2942 Sayılı Kamulaştırma Kanunu Kapsamında Taşınmazların Kamulaştırmayı Yapan Devlet ve Kamu Tüzel Kişilerine Devri"
        )
    );
    // turkish-on-purpose: The assertion compares the official source row verbatim.
    assert_eq!(
        exemption_row(&handle, "tam", "339").await?.as_deref(),
        Some(
            "İmalat Sanayii ile Turizme Yönelik Yatırım Teşvik Belgesi Kapsamındaki İnşaat İşlerine İlişkin Teslim ve Hizmetler"
        )
    );
    let (name, fraction) = withholding_row(&handle, "601").await?;
    // turkish-on-purpose: The assertion compares the official source row verbatim.
    assert_eq!(
        name,
        "Yapim İşleri İle Bu İşlerle Birlikte İfa Edilen Mühendislik-Mimarlik Ve Etüt-Proje Hizmetleri"
    );
    assert_eq!(
        fraction.parse::<Decimal>().expect("fraction"),
        Decimal::new(4, 1)
    );

    let again = package::apply(&handle).await?;
    assert_eq!(again.exemptions_added, 0);
    assert_eq!(again.withholdings_added, 0);

    // A stored code stays. There is no action that deletes one, and a
    // query may not either.
    let err = handle
        .conn()
        .query("DELETE country_exemption WHERE list = 'tam' AND code = '301'")
        .await
        .map_err(AppError::from)
        .and_then(|response| response.check().map(|_| ()).map_err(AppError::from))
        .expect_err("a stored exemption stays");
    assert_eq!(err.code, "country.exemption_kept");
    // turkish-on-purpose: The assertion compares the official source row verbatim.
    assert_eq!(
        exemption_row(&handle, "tam", "301").await?.as_deref(),
        Some("11/1-a Mal İhracatı")
    );
    assert_eq!(
        count(&handle, "country_exemption").await?,
        i64::try_from(list.exemptions.len()).expect("fits")
    );
    assert_eq!(
        count(&handle, "invoice_withholding").await?,
        i64::try_from(list.withholdings.len()).expect("fits")
    );
    Ok(())
}

#[tokio::test]
async fn only_compiled_country_packages_supply_exemption_codes() -> Result<()> {
    let (_db, handle) = open("official", None).await?;
    xlarge_platform::country::remember(&handle, "tr").await?;
    package::apply(&handle).await?;

    let official = xlarge_module_invoice::fiscal::save(
        &handle,
        xlarge_module_invoice::fiscal::PositionInput {
            id: None,
            version: None,
            name: "Partial exemption".into(),
            country: None,
            abroad: Some(false),
            exemption_code: Some(Some("233".into())),
            archived: None,
        },
    )
    .await?;
    assert_eq!(official.exemption_code.as_deref(), Some("233"));

    let invented = xlarge_module_invoice::fiscal::save(
        &handle,
        xlarge_module_invoice::fiscal::PositionInput {
            id: None,
            version: None,
            name: "Invented exemption".into(),
            country: None,
            abroad: Some(false),
            exemption_code: Some(Some("999".into())),
            archived: None,
        },
    )
    .await
    .expect_err("a three-digit code outside the package is not official");
    assert_eq!(invented.code, "invoice.not_an_exemption");

    // 555 is on the list beside the exemptions, so a position may name it.
    // 308 and 339 are on the list too, and are for an invoice under an
    // investment incentive certificate only: a position is not given one.
    let input = |name: &str, code: &str| xlarge_module_invoice::fiscal::PositionInput {
        id: None,
        version: None,
        name: name.into(),
        country: None,
        abroad: Some(false),
        exemption_code: Some(Some(code.into())),
        archived: None,
    };
    let fixed = xlarge_module_invoice::fiscal::save(&handle, input("Fixed assets", "555")).await?;
    assert_eq!(fixed.exemption_code.as_deref(), Some("555"));
    for code in ["308", "339"] {
        let refused = xlarge_module_invoice::fiscal::save(&handle, input("Incentive", code))
            .await
            .expect_err("no incentive certificate");
        assert_eq!(refused.code, "invoice.only_for_incentive");
        let refused = xlarge_module_invoice::fiscal::map_tax(
            &handle,
            xlarge_module_invoice::fiscal::TaxMapInput {
                position: fixed.id.clone(),
                from_code: "KDV20".into(),
                to_code: "KDV0".into(),
                exemption_code: Some(Some(code.into())),
            },
        )
        .await
        .expect_err("no incentive certificate");
        assert_eq!(refused.code, "invoice.only_for_incentive");
    }

    let uploaded = xlarge_platform::country::remember(&handle, "workspace")
        .await
        .expect_err("a workspace cannot name its own country package");
    assert_eq!(uploaded.code, "country.unknown");
    Ok(())
}

/// Two loads at once both finish, and each code is stored once. The check
/// and the insert used to be two statements: both loads passed the check,
/// the unique index refused the second insert, and that error stopped the
/// rest of that list.
#[tokio::test(flavor = "current_thread")]
async fn two_loads_at_once_keep_every_gib_code() -> Result<()> {
    let list = xlarge_module_country::gib::list();
    for round in 0..3 {
        let key = format!("race{round}");
        let (db, handle) = open(&key, None).await?;
        xlarge_platform::country::remember(&handle, "tr").await?;
        let id = xlarge_platform::db::TenantId::parse(&key)?;
        let mut tasks = Vec::new();
        for _ in 0..2 {
            let own = db.tenant(&id).await?.own_session().await?;
            tasks.push(tokio::spawn(async move {
                xlarge_module_country::gib::load_exemptions(&own).await
            }));
        }
        for task in tasks {
            task.await.expect("a load panicked")?;
        }
        assert_eq!(
            count(&handle, "country_exemption").await?,
            i64::try_from(list.exemptions.len()).expect("fits"),
            "round {round}"
        );

        let mut tasks = Vec::new();
        for _ in 0..2 {
            let own = db.tenant(&id).await?.own_session().await?;
            let rows: Vec<_> = list
                .withholdings
                .iter()
                .map(|row| xlarge_module_invoice::published::WithholdingToLoad {
                    code: row.code.clone(),
                    name: row.name.clone(),
                    fraction: row.fraction,
                })
                .collect();
            tasks.push(tokio::spawn(async move {
                xlarge_module_invoice::published::load_withholding_codes(&own, &rows).await
            }));
        }
        for task in tasks {
            task.await.expect("a load panicked")?;
        }
        assert_eq!(
            count(&handle, "invoice_withholding").await?,
            i64::try_from(list.withholdings.len()).expect("fits"),
            "round {round}"
        );
    }
    Ok(())
}

async fn exemption_row(handle: &Handle, list: &str, code: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE name FROM country_exemption WHERE list = $list AND code = $code LIMIT 1",
        )
        .bind(("list", list.to_string()))
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

async fn withholding_row(handle: &Handle, code: &str) -> Result<(String, String)> {
    let mut response = handle
        .conn()
        .query(
            "SELECT name, type::string(fraction) AS fraction FROM invoice_withholding
             WHERE code = $code LIMIT 1",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let row = rows.into_iter().next().expect("the withholding row");
    let name = row
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string();
    let fraction = row
        .get("fraction")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok((name, fraction))
}
