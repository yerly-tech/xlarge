//! Spec 204 round 3: ledger-specific adjustments and their corrections.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_accounting::ledger;
use xlarge_module_accounting::model::{
    AdjustmentLine, Closing, ExceptionGrant, LedgerKind, NewAdjustment, NewEntry, NewLine,
    Reversing,
};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    owner: Ctx,
    accountant: Ctx,
    staff: Ctx,
}

async fn acting_as(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    xlarge_platform::entitlement::grant(&db, "acme", "accounting", None, None).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    ledger::seed(&handle).await?;
    for (email, role) in [
        ("owner@example.com", Role::Owner),
        ("books@example.com", Role::Accountant),
        ("reader@example.com", Role::Staff),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
    }
    let owner = acting_as(&db, &handle, "owner@example.com").await?;
    let accountant = acting_as(&db, &handle, "books@example.com").await?;
    let staff = acting_as(&db, &handle, "reader@example.com").await?;
    Ok(World {
        handle,
        owner,
        accountant,
        staff,
    })
}

#[derive(Debug, Clone, PartialEq, Deserialize, SurrealValue)]
struct Stored {
    id: String,
    number: String,
    ledger: String,
    source: String,
    base: Option<String>,
    adjusts: Option<String>,
    reverses: Option<String>,
    posting: Option<String>,
    reason: Option<String>,
    company: String,
    lines: serde_json::Value,
    created_by: String,
    seal: Option<String>,
}

async fn stored(handle: &Handle) -> Result<Vec<Stored>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, number, ledger, source,
                 IF base = NONE THEN NONE ELSE record::id(base) END AS base,
                 IF adjusts = NONE THEN NONE ELSE record::id(adjusts) END AS adjusts,
                 IF reverses = NONE THEN NONE ELSE record::id(reverses) END AS reverses,
                 posting, reason, record::id(company) AS company, lines, created_by, seal
             FROM journal_entry ORDER BY id",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn row<'a>(rows: &'a [Stored], id: &str) -> &'a Stored {
    rows.iter().find(|row| row.id == id).expect("stored entry")
}

fn mirror<'a>(rows: &'a [Stored], base: &Stored) -> &'a Stored {
    rows.iter()
        .find(|row| row.base.as_deref() == Some(base.id.as_str()))
        .expect("TFRS base mirror")
}

async fn base(world: &World) -> Result<String> {
    let written = ledger::add_entry(
        &world.accountant,
        NewEntry {
            year_end: None,
            day: Some("2026-09-10".into()),
            description: "Invoice base".into(),
            lines: vec![
                NewLine {
                    account: "120".into(),
                    partner: None,
                    debit: Some(Decimal::new(1_001, 2)),
                    credit: None,
                    note: None,
                },
                NewLine {
                    account: "600".into(),
                    partner: None,
                    debit: None,
                    credit: Some(Decimal::new(1_001, 2)),
                    note: None,
                },
            ],
        },
    )
    .await?;
    Ok(written.id)
}

fn adjustment(id: &str, ledger: LedgerKind, key: &str) -> NewAdjustment {
    NewAdjustment {
        id: id.into(),
        ledger,
        key: key.into(),
        day: Some("2026-09-11".into()),
        reason: "IFRS classification".into(),
        lines: vec![
            AdjustmentLine {
                account: "100".into(),
                partner: None,
                debit_minor: Some(501),
                credit_minor: None,
                note: None,
            },
            AdjustmentLine {
                account: "102".into(),
                partner: None,
                debit_minor: None,
                credit_minor: Some(501),
                note: None,
            },
        ],
    }
}

fn adjustment_json(input: &NewAdjustment) -> serde_json::Value {
    serde_json::json!({
        "id": input.id,
        "ledger": input.ledger,
        "key": input.key,
        "day": input.day,
        "reason": input.reason,
        "lines": input.lines.iter().map(|line| serde_json::json!({
            "account": line.account,
            "partner": line.partner,
            "debitMinor": line.debit_minor,
            "creditMinor": line.credit_minor,
            "note": line.note,
        })).collect::<Vec<_>>(),
    })
}

