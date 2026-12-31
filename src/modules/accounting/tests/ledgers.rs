//! Spec 204: legacy mirrors and new paired base postings in both ledgers.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_accounting::ledger;
use xlarge_module_accounting::model::{LedgerKind, NewEntry, NewLine, Reversing};
use xlarge_module_accounting::statements::{self, Range};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity;
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    ctx: Ctx,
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
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    ledger::seed(&handle).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    Ok(World { handle, ctx })
}

#[derive(Debug, Clone, PartialEq, Deserialize, SurrealValue)]
struct Analytic {
    account: String,
    kurus: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize, SurrealValue)]
struct StoredLine {
    account: String,
    partner: Option<String>,
    debit: Decimal,
    credit: Decimal,
    note: Option<String>,
    analytic: Option<Vec<Analytic>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, SurrealValue)]
struct StoredEntry {
    id: String,
    number: String,
    day: String,
    period: String,
    description: String,
    source: String,
    journal: String,
    ledger: String,
    base: Option<String>,
    company: String,
    posting: Option<String>,
    document: Option<String>,
    reverses: Option<String>,
    lines: Vec<StoredLine>,
    created_by: String,
    created_at: String,
    seal: Option<String>,
    seal_previous: Option<String>,
}

async fn stored(handle: &Handle) -> Result<Vec<StoredEntry>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, number, day, period, description, source,
                 journal ?? 'general' AS journal, ledger,
                 IF base = NONE THEN NONE ELSE record::id(base) END AS base,
                 record::id(company ?? type::record('company', 'the')) AS company,
                 posting, document,
                 IF reverses = NONE THEN NONE ELSE record::id(reverses) END AS reverses,
                 array::map(lines, |$line| {
                     account: record::id($line.account),
                     partner: IF $line.partner = NONE THEN NONE ELSE record::id($line.partner) END,
                     debit: $line.debit, credit: $line.credit, note: $line.note ?? NONE,
                     analytic: $line.analytic ?? NONE
                 }) AS lines,
                 created_by, <string> created_at AS created_at, seal, seal_previous
             FROM journal_entry ORDER BY id",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
}

fn entry<'a>(rows: &'a [StoredEntry], id: &str, kind: &str) -> &'a StoredEntry {
    rows.iter()
        .find(|row| row.id == id && row.ledger == kind)
        .unwrap_or_else(|| panic!("{id} in {kind}"))
}

fn mirror_of<'a>(rows: &'a [StoredEntry], vuk: &StoredEntry) -> &'a StoredEntry {
    rows.iter()
        .find(|row| row.ledger == "TFRS_IFRS" && row.base.as_deref() == Some(vuk.id.as_str()))
        .unwrap_or_else(|| panic!("mirror of {}", vuk.id))
}

fn assert_mirror(vuk: &StoredEntry, mirror: &StoredEntry) {
    assert_eq!(mirror.base.as_deref(), Some(vuk.id.as_str()));
    assert_eq!(mirror.number, vuk.number);
    assert_eq!(mirror.day, vuk.day);
    assert_eq!(mirror.period, vuk.period);
    assert_eq!(mirror.description, vuk.description);
    assert_eq!(mirror.source, vuk.source);
    assert_eq!(mirror.journal, vuk.journal);
    assert_eq!(mirror.company, vuk.company);
    assert_eq!(mirror.posting, vuk.posting);
    assert_eq!(mirror.document, vuk.document);
    assert_eq!(mirror.lines, vuk.lines);
    assert_eq!(mirror.created_by, vuk.created_by);
    assert_eq!(mirror.created_at, vuk.created_at);
    assert_eq!(mirror.seal, vuk.seal);
    assert_eq!(mirror.seal_previous, vuk.seal_previous);
}

fn days() -> Range {
    Range {
        from: Some("2026-09-01".into()),
        to: Some("2026-09-30".into()),
        ..Range::default()
    }
}