/// One raw journal row with balanced lines, so only the link rule under test
/// can refuse it. `links` is the rest of the SET clause; it may name `$base`.
async fn raw_entry(world: &World, id: &str, source: &str, links: &str, base: &str) -> Result<()> {
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;
    let bank = ledger::by_code(&world.handle, "102")
        .await?
        .expect("bank")
        .id;
    let sql = format!(
        "CREATE type::record('journal_entry', $id) SET ledger = 'VUK',
             number = $number, day = '2026-09-12', period = '2026-09',
             description = 'Raw write', source = $source, journal = 'general',
             posting = $posting, {links}
             lines = [
                 {{ account: type::record('account', $cash), debit: 0dec, credit: 5.01dec }},
                 {{ account: type::record('account', $bank), debit: 5.01dec, credit: 0dec }}
             ], created_by = $by;"
    );
    world
        .handle
        .conn()
        .query(sql)
        .bind(("id", id.to_owned()))
        .bind(("number", format!("YEV-2026-{id}")))
        .bind(("source", source.to_owned()))
        .bind(("base", base.to_owned()))
        // A manual entry carries no posting key (schema: "A manual entry has none").
        .bind(("posting", (source != "manual").then(|| format!("raw:{id}"))))
        .bind(("cash", cash))
        .bind(("bank", bank))
        .bind(("by", world.accountant.principal().user.clone()))
        .await?
        .check()?;
    Ok(())
}

fn registry() -> Result<Registry> {
    let mut registry = Registry::new();
    registry.add(xlarge_module_accounting::actions::definitions())?;
    registry.about(xlarge_module_accounting::actions::SUBJECTS)?;
    Ok(registry)
}

#[tokio::test]
async fn a_tfrs_adjustment_and_its_reversal_leave_both_base_entries_untouched() -> Result<()> {
    let world = ready().await?;
    let base = base(&world).await?;
    let before = stored(&world.handle).await?;
    assert_eq!(before.len(), 2);
    let vuk_before = row(&before, &base).clone();
    let mirror_before = mirror(&before, &vuk_before).clone();

    let answer = registry()?
        .call(
            &world.accountant,
            "accounting.adjust",
            adjustment_json(&adjustment(&base, LedgerKind::TfrsIfrs, "ifrs-reclass-1")),
        )
        .await?;
    let id = answer["id"].as_str().expect("adjustment id").to_string();
    assert_eq!(answer["ledger"], "TFRS_IFRS");
    assert_eq!(answer["reason"], "IFRS classification");
    assert_eq!(answer["adjusts"], base);
    assert_eq!(answer["debit"], "5.01");
    assert_eq!(answer["credit"], "5.01");

    let once = stored(&world.handle).await?;
    assert_eq!(once.len(), 3);
    assert_eq!(row(&once, &base), &vuk_before);
    assert_eq!(mirror(&once, row(&once, &base)), &mirror_before);
    let adjusted = row(&once, &id);
    assert_eq!(adjusted.source, "adjustment");
    assert_eq!(adjusted.adjusts.as_deref(), Some(base.as_str()));
    assert_eq!(
        adjusted.posting.as_deref(),
        Some("adjustment:ifrs-reclass-1")
    );
    assert!(adjusted.seal.is_some());

    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/entry.toml"))
        .expect("valid screen");
    let control = |id: &str| {
        serde_json::json!(
            &screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("screen control")
                .properties
        )
    };
    let read = registry()?;
    for (key, allowed, reason) in [
        (&base, true, false),
        (&mirror_before.id, false, false),
        (&id, true, true),
    ] {
        let entry = read
            .call(
                &world.accountant,
                "accounting.entry",
                serde_json::json!({"id": key}),
            )
            .await?;
        let data = serde_json::json!({"entry":entry});
        for (field, expected) in [("reverse", allowed), ("reason", reason)] {
            assert_eq!(
                data.pointer(control(field)["when"].as_str().expect("visibility path")),
                Some(&serde_json::json!(expected))
            );
        }
    }
    assert_eq!(control("reason")["checks"], serde_json::json!(["required"]));
    let reversed = registry()?
        .call(
            &world.accountant,
            "accounting.reverse",
            serde_json::json!({
                "id": id,
                "day": "2026-09-12",
                "reason": "IFRS policy corrected",
            }),
        )
        .await?;
    let entry = read
        .call(
            &world.accountant,
            "accounting.entry",
            serde_json::json!({"id": id}),
        )
        .await?;
    assert_eq!(entry["reversible"], false);
    let reversal_id = reversed["id"].as_str().expect("reversal id");
    assert_eq!(reversed["ledger"], "TFRS_IFRS");
    assert_eq!(reversed["reverses"], adjusted.number);
    assert_eq!(reversed["reason"], "IFRS policy corrected");
    let after = stored(&world.handle).await?;
    assert_eq!(after.len(), 4);
    assert_eq!(row(&after, &base), &vuk_before);
    assert_eq!(mirror(&after, row(&after, &base)), &mirror_before);
    let reversal = row(&after, reversal_id);
    assert_eq!(reversal.ledger, "TFRS_IFRS");
    assert_eq!(reversal.reverses.as_deref(), Some(id.as_str()));
    assert_eq!(reversal.lines[0]["debit"], adjusted.lines[0]["credit"]);
    assert_eq!(reversal.lines[0]["credit"], adjusted.lines[0]["debit"]);

    let history = xlarge_platform::audit::all(&world.handle).await?;
    let adjustments: Vec<_> = history
        .iter()
        .filter(|entry| entry.action == "accounting.adjust")
        .collect();
    assert_eq!(adjustments.len(), 1);
    assert_eq!(adjustments[0].subject_id.as_deref(), Some(id.as_str()));
    assert_eq!(
        adjustments[0].after.as_ref().expect("after")["ledger"],
        "TFRS_IFRS"
    );
    assert!(history.iter().any(|entry| {
        entry.action == "accounting.reverse" && entry.subject_id.as_deref() == Some(reversal_id)
    }));
    assert!(
        xlarge_platform::audit::verify(&world.handle)
            .await?
            .is_whole()
    );
    Ok(())
}

#[tokio::test]
async fn retries_and_concurrent_adjustments_create_one_entry() -> Result<()> {
    let world = ready().await?;
    let base = base(&world).await?;
    let asked = adjustment(&base, LedgerKind::VUK, "vuk-reclass-1");
    let first = ledger::adjust(&world.accountant, asked.clone()).await?;
    let repeated = ledger::adjust(&world.accountant, asked).await?;
    assert_eq!(first.id, repeated.id);
    assert_eq!(stored(&world.handle).await?.len(), 3);
    assert_eq!(first.ledger, LedgerKind::VUK);
    assert_eq!(first.adjusts.as_deref(), Some(base.as_str()));

    let concurrent = adjustment(&base, LedgerKind::TfrsIfrs, "ifrs-reclass-concurrent");
    let (left, right) = tokio::join!(
        ledger::adjust(&world.accountant, concurrent.clone()),
        ledger::adjust(&world.accountant, concurrent)
    );
    let left = left?;
    let right = right?;
    assert_eq!(left.id, right.id);
    let rows = stored(&world.handle).await?;
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows.iter()
            .filter(|row| row.posting.as_deref() == Some("adjustment:ifrs-reclass-concurrent"))
            .count(),
        1
    );
    let tfrs_before = rows
        .iter()
        .filter(|row| row.ledger == "TFRS_IFRS")
        .cloned()
        .collect::<Vec<_>>();
    let reversal = ledger::reverse(
        &world.accountant,
        Reversing {
            id: first.id.clone(),
            day: Some("2026-09-12".into()),
            reason: Some("VUK correction superseded".into()),
        },
    )
    .await?;
    assert_eq!(reversal.ledger, LedgerKind::VUK);
    assert_eq!(reversal.reverses.as_deref(), Some(first.number.as_str()));
    let after = stored(&world.handle).await?;
    assert_eq!(after.len(), 5);
    let tfrs_after = after
        .iter()
        .filter(|row| row.ledger == "TFRS_IFRS")
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(tfrs_after, tfrs_before);
    // Neither the correction nor its reversal needs a mirror.
    world.handle.conn().query(
        "DEFINE EVENT refuse_pass ON ledger_backfill_active WHEN true THEN { THROW 'unexpected pass' };"
    ).await?.check()?;
    xlarge_module_accounting::migrate(&world.handle).await?;
    world
        .handle
        .conn()
        .query("REMOVE EVENT refuse_pass ON ledger_backfill_active")
        .await?
        .check()?;
    // Even an explicit repair must leave a VUK-only correction alone.
    world
        .handle
        .conn()
        .query("UPDATE _schema_version:accounting SET fingerprint = NONE")
        .await?
        .check()?;
    xlarge_module_accounting::migrate(&world.handle).await?;
    assert_eq!(stored(&world.handle).await?, after);
    Ok(())
}