#[tokio::test]
async fn migration_backfills_repeats_and_repairs_without_changing_vuk() -> Result<()> {
    let world = ready().await?;
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;
    let bank = ledger::by_code(&world.handle, "102")
        .await?
        .expect("bank")
        .id;
    let income = ledger::by_code(&world.handle, "600")
        .await?
        .expect("income")
        .id;
    let first_seal = ledger::seal_digest(
        "",
        "SAT-2026-000001",
        "2026-09-30",
        "sales",
        "10.01",
        "legacy invoice",
    );
    let reversal_seal = ledger::seal_digest(
        &first_seal,
        "SAT-2026-000002",
        "2026-09-30",
        "sales",
        "10.01",
        "legacy invoice ↩",
    );

    world
        .handle
        .conn()
        .query(
            "REMOVE INDEX journal_entry_number ON journal_entry;
             DEFINE INDEX OVERWRITE journal_entry_number ON journal_entry FIELDS company, number UNIQUE;
             REMOVE INDEX journal_entry_posted_once ON journal_entry;
             DEFINE INDEX OVERWRITE journal_entry_posted_once ON journal_entry FIELDS posting UNIQUE;
             REMOVE INDEX journal_entry_base_once ON journal_entry;
             DEFINE FIELD OVERWRITE ledger ON journal_entry TYPE option<string>;
             CREATE type::record('company', 'subsidiary') SET name = 'Subsidiary';
             CREATE journal_entry:legacy SET
                 number = 'SAT-2026-000001', day = '2026-09-30', period = '2026-09',
                 description = 'legacy invoice', source = 'posting', journal = 'sales',
                 posting = 'invoice:legacy', document = 'invoice:legacy',
                 lines = [
                     { account: type::record('account', $cash), debit: 10.01dec, credit: 0dec },
                     { account: type::record('account', $income), debit: 0dec, credit: 10.01dec,
                       analytic: [{ account: 'project', kurus: 1001 }] }
                 ],
                 created_at = d'2026-09-30T10:00:00Z', created_by = 'owner@example.com', seal = $first_seal, seal_previous = '';
             CREATE journal_entry:legacy_reversal SET
                 number = 'SAT-2026-000002', day = '2026-09-30', period = '2026-09',
                 description = 'legacy invoice ↩', source = 'reversal', journal = 'sales',
                 posting = 'reversal:legacy', reverses = journal_entry:legacy,
                 document = 'invoice:legacy',
                 lines = [
                     { account: type::record('account', $cash), debit: 0dec, credit: 10.01dec },
                     { account: type::record('account', $income), debit: 10.01dec, credit: 0dec,
                       analytic: [{ account: 'project', kurus: 1001 }] }
                 ],
                 created_at = d'2026-09-30T11:00:00Z', created_by = 'owner@example.com', seal = $reversal_seal,
                 seal_previous = $first_seal;
             CREATE journal_entry:subsidiary SET
                 number = 'YEV-2026-000001', day = '2026-09-30', period = '2026-09',
                 description = 'subsidiary opening', source = 'manual', journal = 'general',
                 company = company:subsidiary,
                 lines = [
                     { account: type::record('account', $cash), debit: 20dec, credit: 0dec },
                     { account: type::record('account', $bank), debit: 0dec, credit: 20dec }
                 ],
                 created_by = 'owner@example.com';
             CREATE type::record('fiscal_period', '2026-09') SET state = 'closed',
                 closed_by = 'owner@example.com', closed_at = time::now();
             DELETE journal_watermark;
             DELETE _index_fingerprint;
             UPDATE type::record('_schema_version', 'accounting')
                 SET version = 0, fingerprint = NONE;",
        )
        .bind(("cash", cash.clone()))
        .bind(("bank", bank.clone()))
        .bind(("income", income.clone()))
        .bind(("first_seal", first_seal))
        .bind(("reversal_seal", reversal_seal))
        .await?
        .check()?;

    let before = serde_json::to_value(statements::trial_balance(&world.ctx, days()).await?)
        .expect("trial balance JSON");
    xlarge_module_accounting::migrate(&world.handle).await?;
    let after = serde_json::to_value(statements::trial_balance(&world.ctx, days()).await?)
        .expect("trial balance JSON");
    assert_eq!(after, before);

    let once = stored(&world.handle).await?;
    assert_eq!(once.len(), 6);
    // The upgrade seeds the old VUK journal and copies its original instants
    // to the mirrors. Neither ledger should be stamped at migration time.
    let marks: Vec<String> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE <string> newest FROM journal_watermark
             WHERE id IN [journal_watermark:['the', 'VUK', 'sales'],
                          journal_watermark:['the', 'TFRS_IFRS', 'sales']]",
        )
        .await?
        .take(0)?;
    assert_eq!(
        marks,
        vec![entry(&once, "legacy_reversal", "VUK").created_at.clone(); 2]
    );
    let listed = ledger::entries(&world.handle, Page::default()).await?;
    assert_eq!(listed.rows.len(), 3);
    assert!(listed.rows.iter().all(|row| row.ledger == LedgerKind::VUK));
    for id in ["legacy", "legacy_reversal", "subsidiary"] {
        let vuk = entry(&once, id, "VUK");
        assert_eq!(vuk.base, None);
        assert_mirror(vuk, mirror_of(&once, vuk));
    }
    let legacy_mirror = mirror_of(&once, entry(&once, "legacy", "VUK"));
    let reversal_mirror = mirror_of(&once, entry(&once, "legacy_reversal", "VUK"));
    assert_eq!(reversal_mirror.reverses, Some(legacy_mirror.id.clone()));
    assert_eq!(entry(&once, "subsidiary", "VUK").company, "subsidiary");
    assert_eq!(
        entry(&once, "legacy", "VUK").lines[1].analytic,
        Some(vec![Analytic {
            account: "project".into(),
            kurus: 1001,
        }])
    );

    xlarge_module_accounting::migrate(&world.handle).await?;
    assert_eq!(stored(&world.handle).await?, once);

    world
        .handle
        .conn()
        .query(
            "CREATE journal_entry:tfrs_adjustment SET
                 ledger = 'TFRS_IFRS', number = 'TFRS-ADJ-1',
                 day = '2026-10-01', period = '2026-10',
                 description = 'later TFRS adjustment', source = 'manual', journal = 'general',
                 posting = 'adjustment:one', document = 'invoice:legacy',
                 lines = [
                     { account: type::record('account', $cash), debit: 1.01dec, credit: 0dec },
                     { account: type::record('account', $bank), debit: 0dec, credit: 1.01dec }
                 ], created_by = 'owner@example.com';",
        )
        .bind(("cash", cash))
        .bind(("bank", bank))
        .await?
        .check()?;
    let with_adjustment = stored(&world.handle).await?;
    let adjustment = entry(&with_adjustment, "tfrs_adjustment", "TFRS_IFRS").clone();
    let removed = mirror_of(
        &with_adjustment,
        entry(&with_adjustment, "subsidiary", "VUK"),
    );
    let removed_id = removed.id.clone();

    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT journal_entry_is_kept ON TABLE journal_entry;
             DELETE type::record('journal_entry', $id);
             UPDATE type::record('_schema_version', 'accounting')
                 SET version = 0, fingerprint = NONE;",
        )
        .bind(("id", removed_id.clone()))
        .await?
        .check()?;
    xlarge_module_accounting::migrate(&world.handle).await?;
    let repaired = stored(&world.handle).await?;
    assert_eq!(repaired.len(), with_adjustment.len());
    assert_eq!(
        entry(&repaired, "tfrs_adjustment", "TFRS_IFRS"),
        &adjustment
    );
    let restored = mirror_of(&repaired, entry(&repaired, "subsidiary", "VUK"));
    // Repairing the older mirror cannot move a newer mark backwards.
    let mark: Vec<String> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE <string> newest FROM journal_watermark:['the', 'TFRS_IFRS', 'general']",
        )
        .await?
        .take(0)?;
    assert_eq!(mark, vec![adjustment.created_at]);
    assert_ne!(restored.id, removed_id);
    assert_mirror(entry(&repaired, "subsidiary", "VUK"), restored);
    assert_eq!(
        serde_json::to_value(statements::trial_balance(&world.ctx, days()).await?)
            .expect("trial balance JSON"),
        before
    );

    xlarge_module_accounting::migrate(&world.handle).await?;
    assert_eq!(stored(&world.handle).await?, repaired);
    let marker: Option<serde_json::Value> = world
        .handle
        .conn()
        .select(("ledger_backfill_active", "write"))
        .await?;
    assert_eq!(marker, None);
    Ok(())
}