#[tokio::test]
async fn adjustment_permission_is_enforced_and_refusals_write_no_audit() -> Result<()> {
    let world = ready().await?;
    let base = base(&world).await?;
    let before = xlarge_platform::audit::all(&world.handle).await?.len();
    let refused = registry()?
        .call(
            &world.staff,
            "accounting.adjust",
            adjustment_json(&adjustment(&base, LedgerKind::TfrsIfrs, "not-allowed")),
        )
        .await
        .expect_err("staff cannot adjust the ledger");
    assert_eq!(refused.code, "action.not_allowed");
    assert_eq!(stored(&world.handle).await?.len(), 2);
    let history = xlarge_platform::audit::all(&world.handle).await?;
    assert_eq!(history.len(), before);
    assert!(
        !history
            .iter()
            .any(|entry| entry.action == "accounting.adjust")
    );
    Ok(())
}

#[tokio::test]
async fn a_lock_exception_names_one_ledger_and_dual_posting_needs_both() -> Result<()> {
    let world = ready().await?;
    let base = base(&world).await?;
    ledger::close(
        &world.owner,
        Closing {
            id: "2026-09".into(),
        },
    )
    .await?;
    let grant = |ledger| ExceptionGrant {
        period: "2026-09".into(),
        ledger,
        person: "books@example.com".into(),
        until: "2099-01-01".into(),
        reason: "Late statutory correction".into(),
    };
    ledger::grant_exception(&world.owner, grant(LedgerKind::VUK)).await?;

    let refused = ledger::adjust(
        &world.accountant,
        adjustment(&base, LedgerKind::TfrsIfrs, "ifrs-closed"),
    )
    .await
    .expect_err("a VUK exception does not open TFRS");
    assert_eq!(refused.code, "accounting.period_closed");
    assert_eq!(stored(&world.handle).await?.len(), 2);

    ledger::adjust(
        &world.accountant,
        adjustment(&base, LedgerKind::VUK, "vuk-closed"),
    )
    .await?;
    assert_eq!(stored(&world.handle).await?.len(), 3);
    let paired = ledger::add_entry(
        &world.accountant,
        NewEntry {
            year_end: None,
            day: Some("2026-09-12".into()),
            description: "Needs both ledgers".into(),
            lines: vec![
                NewLine {
                    account: "100".into(),
                    partner: None,
                    debit: Some(Decimal::ONE),
                    credit: None,
                    note: None,
                },
                NewLine {
                    account: "102".into(),
                    partner: None,
                    debit: None,
                    credit: Some(Decimal::ONE),
                    note: None,
                },
            ],
        },
    )
    .await
    .expect_err("one exception does not open both ledgers");
    assert_eq!(paired.code, "accounting.period_closed");
    assert_eq!(stored(&world.handle).await?.len(), 3);

    ledger::grant_exception(&world.owner, grant(LedgerKind::TfrsIfrs)).await?;
    ledger::adjust(
        &world.accountant,
        adjustment(&base, LedgerKind::TfrsIfrs, "ifrs-closed"),
    )
    .await?;
    let exceptions = ledger::exceptions(&world.handle).await?;
    assert_eq!(exceptions.len(), 2);
    assert!(
        exceptions
            .iter()
            .any(|entry| entry.ledger == LedgerKind::VUK)
    );
    assert!(
        exceptions
            .iter()
            .any(|entry| entry.ledger == LedgerKind::TfrsIfrs)
    );
    let duplicate = ledger::grant_exception(&world.owner, grant(LedgerKind::TfrsIfrs))
        .await
        .expect_err("one grant per ledger");
    assert_eq!(duplicate.code, "accounting.exception_already_granted");
    Ok(())
}