fn hand(description: &str) -> NewEntry {
    NewEntry {
        year_end: None,
        day: Some("2026-09-30".into()),
        description: description.into(),
        lines: vec![
            NewLine {
                account: "100".into(),
                partner: None,
                debit: Some(Decimal::from_str_exact("10.01").expect("an amount")),
                credit: None,
                note: None,
            },
            NewLine {
                account: "102".into(),
                partner: None,
                debit: None,
                credit: Some(Decimal::from_str_exact("10.01").expect("an amount")),
                note: None,
            },
        ],
    }
}

fn assert_new_pair(vuk: &StoredEntry, mirror: &StoredEntry) {
    assert_eq!(vuk.ledger, "VUK");
    assert_eq!(vuk.base, None);
    assert_eq!(mirror.ledger, "TFRS_IFRS");
    assert_eq!(mirror.base.as_deref(), Some(vuk.id.as_str()));
    assert_eq!(mirror.day, vuk.day);
    assert_eq!(mirror.period, vuk.period);
    assert_eq!(mirror.description, vuk.description);
    assert_eq!(mirror.source, vuk.source);
    assert_eq!(mirror.journal, vuk.journal);
    assert_eq!(mirror.company, vuk.company);
    assert_eq!(mirror.posting, vuk.posting);
    assert_eq!(mirror.document, vuk.document);
    assert_eq!(mirror.lines, vuk.lines);
    assert_eq!(mirror.created_by, vuk.created_by);
    assert_eq!(mirror.created_at, vuk.created_at);
}

#[tokio::test]
async fn new_entries_and_reversals_pair_with_independent_numbers_and_seals() -> Result<()> {
    let world = ready().await?;
    let first = ledger::add_entry(&world.ctx, hand("first")).await?;
    let rows = stored(&world.handle).await?;
    assert_eq!(rows.len(), 2);
    let first_vuk = entry(&rows, &first.id, "VUK").clone();
    let first_mirror = mirror_of(&rows, &first_vuk).clone();
    assert_new_pair(&first_vuk, &first_mirror);
    assert_eq!(first_vuk.number, "YEV-2026-000001");
    assert_eq!(first_mirror.number, "YEV-2026-000001");
    let expected_first = ledger::seal_digest(
        "",
        &first_vuk.number,
        &first_vuk.day,
        &first_vuk.journal,
        "10.01",
        &first_vuk.description,
    );
    assert_eq!(first_vuk.seal.as_deref(), Some(expected_first.as_str()));
    assert_eq!(first_mirror.seal.as_deref(), Some(expected_first.as_str()));
    assert_eq!(first_vuk.seal_previous.as_deref(), Some(""));
    assert_eq!(first_mirror.seal_previous.as_deref(), Some(""));

    xlarge_platform::series::advance_to(&world.handle, "accounting.journal.tfrs_ifrs", 7).await?;
    let second = ledger::add_entry(&world.ctx, hand("second")).await?;
    let rows = stored(&world.handle).await?;
    assert_eq!(rows.len(), 4);
    let second_vuk = entry(&rows, &second.id, "VUK");
    let second_mirror = mirror_of(&rows, second_vuk);
    assert_new_pair(second_vuk, second_mirror);
    assert_eq!(second_vuk.number, "YEV-2026-000002");
    assert_eq!(second_mirror.number, "YEV-2026-000008");
    assert_eq!(second_vuk.seal_previous, first_vuk.seal);
    assert_eq!(second_mirror.seal_previous, first_mirror.seal);
    let expected_second_vuk = ledger::seal_digest(
        second_vuk.seal_previous.as_deref().unwrap_or(""),
        &second_vuk.number,
        &second_vuk.day,
        &second_vuk.journal,
        "10.01",
        &second_vuk.description,
    );
    let expected_second_mirror = ledger::seal_digest(
        second_mirror.seal_previous.as_deref().unwrap_or(""),
        &second_mirror.number,
        &second_mirror.day,
        &second_mirror.journal,
        "10.01",
        &second_mirror.description,
    );
    assert_eq!(
        second_vuk.seal.as_deref(),
        Some(expected_second_vuk.as_str())
    );
    assert_eq!(
        second_mirror.seal.as_deref(),
        Some(expected_second_mirror.as_str())
    );

    let reversal = ledger::reverse(
        &world.ctx,
        Reversing {
            id: first.id.clone(),
            day: Some("2026-09-30".into()),
            reason: Some("Correction".into()),
        },
    )
    .await?;
    let rows = stored(&world.handle).await?;
    assert_eq!(rows.len(), 6);
    let reversal_vuk = entry(&rows, &reversal.id, "VUK");
    let reversal_mirror = mirror_of(&rows, reversal_vuk);
    assert_new_pair(reversal_vuk, reversal_mirror);
    assert_eq!(reversal_vuk.number, "YEV-2026-000003");
    assert_eq!(reversal_mirror.number, "YEV-2026-000009");
    assert_eq!(reversal_vuk.reverses.as_deref(), Some(first.id.as_str()));
    assert_eq!(
        reversal_mirror.reverses.as_deref(),
        Some(first_mirror.id.as_str())
    );
    for (original, reversed) in first_vuk.lines.iter().zip(&reversal_vuk.lines) {
        assert_eq!(reversed.account, original.account);
        assert_eq!(reversed.debit, original.credit);
        assert_eq!(reversed.credit, original.debit);
    }

    world
        .handle
        .conn()
        .query(
            "CREATE type::record('fiscal_period', '2026-09') SET state = 'closed',
                 closed_by = 'owner@example.com', closed_at = time::now();",
        )
        .await?
        .check()?;
    let err = ledger::add_entry(&world.ctx, hand("closed"))
        .await
        .expect_err("a closed month refuses both ledgers");
    assert_eq!(err.code, "accounting.period_closed");
    assert_eq!(stored(&world.handle).await?.len(), 6);
    Ok(())
}