#[tokio::test]
async fn adjustment_amounts_are_whole_minor_units_and_database_links_are_guarded() -> Result<()> {
    let world = ready().await?;
    let base = base(&world).await?;
    let fractional = serde_json::from_value::<NewAdjustment>(serde_json::json!({
        "id": base,
        "ledger": "VUK",
        "key": "fractional",
        "reason": "Not whole",
        "lines": [
            { "account": "100", "debitMinor": 1.5 },
            { "account": "102", "creditMinor": 2 }
        ]
    }));
    assert!(fractional.is_err());

    let mut unbalanced = adjustment(&base, LedgerKind::VUK, "unbalanced");
    unbalanced.lines[1].credit_minor = Some(502);
    let err = ledger::adjust(&world.accountant, unbalanced)
        .await
        .expect_err("minor units must balance");
    assert_eq!(err.code, "accounting.unbalanced");
    assert_eq!(stored(&world.handle).await?.len(), 2);

    let adjusted = ledger::adjust(
        &world.accountant,
        adjustment(&base, LedgerKind::TfrsIfrs, "guard-reversal"),
    )
    .await?;
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;
    let bank = ledger::by_code(&world.handle, "102")
        .await?
        .expect("bank")
        .id;
    let err = world
        .handle
        .conn()
        .query(
            "CREATE journal_entry:wrong_ledger_reversal SET ledger = 'VUK',
                 number = 'YEV-2026-999999', day = '2026-09-12', period = '2026-09',
                 description = 'Wrong ledger', source = 'reversal', journal = 'general',
                 reason = 'Wrong ledger', posting = 'reversal:wrong-ledger',
                 reverses = type::record('journal_entry', $adjustment),
                 lines = [
                     { account: type::record('account', $cash), debit: 0dec, credit: 5.01dec },
                     { account: type::record('account', $bank), debit: 5.01dec, credit: 0dec }
                 ], created_by = $by;",
        )
        .bind(("adjustment", adjusted.id))
        .bind(("cash", cash))
        .bind(("bank", bank))
        .bind(("by", world.accountant.principal().user.clone()))
        .await?
        .check()
        .map_err(AppError::from)
        .expect_err("a raw write cannot reverse into the other ledger");
    assert_eq!(err.code, "accounting.adjustment_reversal_same_ledger");
    Ok(())
}