#[tokio::test]
async fn a_new_pair_after_migration_continues_both_existing_number_series() -> Result<()> {
    let world = ready().await?;
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;
    let bank = ledger::by_code(&world.handle, "102")
        .await?
        .expect("bank")
        .id;
    world
        .handle
        .conn()
        .query(
            "CREATE journal_entry:old SET ledger = 'VUK', number = 'YEV-2026-000001',
                 day = '2026-09-29', period = '2026-09', description = 'old',
                 source = 'manual', journal = 'general',
                 lines = [
                     { account: type::record('account', $cash), debit: 1dec, credit: 0dec },
                     { account: type::record('account', $bank), debit: 0dec, credit: 1dec }
                 ], created_by = 'owner@example.com';
             CREATE journal_entry:old_mirror SET ledger = 'TFRS_IFRS',
                 base = journal_entry:old, number = 'YEV-2026-000001',
                 day = '2026-09-29', period = '2026-09', description = 'old',
                 source = 'manual', journal = 'general',
                 lines = [
                     { account: type::record('account', $cash), debit: 1dec, credit: 0dec },
                     { account: type::record('account', $bank), debit: 0dec, credit: 1dec }
                 ], created_by = 'owner@example.com';",
        )
        .bind(("cash", cash))
        .bind(("bank", bank))
        .await?
        .check()?;

    ledger::add_entry(
        &world.ctx,
        NewEntry {
            day: Some("2027-01-01".into()),
            ..hand("new year")
        },
    )
    .await?;
    let written = ledger::add_entry(&world.ctx, hand("after migration")).await?;
    assert_eq!(written.number, "YEV-2026-000002");
    let rows = stored(&world.handle).await?;
    let vuk = entry(&rows, &written.id, "VUK");
    assert_eq!(mirror_of(&rows, vuk).number, "YEV-2026-000002");
    Ok(())
}

#[tokio::test]
async fn only_the_fixed_ledger_kinds_and_vuk_labelling_are_allowed() -> Result<()> {
    let world = ready().await?;
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;
    let bank = ledger::by_code(&world.handle, "102")
        .await?
        .expect("bank")
        .id;
    let invalid = world
        .handle
        .conn()
        .query(
            "CREATE journal_entry SET ledger = 'OTHER', number = 'BAD-1',
                 day = '2026-10-01', period = '2026-10', description = 'bad ledger',
                 source = 'manual', journal = 'general',
                 lines = [
                     { account: type::record('account', $cash), debit: 1dec, credit: 0dec },
                     { account: type::record('account', $bank), debit: 0dec, credit: 1dec }
                 ], created_by = 'owner@example.com';",
        )
        .bind(("cash", cash.clone()))
        .bind(("bank", bank.clone()))
        .await?
        .check();
    assert!(invalid.is_err());

    let written = world
        .handle
        .conn()
        .query(
            "CREATE journal_entry:original SET number = 'YEV-2026-000001',
                 day = '2026-10-01', period = '2026-10', description = 'ordinary entry',
                 source = 'manual', journal = 'general',
                 lines = [
                     { account: type::record('account', $cash), debit: 1dec, credit: 0dec },
                     { account: type::record('account', $bank), debit: 0dec, credit: 1dec }
                 ], created_by = 'owner@example.com'
                 RETURN VALUE record::id(id);",
        )
        .bind(("cash", cash.clone()))
        .bind(("bank", bank.clone()))
        .await?;
    written.check()?;
    let changed = world
        .handle
        .conn()
        .query("UPDATE journal_entry:original SET ledger = 'TFRS_IFRS';")
        .await?
        .check();
    assert!(changed.is_err());

    let wrong_base = world
        .handle
        .conn()
        .query(
            "CREATE journal_entry:wrong_base SET base = journal_entry:original,
                 number = 'YEV-2026-000002', day = '2026-10-01', period = '2026-10',
                 description = 'a VUK row cannot be a TFRS mirror',
                 source = 'manual', journal = 'general',
                 lines = [
                     { account: type::record('account', $cash), debit: 1dec, credit: 0dec },
                     { account: type::record('account', $bank), debit: 0dec, credit: 1dec }
                 ], created_by = 'owner@example.com';",
        )
        .bind(("cash", cash))
        .bind(("bank", bank))
        .await?
        .check();
    assert!(wrong_base.is_err());
    Ok(())
}

async fn completion(handle: &Handle) -> Result<Option<i64>> {
    Ok(handle
        .conn()
        .query("RETURN _schema_version:accounting.backfill")
        .await?
        .take(0)?)
}