#[tokio::test]
async fn migration_labels_an_old_lock_exception_vuk_without_opening_a_second_grant() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE ledger ON period_exception TYPE option<string>;
             CREATE period_exception:legacy SET period = '2026-08', person = $person,
                 until = <datetime> '2099-01-02T00:00:00Z', until_on = '2099-01-01',
                 reason = 'Legacy grant', granted_by = $owner, granted_at = time::now();
             DELETE _index_fingerprint;
             UPDATE type::record('_schema_version', 'accounting')
                 SET version = 0, fingerprint = NONE;",
        )
        .bind(("person", world.accountant.principal().user.clone()))
        .bind(("owner", world.owner.principal().user.clone()))
        .await?
        .check()?;

    xlarge_module_accounting::migrate(&world.handle).await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE ledger FROM period_exception:legacy")
        .await?;
    let stored_ledger: Option<String> = response.take(0).map_err(AppError::from)?;
    assert_eq!(stored_ledger.as_deref(), Some("VUK"));
    let duplicate = ledger::grant_exception(
        &world.owner,
        ExceptionGrant {
            period: "2026-08".into(),
            ledger: LedgerKind::VUK,
            person: "books@example.com".into(),
            until: "2099-01-01".into(),
            reason: "Must not duplicate the migrated grant".into(),
        },
    )
    .await
    .expect_err("the migrated VUK grant still counts");
    assert_eq!(duplicate.code, "accounting.exception_already_granted");
    xlarge_module_accounting::migrate(&world.handle).await?;
    assert_eq!(ledger::exceptions(&world.handle).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_raw_reversal_or_adjustment_without_its_links_is_refused() -> Result<()> {
    let world = ready().await?;
    let base = base(&world).await?;
    let before = stored(&world.handle).await?;
    let base_link = "adjusts = type::record('journal_entry', $base),";

    let err = raw_entry(&world, "no_reverses", "reversal", "reason = 'Undo',", &base)
        .await
        .expect_err("a reversal must name the entry it reverses");
    assert_eq!(err.code, "accounting.reversal_names_its_entry");

    let err = raw_entry(
        &world,
        "no_adjusts",
        "adjustment",
        "reason = 'Fix the view',",
        &base,
    )
    .await
    .expect_err("an adjustment must name its base");
    assert_eq!(err.code, "accounting.adjustment_needs_base_and_reason");

    let err = raw_entry(&world, "no_reason", "adjustment", base_link, &base)
        .await
        .expect_err("an adjustment must give its reason");
    assert_eq!(err.code, "accounting.adjustment_needs_base_and_reason");

    // A manual entry never reaches the event's third rule: the `adjusts`
    // field's own assertion refuses it first, and holds that rule.
    let err = raw_entry(&world, "manual_adjusts", "manual", base_link, &base)
        .await
        .expect_err("only an adjustment may name a base to adjust");
    assert_eq!(err.code, "db.invalid_value");
    assert_eq!(err.field.as_deref(), Some("adjusts"));

    assert_eq!(stored(&world.handle).await?, before);
    Ok(())
}

#[tokio::test]
async fn late_documents_adjust_the_requested_year_only() -> Result<()> {
    let world = ready().await?;
    world
        .owner
        .db()
        .set_clock(xlarge_platform::clock::Clock::fixed("2026-12-31T21:30:00Z").expect("instant"));
    let base = base(&world).await?;
    for (key, day, expected) in [
        ("jan", "2027-01-01", "YEV-2027-000001"),
        ("dec", "2026-12-31", "YEV-2026-000002"),
        ("next", "2027-01-02", "YEV-2027-000002"),
    ] {
        let mut input = adjustment(&base, LedgerKind::VUK, key);
        input.day = Some(day.into());
        assert_eq!(
            ledger::adjust(&world.accountant, input).await?.number,
            expected
        );
    }
    let mut december = adjustment(&base, LedgerKind::VUK, "dec-owner");
    december.day = Some("2026-12-31".into());
    let mut january = adjustment(&base, LedgerKind::VUK, "jan-accountant");
    january.day = Some("2027-01-01".into());
    let (late, opening) = tokio::join!(
        ledger::adjust(&world.owner, december),
        ledger::adjust(&world.accountant, january)
    );
    assert_eq!(late?.number, "YEV-2026-000003");
    assert_eq!(opening?.number, "YEV-2027-000003");
    let report = ledger::check_seal(
        &world.accountant,
        xlarge_module_accounting::model::SealAsk {
            journal: "general".into(),
        },
    )
    .await?;
    assert!(report.ok);
    assert_eq!(report.checked, 6);
    Ok(())
}