#[tokio::test]
async fn an_old_server_can_post_after_the_new_one_finished() -> Result<()> {
    let world = ready().await?;
    let handle = &world.handle;
    let old = world.ctx.db().tenant_as_server(world.ctx.tenant()).await?;
    let cash = ledger::by_code(handle, "100").await?.unwrap().id;
    for number in ["rolling", "rollback", "still_running"] {
        if number == "rollback" {
            old.conn()
                .query(
                    "UPSERT _schema_version:accounting CONTENT {
                    module: 'accounting', version: 29, applied_at: time::now(), fingerprint: 'old'
                };",
                )
                .await?
                .check()?;
        }
        // An old start leaves a newer schema alone. Its post names no ledger.
        old.conn()
            .query(
                "CREATE type::record('journal_entry', $number) SET number = $number,
                day = '2026-10-01', period = '2026-10', description = 'Opening',
                source = 'manual', created_by = 'owner', lines = [
                    { account: type::record('account', $cash), debit: 1dec, credit: 0dec },
                    { account: type::record('account', $cash), debit: 0dec, credit: 1dec }
                ], created_at = d'2026-10-01T00:00:00Z';",
            )
            .bind(("cash", cash.clone()))
            .bind(("number", number))
            .await?
            .check()?;
        if number == "still_running" {
            handle
                .conn()
                .query("DEFINE EVENT cut ON ledger_backfill_active WHEN true THEN { THROW 'cut' };")
                .await?
                .check()?;
            assert!(xlarge_module_accounting::migrate(handle).await.is_err());
            assert_eq!(completion(handle).await?, None);
            handle
                .conn()
                .query("REMOVE EVENT cut ON ledger_backfill_active")
                .await?
                .check()?;
        }
        xlarge_module_accounting::migrate(handle).await?;
        let rows = stored(handle).await?;
        let base = entry(&rows, number, "VUK");
        assert_mirror(base, mirror_of(&rows, base));
        assert_eq!(completion(handle).await?, Some(1));
    }
    Ok(())
}

#[tokio::test]
async fn a_second_start_does_not_open_the_ledger_backfill() -> Result<()> {
    let world = ready().await?;
    ledger::add_entry(&world.ctx, hand("probe")).await?;
    // A computed field cannot be indexed. Poison both mirror reads and
    // the transaction that labels legacy rows, independently.
    world.handle.conn().query(
        "REMOVE INDEX journal_entry_number ON journal_entry;
         REMOVE INDEX journal_entry_posted_once ON journal_entry;
         DEFINE FIELD OVERWRITE ledger ON journal_entry COMPUTED { THROW 'ledger read' };
         DEFINE EVENT refuse_backfill ON ledger_backfill_active WHEN true THEN { THROW 'ledger touched' };"
    ).await?.check()?;
    assert!(
        world
            .handle
            .conn()
            .query("SELECT ledger FROM journal_entry")
            .await?
            .check()
            .is_err()
    );
    assert!(!xlarge_module_accounting::migrate(&world.handle).await?);
    Ok(())
}

#[tokio::test]
async fn two_servers_finish_the_same_ledger_version() -> Result<()> {
    let world = ready().await?;
    let handle = &world.handle;
    without_mirrors(&world).await?;
    let peer = world
        .ctx
        .db()
        .tenant_as_server(&TenantId::parse("acme")?)
        .await?;
    let (first, second) = tokio::join!(
        xlarge_module_accounting::migrate(handle),
        xlarge_module_accounting::migrate(&peer)
    );
    assert!(!first?);
    assert!(!second?);
    assert_eq!(stored(handle).await?.len(), 4);
    assert_eq!(completion(handle).await?, Some(1));
    Ok(())
}

async fn without_mirrors(world: &World) -> Result<()> {
    ledger::add_entry(&world.ctx, hand("first")).await?;
    ledger::add_entry(&world.ctx, hand("second")).await?;
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT journal_entry_is_kept ON TABLE journal_entry;
             DELETE journal_entry WHERE ledger = 'TFRS_IFRS';
             UPDATE _schema_version:accounting SET fingerprint = NONE;",
        )
        .await?
        .check()?;
    // Stop between the version write and the first repair, as on an upgrade.
    let module = xlarge_module_accounting::manifest()?;
    xlarge_platform::schema::apply(
        &world.handle,
        &module.key,
        module.schema_version,
        xlarge_module_accounting::SCHEMA,
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_cut_after_one_mirror_leaves_the_repair_due() -> Result<()> {
    let world = ready().await?;
    let handle = &world.handle;
    without_mirrors(&world).await?;
    handle
        .conn()
        .query(
            "DEFINE EVENT cut ON TABLE journal_entry WHEN $after.ledger = 'TFRS_IFRS' THEN {
             IF array::len((SELECT VALUE id FROM journal_entry WHERE ledger = 'TFRS_IFRS')) > 1 {
                 THROW 'cut'
             };
         };",
        )
        .await?
        .check()?;
    assert!(xlarge_module_accounting::migrate(handle).await.is_err());
    assert_eq!(stored(handle).await?.len(), 3);
    assert_eq!(completion(handle).await?, None);
    handle
        .conn()
        .query("REMOVE EVENT cut ON TABLE journal_entry")
        .await?
        .check()?;
    assert!(!xlarge_module_accounting::migrate(handle).await?);
    assert_eq!(stored(handle).await?.len(), 4);
    assert_eq!(completion(handle).await?, Some(1));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_documents_continue_both_ledgers_in_posting_order() -> Result<()> {
    let world = ready().await?;
    let december = || NewEntry {
        day: Some("2026-12-31".into()),
        ..hand("closing")
    };
    let january = || NewEntry {
        day: Some("2027-01-01".into()),
        ..hand("opening")
    };
    let ctx = &world.ctx;
    ctx.db()
        .set_clock(xlarge_platform::clock::Clock::fixed("2026-12-31T21:30:00Z").expect("instant"));
    ledger::add_entry(ctx, december()).await?;
    ledger::add_entry(ctx, january()).await?;
    let late = ledger::add_entry(ctx, december()).await?;
    assert_eq!(late.number, "YEV-2026-000002");
    for _ in 0..3 {
        let (a, b) = tokio::join!(
            ledger::add_entry(ctx, january()),
            ledger::add_entry(ctx, december())
        );
        a?;
        b?;
    }
    let rows = stored(&world.handle).await?;
    for kind in ["VUK", "TFRS_IFRS"] {
        let mut numbers = rows
            .iter()
            .filter(|row| row.ledger == kind)
            .map(|row| row.number.clone())
            .collect::<Vec<_>>();
        numbers.sort();
        let mut expected = Vec::new();
        for (year, count) in [(2026, 5), (2027, 4)] {
            for n in 1..=count {
                expected.push(format!("YEV-{year}-{n:06}"));
            }
        }
        assert_eq!(numbers, expected);
    }
    for row in rows.iter().filter(|row| row.ledger == "VUK") {
        assert_mirror(row, mirror_of(&rows, row));
    }
    let report = ledger::check_seal(
        ctx,
        xlarge_module_accounting::model::SealAsk {
            journal: "general".into(),
        },
    )
    .await?;
    assert!(report.ok);
    assert_eq!(report.checked, 9);
    Ok(())
}

#[tokio::test]
async fn late_documents_check_the_mirror_chain_too() -> Result<()> {
    let world = ready().await?;
    let entry = ledger::add_entry(&world.ctx, hand("first")).await?;
    world
        .handle
        .guarded(
            "LET $lines = (SELECT VALUE lines FROM type::record('journal_entry', $entry))[0];
         CREATE journal_entry SET ledger = 'TFRS_IFRS', number = 'YEV-2025-000007',
             day = '2025-12-31', period = '2025-12', journal = 'general', source = 'manual',
             description = 'Disconnected', lines = $lines, created_by = 'system',
             seal_previous = string::repeat('a', 64), seal = string::repeat('b', 64);",
        )
        .bind("entry", entry.id)
        .run()
        .await?;
    let report = ledger::check_seal(
        &world.ctx,
        xlarge_module_accounting::model::SealAsk {
            journal: "general".into(),
        },
    )
    .await?;
    assert!(!report.ok);
    assert_eq!(report.broken.as_deref(), Some("YEV-2025-000007"));
    Ok(())
}

async fn checked_general(world: &World) -> Result<xlarge_module_accounting::model::SealReport> {
    ledger::check_seal(
        &world.ctx,
        xlarge_module_accounting::model::SealAsk {
            journal: "general".into(),
        },
    )
    .await
}

#[tokio::test]
async fn a_recovered_journal_never_reads_an_old_entry_to_post_again() -> Result<()> {
    let world = ready().await?;
    let first = ledger::add_entry(&world.ctx, hand("before upgrade")).await?;
    let db = world.handle.conn();
    db.query("DELETE journal_watermark; DELETE number_series;")
        .await?
        .check()?;
    let second = ledger::add_entry(&world.ctx, hand("recover")).await?;
    assert_eq!(second.number, "YEV-2026-000002");
    assert!(checked_general(&world).await?.ok);

    // Make reading a historical row fail in either ledger. Both the seal
    // and the printed number used to read this column on every posting.
    db.query(
        "DEFINE FIELD OVERWRITE journal ON journal_entry COMPUTED {
        IF number = 'YEV-2026-000001' { THROW 'old entry read' };
        RETURN 'general';
    };",
    )
    .await?
    .check()?;
    assert!(
        db.query("SELECT journal FROM type::record('journal_entry', $id)")
            .bind(("id", first.id))
            .await?
            .check()
            .is_err()
    );
    let next = ledger::add_entry(&world.ctx, hand("next")).await?;
    assert_eq!(next.number, "YEV-2026-000003");
    Ok(())
}

#[tokio::test]
async fn the_check_detects_a_missing_last_entry_even_in_a_single_entry_chain() -> Result<()> {
    let world = ready().await?;
    ledger::add_entry(&world.ctx, hand("only")).await?;
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT journal_entry_is_kept ON journal_entry;
         DELETE journal_entry WHERE ledger = 'TFRS_IFRS';",
        )
        .await?
        .check()?;
    let report = checked_general(&world).await?;
    assert!(!report.ok);
    assert_eq!(report.broken.as_deref(), Some("YEV-2026-000001"));
    Ok(())
}

#[tokio::test]
async fn an_old_post_and_its_late_mirror_extend_their_own_chains() -> Result<()> {
    let world = ready().await?;
    let first = ledger::add_entry(&world.ctx, hand("first")).await?;
    let rows = stored(&world.handle).await?;
    let first = entry(&rows, &first.id, "VUK");
    let previous = first.seal.as_deref().unwrap();
    let number = "YEV-2026-000002";
    let seal = ledger::seal_digest(previous, number, &first.day, "general", "10.01", "old");
    // An older build writes only the base. Its stamp predates the first
    // entry. A new pair can commit before the next startup adds its mirror.
    world
        .handle
        .conn()
        .query(
            "CREATE journal_entry:old SET number = $number, journal = 'general',
             day = '2026-09-30', period = '2026-09', source = 'manual',
             lines = (SELECT VALUE lines FROM type::record('journal_entry', $first))[0],
             created_at = d'2026-01-01T00:00:00Z', created_by = 'owner',
             description = 'old', seal_previous = $previous, seal = $seal;",
        )
        .bind(("number", number))
        .bind(("first", first.id.clone()))
        .bind(("previous", previous.to_string()))
        .bind(("seal", seal))
        .await?
        .check()?;
    ledger::add_entry(&world.ctx, hand("before repair")).await?;
    xlarge_module_accounting::migrate(&world.handle).await?;
    ledger::add_entry(&world.ctx, hand("after repair")).await?;
    let report = checked_general(&world).await?;
    assert!(report.ok, "{report:?}");
    assert_eq!(report.checked, 4);
    let rows = stored(&world.handle).await?;
    assert_eq!(rows.len(), 8);
    let mirror = mirror_of(&rows, entry(&rows, "old", "VUK"));
    assert_eq!(mirror.number, "YEV-2026-000003");
    Ok(())
}

#[tokio::test]
async fn simultaneous_posts_extend_both_recovered_heads_across_years() -> Result<()> {
    let world = ready().await?;
    let mut earlier = hand("earlier");
    earlier.day = Some("2025-12-31".into());
    ledger::add_entry(&world.ctx, earlier.clone()).await?;
    ledger::add_entry(&world.ctx, hand("later")).await?;
    world
        .handle
        .conn()
        .query("DELETE journal_watermark; DELETE number_series;")
        .await?
        .check()?;
    let (a, b) = tokio::join!(
        ledger::add_entry(&world.ctx, hand("one")),
        ledger::add_entry(&world.ctx, earlier)
    );
    assert_eq!(a?.number, "YEV-2026-000002");
    assert_eq!(b?.number, "YEV-2025-000002");
    let report = checked_general(&world).await?;
    assert!(report.ok, "{report:?}");
    assert_eq!(report.checked, 4);
    Ok(())
}

#[tokio::test]
async fn a_counter_invalidated_during_posting_stays_due_for_recovery() -> Result<()> {
    let world = ready().await?;
    ledger::add_entry(&world.ctx, hand("first")).await?;
    let db = world.handle.conn();
    // Simulate a late mirror clearing the mark after the preliminary read.
    db.query("DEFINE EVENT invalidate ON TABLE number_series WHEN $event = 'UPDATE' AND $after.next > $before.next THEN {
        UPDATE journal_watermark SET numbered = NONE;
    }").await?.check()?;
    ledger::add_entry(&world.ctx, hand("next")).await?;
    let marks: Vec<String> = db
        .query("SELECT VALUE numbered FROM journal_watermark WHERE numbered != NONE")
        .await?
        .take(0)?;
    assert!(marks.is_empty(), "{marks:?}");
    Ok(())
}

#[tokio::test]
async fn a_missing_head_still_checks_the_last_number_against_the_links() -> Result<()> {
    let world = ready().await?;
    ledger::add_entry(&world.ctx, hand("first")).await?;
    let db = world.handle.conn();
    db.query("DELETE journal_watermark").await?.check()?;
    assert!(checked_general(&world).await?.ok);
    let last = ledger::add_entry(&world.ctx, hand("last")).await?;
    db.query(
        "UPDATE journal_watermark SET head = NONE;
        REMOVE EVENT journal_entry_is_kept ON journal_entry;
        DELETE journal_entry WHERE ledger = 'TFRS_IFRS' AND number = $number",
    )
    .bind(("number", last.number.clone()))
    .await?
    .check()?;
    let report = checked_general(&world).await?;
    assert!(!report.ok);
    assert_eq!(report.broken, Some(last.number));
    Ok(())
}
