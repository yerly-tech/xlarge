//! A workspace the build the hosted servers ran made (bce99de, 2026-11-10),
//! brought up to this one. Measured on SurrealDB 3.3.5 with the real images
//! (2026-12-04): every customer was gone from `partners.list`, because the list
//! filters `relation = 'company'`, `relation` arrived later with a `DEFAULT`,
//! and SurrealDB writes a default when a row is created and never after. About
//! ninety fields were in the same state, across the modules.
//!
//! The schema step now gives old rows a new field's default
//! (`xlarge_platform::schema`, its `defaults`). This walk is its guard: the
//! old build's schema from the fixture, a row in every table that build had,
//! this build's boot, and then every field this build gives a default checked
//! on every one of those rows. A field the next change adds to one of those
//! tables is checked here the day it is written.
#![cfg(test)]

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use xlarge_platform::schema;

/// The schema of bce99de: the platform's tenant file and every community
/// module's two files, in that build's order (see the file's own header).
const BCE99DE: &str = include_str!("../../tests/fixtures/bce99de/workspace-schema.surql");

/// Old rows this build's guards keep exactly as they were, by design, so the
/// fill leaves them without the field, and why nothing reading them is hurt.
/// `(table, field, why)`.
/// Every company check reads `company ?? type::record('company', 'the')`
/// (`xlarge_platform::company::READ_IN` and the tables' permissions).
const KEPT: [(&str, &str, &str); 6] = [
    (
        "journal_entry",
        "company",
        "a sealed entry is never changed; its company is read through READ_IN",
    ),
    (
        "journal_entry",
        "journal",
        "a sealed entry is never changed; it is read as journal ?? 'general', and an entry \
         from before the seal is outside the walk of its hash",
    ),
    (
        "stock_move",
        "company",
        "a move is append-only; its company is read through READ_IN",
    ),
    (
        "stock_move_cost",
        "company",
        "a move's cost is written once, with the move; its company is read through READ_IN",
    ),
    (
        "rfq_quote",
        "line_prices",
        "a supplier's offer is kept as it was given; it is read as line_prices ?? []",
    ),
    (
        "quality_check",
        "company",
        "a recorded check is kept as it was; its company is read through READ_IN",
    ),
];

/// Tables of the old build this walk writes no row in, and why. Each is a
/// table whose new fields this walk then cannot vouch for.
const NOT_WRITTEN: [(&str, &str); 0] = [];

/// A row for a table the generic writer below cannot make, written by hand:
/// `(table, the CONTENT object)`.
const BY_HAND: &[(&str, &str)] = &[
    (
        "alert_rule",
        "{ key: 'old', name: 'x', query: 'SELECT count() FROM partner GROUP ALL', code: 'x' }",
    ),
    (
        "appointment_type",
        "{ name: 'x', minutes: 30, capacity: 1, opens: '09:00', closes: '17:00' }",
    ),
    // Booked, so it holds its seat.
    (
        "appointment",
        "{ kind: appointment_type:old, partner: 'x', starts_at: d'2026-11-02T09:00:00Z',
           ends_at: d'2026-11-02T09:30:00Z', day: '2026-11-02', holds: 'x' }",
    ),
    // Lent to somebody else.
    (
        "approval_delegation",
        "{ lender: app_user:old,
           delegate: (CREATE ONLY app_user CONTENT { email: 'lent@example.com', name: 'Lent',
                                                     role: 'manager' } RETURN VALUE id),
           starts_on: '2026-11-01', ends_on: '2026-11-30', starts_at: d'2026-11-01T00:00:00Z',
           ends_at: d'2026-11-30T00:00:00Z', reason: 'x' }",
    ),
    // A course names its draft, and the draft its course.
    (
        "course",
        "{ code: 'C-OLD', title: 'x', draft: course_revision:old }",
    ),
    // Published, so it may be attempted.
    (
        "course_revision",
        "{ course: course:old, number: 1, published_at: d'2026-11-01T00:00:00Z' }",
    ),
    // Named by its title, not by a method.
    (
        "competence_record",
        "{ employee: employees:old, title: 'x', assessor: app_user:old, assessed_on: '2026-11-01',
           created_by: app_user:old }",
    ),
    // A line is copied while its inspection is under way; the one above is done.
    (
        "inspection_line",
        "{ inspection: (CREATE ONLY inspection CONTENT { code: 'INS-RUN', partner: partner:old,
               item: 'x', region: inspection_region:old, scheme: inspection_scheme:old,
               template: inspection_template:old, planned_on: '2026-11-01', state: 'in_progress' }
               RETURN VALUE id),
           position: 1, text: 'x', required: true }",
    ),
    (
        "inspection_photo",
        "{ line: inspection_line:old, inspection: inspection_line:old.inspection, file: 'x',
           name: 'x', checksum: 'x', taken_by: app_user:old }",
    ),
    // Paid and returned only once issued.
    (
        "invoice",
        "{ partner: partner:old, currency: 'TRY', base_currency: 'TRY', written_on: '2026-11-01',
           due_on: '2026-11-30', customer_name: 'x', created_by: app_user:old, state: 'issued' }",
    ),
    // A line goes on a draft; the invoice above is issued.
    (
        "invoice_line",
        "{ invoice: (CREATE ONLY invoice CONTENT { partner: partner:old, currency: 'TRY',
               base_currency: 'TRY', written_on: '2026-11-01', due_on: '2026-11-30',
               customer_name: 'x', created_by: app_user:old } RETURN VALUE id),
           position: 1, description: 'x', qty: 1dec, unit_price: 100dec, vat_code: 'x',
           vat_rate: 0dec }",
    ),
    // A payment takes what an issued invoice still owes: a brought invoice
    // with one line, issued.
    (
        "invoice_payment",
        "LET $draft = (CREATE ONLY invoice CONTENT { partner: partner:old, currency: 'TRY',
             base_currency: 'TRY', written_on: '2026-10-01', due_on: '2026-10-31',
             customer_name: 'x', created_by: app_user:old, brought: true } RETURN VALUE id);
         CREATE invoice_line CONTENT { invoice: $draft, position: 1, description: 'x', qty: 1dec,
             unit_price: 100dec, vat_code: 'x', vat_rate: 0dec } RETURN NONE;
         UPDATE $draft SET state = 'issued', number = 'OLD2026000000001', issued_on = '2026-10-01',
             version = version + 1 RETURN NONE;
         CREATE invoice_payment:old CONTENT { invoice: $draft, paid_on: '2026-10-05', amount: 10dec,
             method: 'cash', created_by: app_user:old } RETURN NONE;",
    ),
    (
        "posting_profile",
        "{ lines: [{ side: 'debit', amount: 'gross', account: '120' },
                   { side: 'credit', amount: 'gross', account: '600' }] }",
    ),
    // Received only once approved.
    (
        "purchase_order",
        "{ code: 'PO-OLD', partner: partner:old, currency: 'TRY', created_by: app_user:old,
           state: 'approved' }",
    ),
    // Between two shelves.
    (
        "stock_transfer",
        "{ code: 'T-OLD', from_location: stock_location:old,
           to_location: (CREATE ONLY stock_location CONTENT { code: 'SHELF-2', name: 'Shelf 2',
                                                              kind: 'internal' } RETURN VALUE id),
           by: app_user:old }",
    ),
    (
        "survey",
        "{ title: 'x', questions: [{ id: 'q1', kind: 'text', text: 'x' }], opens_on: '2026-11-01',
           closes_on: '2026-11-30', created_by: app_user:old }",
    ),
    (
        "vehicle_log",
        "{ vehicle: vehicle:old, day: '2026-11-01', kind: 'maintenance', odometer: 10, by: app_user:old }",
    ),
    // Not a category's base, which this build seeds.
    (
        "uom",
        "{ code: 'OLD', name: 'Old unit', category: 'mass', factor: 2dec }",
    ),
    // A month's lock was keyed by the month (payroll's recompute reads it).
    (
        "payroll_month",
        "CREATE payroll_month:⟨2026-09⟩ CONTENT { run: payroll_run:old } RETURN NONE;",
    ),
    // A quote is taken while its request is open.
    (
        "rfq",
        "{ code: 'RFQ-OLD', product: product:old, qty: 1dec, currency: 'TRY', state: 'open',
           created_by: app_user:old }",
    ),
    // A step is added to a draft, so not to the released one above.
    (
        "mfg_batch_procedure_step",
        "{ procedure: (CREATE ONLY mfg_batch_procedure SET code = 'P-DRAFT', name = 'x'
                       RETURN VALUE id),
           number: 1, instruction: 'x', required: true }",
    ),
    // A supplier too, so a quote may come from it.
    (
        "partner",
        "{ code: 'P-OLD', name: 'Old partner', kind: 'both' }",
    ),
    // A batch is opened only from a released procedure.
    (
        "mfg_batch_procedure",
        "{ code: 'P-OLD', name: 'x', state: 'released' }",
    ),
    // Counted in a unit; its conversion unit, when one is named, differs.
    (
        "product",
        "{ sku: 'OLD', name: 'Old product', unit: uom:old }",
    ),
    (
        "maintenance_request",
        "{ equipment: equipment:old, title: 'x' }",
    ),
    // Read by its readings, which need a meter.
    (
        "equipment",
        "{ code: 'EQ-OLD', name: 'Old instrument', meter_unit: 'hours' }",
    ),
    (
        "equipment_booking",
        "{ equipment: equipment:old, purpose: 'x', booked_by: app_user:old,
           starts_at: d'2026-11-01T09:00:00Z', ends_at: d'2026-11-01T10:00:00Z' }",
    ),
    (
        "check_point",
        "{ name: 'x', min_value: 0dec, max_value: 10dec }",
    ),
    (
        "maintenance_plan",
        "{ equipment: equipment:old, title: 'x', interval_days: 30, next_due_on: '2026-12-01' }",
    ),
    (
        "inspection_report",
        "{ inspection: inspection:old, number: 'R-OLD', revision: 0, file: 'x', digest: 'x',
           issued_by: app_user:old }",
    ),
    (
        "quality_check",
        "{ point: check_point:old, value: 5dec, min_value: 0dec, max_value: 10dec,
           passed: true, checked_by: app_user:old }",
    ),
    // One subject, the lead or the deal, never both.
    (
        "crm_activity",
        "{ lead: crm_lead:old, kind: 'call', text: 'x' }",
    ),
    (
        "journal_entry",
        "{ number: 'OLD-1', day: '2026-09-30', period: '2026-09', description: 'old',
           source: 'manual', created_by: 'x',
           lines: [{ account: account:old, debit: 10dec, credit: 0dec },
                   { account: account:old, debit: 0dec, credit: 10dec }] }",
    ),
    // Its report names a finished inspection with a conclusion.
    (
        "inspection",
        "{ code: 'INS-OLD', partner: partner:old, item: 'x', region: inspection_region:old,
           scheme: inspection_scheme:old, template: inspection_template:old,
           planned_on: '2026-11-01', state: 'done', conclusion: 'x' }",
    ),
];

/// The fixture, section by section: `(key, version, text)`.
fn sections() -> Vec<(&'static str, u32, &'static str)> {
    BCE99DE
        .split("\n-- @@ ")
        .skip(1)
        .map(|piece| {
            let (head, body) = piece.split_once('\n').unwrap_or((piece, ""));
            let (key, version) = head.split_once(' ').expect("a key and a version");
            (key, version.trim().parse().expect("a version number"), body)
        })
        .collect()
}

/// The old build's workspace, as that build left it: its tables, and none of
/// the bookkeeping this build keeps about them.
async fn a_bce99de_workspace() -> Result<(Db, xlarge_platform::db::Handle)> {
    let db = Db::in_memory().await?;
    let record = tenant::create(&db, acme()).await?;
    let handle = db.tenant_as_server(&record.id()?).await?;
    for (key, version, text) in sections() {
        if key.ends_with("__extends") {
            schema::apply_when_changed(&handle, key, text).await?;
        } else {
            schema::apply(&handle, key, version, text).await?;
        }
    }
    // That build kept no record of filled defaults — the step did not exist —
    // and wrote fingerprints of its own.
    handle
        .conn()
        .query(format!(
            "REMOVE TABLE IF EXISTS {}; UPDATE _schema_version SET fingerprint = 'bce99de';",
            schema::FILLED_TABLE
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok((db, handle))
}

/// The import module was renamed. A bce99de workspace held it under its
/// earlier key: its tables, its seed note and schema version, a person's
/// grant, and the platform's grant and app day. After this build's boot every
/// one of them is under the new key, the rows keep their ids, and the earlier
/// tables are gone (`REMOVE TABLE`, not only emptied).
#[tokio::test]
async fn a_bce99de_workspace_keeps_its_import_under_the_new_key() -> Result<()> {
    let (db, handle) = a_bce99de_workspace().await?;
    let earlier = xlarge_module_erp_import::EARLIER_KEY;
    let manifest = xlarge_module_erp_import::manifest()?;
    let now = manifest.key.as_str();
    assert!(
        sections().iter().any(|(key, _, _)| *key == earlier),
        "the fixture holds the module under its earlier key"
    );

    // What that build wrote. The fixture has only the definitions; the schema
    // version under the earlier key is the loader's.
    xlarge_platform::seed::once(&handle, earlier, || async { Ok(0) }).await?;
    handle
        .conn()
        .query(
            "CREATE type::record($link, 'kept') CONTENT {
                 kind: 'partner', external_id: 'res_partner_1',
                 record_id: 'partner:kept', fingerprint: 'f'
             };
             CREATE app_user:clerk CONTENT {
                 email: 'clerk@example.com', name: 'Clerk', role: 'staff',
                 state: 'active', added: [$grant]
             };",
        )
        .bind(("link", format!("{earlier}_link")))
        .bind(("grant", format!("{earlier}.load")))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_platform::entitlement::grant(&db, "acme", earlier, None, None).await?;
    db.platform()
        .await?
        .conn()
        .query("CREATE workspace_app SET tenant = 'acme', app = $app, since = '2026-11-01'")
        .bind(("app", earlier.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let versions = |handle: &xlarge_platform::db::Handle| {
        let handle = handle.clone();
        async move {
            let rows: Vec<serde_json::Value> = handle
                .conn()
                .query("SELECT record::id(id) AS key, version FROM _schema_version")
                .await
                .map_err(AppError::from)?
                .take(0)
                .map_err(AppError::from)?;
            Ok::<_, AppError>(rows)
        }
    };
    assert!(
        versions(&handle)
            .await?
            .iter()
            .any(|row| row["key"] == earlier),
        "the loader wrote the earlier key's schema version"
    );

    // The boot, and what it reads from the platform afterwards. No grant of the
    // community modules: a boot alone must find the module.
    crate::admin::bring_up_to_date(&handle).await?;
    crate::workspace::arrivals(&db, &handle, "acme").await?;

    let info: Option<serde_json::Value> = handle
        .conn()
        .query("INFO FOR DB")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let tables: Vec<String> = info
        .as_ref()
        .and_then(|db| db["tables"].as_object())
        .map(|tables| tables.keys().cloned().collect())
        .unwrap_or_default();
    let left: Vec<&String> = tables
        .iter()
        .filter(|table| table.starts_with(&format!("{earlier}_")))
        .collect();
    assert!(
        left.is_empty(),
        "the earlier tables are still defined: {left:?}"
    );
    assert!(
        tables.iter().any(|table| *table == format!("{now}_link")),
        "the link table is not under the new key: {tables:?}"
    );

    let link: Vec<String> = handle
        .conn()
        .query("SELECT VALUE external_id FROM type::record($link, 'kept')")
        .bind(("link", format!("{now}_link")))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(link, ["res_partner_1"], "the link row keeps its id");

    let versions = versions(&handle).await?;
    let version_of = |key: &str| {
        versions
            .iter()
            .find(|row| row["key"] == key)
            .map(|row| row["version"].clone())
    };
    assert_eq!(
        version_of(now),
        Some(serde_json::json!(manifest.schema_version)),
        "{versions:?}"
    );
    assert_eq!(version_of(earlier), None, "{versions:?}");
    assert_eq!(
        version_of(&format!("{earlier}__extends")),
        None,
        "{versions:?}"
    );

    let sown: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM _seeded")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(sown.iter().any(|key| key == now), "{sown:?}");
    assert!(!sown.iter().any(|key| key == earlier), "{sown:?}");

    let added: Vec<Option<Vec<String>>> = handle
        .conn()
        .query("SELECT VALUE added FROM app_user:clerk")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(added, [Some(vec![format!("{now}.load")])]);

    let granted: Vec<String> = xlarge_platform::entitlement::list(&db, "acme")
        .await?
        .into_iter()
        .map(|row| row.module)
        .collect();
    assert!(granted.iter().any(|key| key == now), "{granted:?}");
    assert!(!granted.iter().any(|key| key == earlier), "{granted:?}");
    let apps: Vec<String> = db
        .platform()
        .await?
        .conn()
        .query("SELECT VALUE app FROM workspace_app WHERE tenant = 'acme'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(apps, [now]);
    Ok(())
}

/// What the old database defines: each table, and the fields `INFO FOR TABLE`
/// shows for it with their definitions, a nested name written `list.*.name`.
async fn defined(
    handle: &xlarge_platform::db::Handle,
) -> Result<BTreeMap<String, BTreeMap<String, String>>> {
    let info: Option<serde_json::Value> = handle
        .conn()
        .query("INFO FOR DB")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let tables: Vec<String> = info
        .as_ref()
        .and_then(|info| info["tables"].as_object())
        .map(|tables| {
            tables
                .keys()
                .filter(|name| !name.starts_with('_'))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let mut out = BTreeMap::new();
    for table in tables {
        let info: Option<serde_json::Value> = handle
            .conn()
            .query(format!("INFO FOR TABLE {table}"))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        let fields = info
            .as_ref()
            .and_then(|info| info["fields"].as_object())
            .map(|fields| {
                fields
                    .iter()
                    .map(|(name, text)| {
                        (
                            name.replace("[*]", ".*"),
                            text.as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.insert(table, fields);
    }
    Ok(out)
}

/// The clauses of a field's definition as SurrealDB shows it.
const CLAUSES: [&str; 10] = [
    "TYPE",
    "FLEXIBLE",
    "DEFAULT",
    "READONLY",
    "VALUE",
    "ASSERT",
    "PERMISSIONS",
    "COMMENT",
    "REFERENCE",
    "COMPUTED",
];

/// One clause of a shown definition, outside quotes and brackets.
fn clause(definition: &str, word: &str) -> Option<String> {
    let chars: Vec<char> = definition.chars().collect();
    let mut depth = 0_i32;
    let mut quote: Option<char> = None;
    let mut starts = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        if let Some(q) = quote {
            if c == '\\' {
                at += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
        } else {
            match c {
                '\'' | '"' | '\u{60}' => quote = Some(c),
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                ' ' if depth == 0 => {
                    let rest: String = chars[at + 1..].iter().take(12).collect();
                    for found in CLAUSES {
                        let next = rest.chars().nth(found.len());
                        if rest.starts_with(found) && matches!(next, None | Some(' ')) {
                            starts.push((found, at + 1, at + 1 + found.len()));
                        }
                    }
                }
                _ => {}
            }
        }
        at += 1;
    }
    let (_, _, from) = starts.iter().find(|(found, _, _)| *found == word)?;
    let to = starts
        .iter()
        .find(|(_, begins, _)| begins > from)
        .map_or(chars.len(), |(_, begins, _)| *begins);
    Some(
        chars[*from..to]
            .iter()
            .collect::<String>()
            .trim()
            .to_string(),
    )
}

/// Literals a field of this type might take, most likely first.
fn candidates(kind: &str, assert: Option<&str>, written: &BTreeSet<String>) -> Vec<String> {
    let kind = kind.trim();
    let mut out = Vec::new();
    if let Some(assert) = assert {
        for word in [" IN [", " INSIDE ["] {
            if let Some(at) = assert.find(word) {
                let list = &assert[at + word.len() - 1..];
                let mut depth = 0;
                if let Some(end) = list.char_indices().find_map(|(i, c)| {
                    depth += match c {
                        '[' => 1,
                        ']' => -1,
                        _ => 0,
                    };
                    (depth == 0).then_some(i)
                }) {
                    out.push(format!("({})[0]", &list[..=end]));
                }
            }
        }
    }
    let first = kind.split('|').next().unwrap_or(kind).trim();
    if first == "string" {
        out.extend(assert.map(strings_for).unwrap_or_default());
    }
    let inner = |of: &str| {
        first
            .strip_prefix(of)
            .and_then(|rest| rest.strip_suffix('>'))
            .map(|rest| rest.split(',').next().unwrap_or(rest).trim().to_string())
    };
    if let Some(table) = inner("record<") {
        let table = table.split('|').next().unwrap_or(&table).trim().to_string();
        if written.contains(&table) {
            out.push(format!("type::record('{table}', 'old')"));
        }
        return out;
    }
    if let Some(element) = inner("array<").or_else(|| inner("set<")) {
        out.push("[]".into());
        if let Some(one) = candidates(&element, None, written).into_iter().next() {
            out.push(format!("[{one}]"));
        }
        return out;
    }
    let plain: &[&str] = match first {
        "string" => &[
            "'x'",
            "'X1'",
            "'TRY'",
            "'TR'",
            "'100'",
            "'2026-11-01'",
            "'2026-11'",
            "'10:00'",
            "'a@example.com'",
            "'https://example.com'",
            "'+905551112233'",
            "'1234567890'",
            "'ABC'",
            "'Europe/Istanbul'",
            "'tr'",
        ],
        "int" => &["1", "0", "2026", "12", "100"],
        "float" => &["1.0f", "0.0f"],
        "number" => &["1", "0"],
        "decimal" => &["1dec", "0dec", "100dec"],
        "bool" => &["false", "true"],
        "datetime" => &["d'2026-11-01T09:00:00Z'"],
        "duration" => &["1h", "1d"],
        "uuid" => &["u'0192d3a4-7c1e-7000-8000-000000000001'"],
        "object" => &["{}"],
        _ if first.starts_with('\'') || first.starts_with('"') => {
            out.push(first.to_string());
            &[]
        }
        _ => &["'x'"],
    };
    out.extend(plain.iter().map(|literal| (*literal).to_string()));
    out
}

/// Strings a field's rule names: an example of each pattern it matches, a
/// string of the length it asks for, its prefix, a value it equals.
fn strings_for(assert: &str) -> Vec<String> {
    let quoted = |text: &str| format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"));
    let mut out = Vec::new();
    for (open, close) in [("string::matches($value, '", "')"), ("$value = /", "/")] {
        let mut rest = assert;
        while let Some(at) = rest.find(open) {
            rest = &rest[at + open.len()..];
            if let Some(end) = rest.find(close) {
                out.push(quoted(&example(&rest[..end].replace("\\\\", "\\"))));
            }
        }
    }
    let number_after = |word: &str| {
        assert.find(word).and_then(|at| {
            let digits: String = assert[at + word.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse::<usize>().ok()
        })
    };
    if let Some(length) = number_after("string::len($value) = ") {
        out.push(quoted(&"a".repeat(length)));
    }
    for (open, close) in [("string::starts_with($value, '", "'"), ("$value = '", "'")] {
        if let Some(at) = assert.find(open) {
            let rest = &assert[at + open.len()..];
            if let Some(end) = rest.find(close) {
                let suffix = if open.starts_with("string::") {
                    "x"
                } else {
                    ""
                };
                out.push(quoted(&format!("{}{suffix}", &rest[..end])));
            }
        }
    }
    out
}

/// A string a simple regular expression matches: the literals, classes,
/// groups and counts the schema files use. An optional part is left out.
fn example(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut at = 0;
    let mut out = String::new();
    example_into(&chars, &mut at, &mut out);
    out
}

fn example_into(chars: &[char], at: &mut usize, out: &mut String) {
    while *at < chars.len() {
        let atom = match chars[*at] {
            ')' => return,
            '|' => {
                // The first way is enough: skip the others up to the group's end.
                let mut depth = 0;
                while *at < chars.len() {
                    match chars[*at] {
                        '\\' => *at += 1,
                        '(' => depth += 1,
                        ')' if depth == 0 => return,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    *at += 1;
                }
                return;
            }
            '^' | '$' => {
                *at += 1;
                continue;
            }
            '\\' => {
                let escaped = chars.get(*at + 1).copied().unwrap_or('x');
                *at += 2;
                if matches!(escaped, 'p' | 'P') && chars.get(*at) == Some(&'{') {
                    while *at < chars.len() && chars[*at] != '}' {
                        *at += 1;
                    }
                    *at += 1;
                }
                match escaped {
                    'd' => "1".to_string(),
                    'w' | 'p' | 'P' => "a".to_string(),
                    's' => " ".to_string(),
                    other => other.to_string(),
                }
            }
            '[' => {
                *at += 1;
                let negated = chars.get(*at) == Some(&'^');
                if negated {
                    *at += 1;
                }
                let mut first = chars.get(*at).copied().unwrap_or('a');
                if first == '\\' {
                    first = chars.get(*at + 1).copied().unwrap_or('a');
                    if first == 'd' {
                        first = '1';
                    }
                }
                while *at < chars.len() && chars[*at] != ']' {
                    if chars[*at] == '\\' {
                        *at += 1;
                    }
                    *at += 1;
                }
                *at += 1;
                if negated {
                    "x".to_string()
                } else {
                    first.to_string()
                }
            }
            '(' => {
                *at += 1;
                if chars.get(*at) == Some(&'?') && chars.get(*at + 1) == Some(&':') {
                    *at += 2;
                }
                let mut inner = String::new();
                example_into(chars, at, &mut inner);
                *at += 1;
                inner
            }
            '.' => {
                *at += 1;
                "x".to_string()
            }
            other => {
                *at += 1;
                other.to_string()
            }
        };
        let times = match chars.get(*at) {
            Some('?') | Some('*') => {
                *at += 1;
                0
            }
            Some('+') => {
                *at += 1;
                1
            }
            Some('{') => {
                let digits: String = chars[*at + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                while *at < chars.len() && chars[*at] != '}' {
                    *at += 1;
                }
                *at += 1;
                digits.parse().unwrap_or(1)
            }
            _ => 1,
        };
        for _ in 0..times {
            out.push_str(&atom);
        }
    }
}

/// The first of `literals` the field's rule takes, asked of the database; the
/// first of them when the rule cannot be asked on its own.
async fn chosen(
    handle: &xlarge_platform::db::Handle,
    literals: &[String],
    assert: Option<&str>,
) -> Option<String> {
    let first = literals.first()?.clone();
    let Some(assert) = assert else {
        return Some(first);
    };
    let rule = assert.replace("$value", "$v");
    for literal in literals {
        let asked: std::result::Result<Option<serde_json::Value>, _> = handle
            .conn()
            .query(format!("LET $v = {literal}; RETURN {rule};"))
            .await
            .and_then(|mut answer| answer.take(1));
        if let Ok(Some(serde_json::Value::Bool(true))) = asked {
            return Some(literal.clone());
        }
    }
    Some(first)
}

/// A field a row has to be given: no default, no computed value, not optional.
fn needs_a_value(definition: &str) -> bool {
    let kind = clause(definition, "TYPE")
        .unwrap_or_default()
        .to_lowercase();
    let optional = kind.is_empty()
        || kind.starts_with("option")
        || kind.split('|').any(|part| part.trim() == "none");
    let computed = clause(definition, "VALUE").is_some_and(|value| !value.contains("$value"))
        || clause(definition, "COMPUTED").is_some();
    !optional && !computed && clause(definition, "DEFAULT").is_none()
}

/// The table an `option<record<…>>` field links to.
fn optional_link(definition: &str) -> Option<String> {
    // SurrealDB shows `option<record<t>>` as `none | record<t>`.
    let kind = clause(definition, "TYPE")?;
    let kind = kind.trim();
    let inner = kind
        .strip_prefix("option<")
        .map(|rest| rest.trim_end_matches('>').to_string())
        .or_else(|| {
            let parts: Vec<&str> = kind.split('|').map(str::trim).collect();
            (parts.len() == 2 && parts.contains(&"none"))
                .then(|| {
                    parts
                        .iter()
                        .find(|part| **part != "none")
                        .map(|part| part.to_string())
                })
                .flatten()
        })?;
    let target = inner.strip_prefix("record<")?;
    let end = target.find(['>', '|', ' ']).unwrap_or(target.len());
    Some(target[..end].to_string())
}

/// A value for one field, and for the required fields of the objects it holds.
async fn value_for(
    handle: &xlarge_platform::db::Handle,
    fields: &BTreeMap<String, String>,
    name: &str,
    written: &BTreeSet<String>,
) -> Option<String> {
    let definition = fields.get(name)?;
    let kind = clause(definition, "TYPE").unwrap_or_default();
    let assert = clause(definition, "ASSERT");
    let nested: Vec<(&String, &String)> = fields
        .iter()
        .filter(|(sub, text)| {
            let rest = sub
                .strip_prefix(&format!("{name}.*."))
                .or_else(|| sub.strip_prefix(&format!("{name}.")));
            rest.is_some_and(|rest| !rest.contains('.') && !rest.contains('*'))
                && needs_a_value(text)
        })
        .collect();
    let object = |pairs: Vec<String>| format!("{{ {} }}", pairs.join(", "));
    if !nested.is_empty() {
        let mut pairs = Vec::new();
        for (sub, text) in nested {
            let short = sub.rsplit('.').next().unwrap_or(sub);
            let literals = candidates(
                &clause(text, "TYPE").unwrap_or_default(),
                clause(text, "ASSERT").as_deref(),
                written,
            );
            pairs.push(format!(
                "{short}: {}",
                chosen(handle, &literals, clause(text, "ASSERT").as_deref()).await?
            ));
        }
        let one = object(pairs);
        let literal = if kind.trim_start().starts_with("array")
            || kind.trim_start().starts_with("option<array")
        {
            format!("[{one}]")
        } else {
            one
        };
        return Some(literal);
    }
    let literals = candidates(&kind, assert.as_deref(), written);
    chosen(handle, &literals, assert.as_deref()).await
}

/// A row in every table the old build defined, written under that build's
/// rules, as `<table>:old`. Answers the tables written and, for the others,
/// why not.
async fn old_rows(
    handle: &xlarge_platform::db::Handle,
    tables: &BTreeMap<String, BTreeMap<String, String>>,
) -> Result<(BTreeSet<String>, BTreeMap<String, String>)> {
    let mut written = BTreeSet::new();
    let mut refused = BTreeMap::new();
    // bounded: each pass writes at least one more table or ends the loop, and
    // there are as many tables as passes at most.
    for _ in 0..tables.len() {
        let mut wrote = false;
        for (table, fields) in tables {
            if written.contains(table) {
                continue;
            }
            let mut tries = Vec::new();
            match BY_HAND.iter().find(|(name, _)| name == table) {
                Some((_, content)) => tries.push(Some((*content).to_string())),
                None => {
                    for linked in [true, false] {
                        let mut pairs = Vec::new();
                        let mut whole = true;
                        for (name, definition) in fields {
                            if name.contains('.') || name == "id" {
                                continue;
                            }
                            // An optional link is given the old row of its table
                            // when there is one: a rule of the table may want it.
                            if let Some(target) = optional_link(definition)
                                && linked
                                && target != *table
                                && written.contains(&target)
                            {
                                pairs.push(format!("{name}: type::record('{target}', 'old')"));
                                continue;
                            }
                            if !needs_a_value(definition) {
                                continue;
                            }
                            match value_for(handle, fields, name, &written).await {
                                Some(literal) => pairs.push(format!("{name}: {literal}")),
                                None => {
                                    whole = false;
                                    refused.insert(table.clone(), format!("no value for {name}"));
                                    break;
                                }
                            }
                        }
                        tries.push(whole.then(|| format!("{{ {} }}", pairs.join(", "))));
                    }
                }
            }
            // With every optional link first, then with none: a rule may want
            // one, and another may refuse one (a quote that is not accepted).
            for content in tries.into_iter().flatten() {
                // A row whose id means something, or one that takes more than
                // one statement, is written as the entry says.
                let statement = if content.starts_with("CREATE ") || content.starts_with("LET ") {
                    content.clone()
                } else {
                    format!("CREATE type::record($table, 'old') CONTENT {content} RETURN NONE;")
                };
                let answer = handle
                    .conn()
                    .query(statement)
                    .bind(("table", table.clone()))
                    .await
                    .and_then(|answer| answer.check());
                match answer {
                    Ok(_) => {
                        written.insert(table.clone());
                        refused.remove(table);
                        wrote = true;
                        break;
                    }
                    // Written already, by another row's event.
                    Err(err)
                        if err.to_string().contains("already exists")
                            || err.to_string().contains("already contains") =>
                    {
                        written.insert(table.clone());
                        refused.remove(table);
                        wrote = true;
                        break;
                    }
                    Err(err) => {
                        refused.insert(table.clone(), err.to_string());
                    }
                }
            }
        }
        if !wrote {
            break;
        }
    }
    Ok((written, refused))
}

/// Spec: a workspace of the build the hosted servers run keeps every customer
/// on the list after this build's boot, and every row it held has every field
/// this build gives a default — the guard for the next such field.
#[tokio::test]
async fn every_old_row_has_the_fields_this_build_gives_a_default() -> Result<()> {
    let (db, handle) = a_bce99de_workspace().await?;
    let before = defined(&handle).await?;

    // The customers the measured workspace lost from its list.
    handle
        .conn()
        .query(
            "CREATE partner:acme SET code = 'C-000001', name = 'Acme Kimya', kind = 'customer';
             CREATE partner:globex SET code = 'C-000002', name = 'Globex Lab', kind = 'customer';
             CREATE partner:initech SET code = 'C-000003', name = 'Initech', kind = 'both';",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let (written, refused) = old_rows(&handle, &before).await?;
    for (table, why) in &refused {
        eprintln!("no old row in {table}: {why}");
    }

    if let Err(err) = upgraded(&db, &handle).await {
        // What the fill had decided when the upgrade stopped.
        let seen: Vec<serde_json::Value> = handle
            .conn()
            .query(format!(
                "SELECT record::id(id) AS key, state, kept, code FROM {} WHERE state != 'filled' OR kept > 0",
                schema::FILLED_TABLE
            ))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        panic!(
            "the upgrade of a bce99de workspace stopped: {err:?}\n\
             the fields it had left pending or kept: {seen:?}"
        );
    }

    // Every old customer is on the list, and can be changed.
    let listed = xlarge_module_partners::actions::list(
        &handle,
        xlarge_platform::page::Page::default(),
        false,
    )
    .await?;
    let codes: BTreeSet<&str> = listed.rows.iter().map(|p| p.code.as_str()).collect();
    for code in ["C-000001", "C-000002", "C-000003"] {
        assert!(codes.contains(code), "{code} is not on the list: {codes:?}");
    }
    let acme = listed
        .rows
        .iter()
        .find(|p| p.code == "C-000001")
        .expect("listed");
    let edit: xlarge_module_partners::model::PartnerEdit = serde_json::from_value(
        serde_json::json!({ "version": acme.version, "name": "Acme Kimya A.S." }),
    )
    .expect("an edit is a version and a name");
    xlarge_module_partners::actions::update(&handle, &acme.id, edit).await?;

    // Every field this build gives a default, on every old row of a table the
    // old build had.
    let mut texts = vec![identity::SCHEMA];
    texts.extend(modules::schema_texts());
    let today: Vec<schema::Defaulted> = texts
        .iter()
        .flat_map(|text| schema::defaulted(text))
        .collect();
    let mut wrong = Vec::new();
    let mut seen_kept = BTreeSet::new();
    let mut needed = BTreeSet::new();
    for field in &today {
        let Some(old) = before.get(&field.table) else {
            continue;
        };
        let name = field.name();
        if !field.fillable() {
            if !field.default.trim().eq_ignore_ascii_case("NONE") {
                wrong.push(format!(
                    "{}.{name}: the platform gives old rows the default of a field named \
                     `name` or `list.*.name`, and not of this shape. Write the backfill \
                     below the file's `-- recompute` line, \
                     `UPDATE {} SET … WHERE … IS NONE`, moving `version` where the table's \
                     event asks for it.",
                    field.table, field.table
                ));
            }
            continue;
        }
        if field.optional && old.contains_key(&name) {
            // A NONE there may be somebody's choice, and is left alone.
            continue;
        }
        needed.insert(field.table.clone());
        let lacking: Vec<serde_json::Value> = handle
            .conn()
            .query(format!(
                "SELECT VALUE record::id(id) FROM type::table($table) WHERE {}",
                field.missing()
            ))
            .bind(("table", field.table.clone()))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        if lacking.is_empty() {
            continue;
        }
        if KEPT.iter().any(|(t, f, _)| *t == field.table && *f == name) {
            seen_kept.insert((field.table.clone(), name));
            continue;
        }
        wrong.push(format!(
            "{}.{name}: {} row(s) the old build wrote lack it after the upgrade ({lacking:?}). \
             The schema step gives old rows a new field's default once \
             (xlarge_platform::schema, `defaults`), and these were refused by the table's \
             own guard. Let the fill through the guard (compare `$before.{name} ?? \
             {default}`, as `ticket_message_is_kept` does), or write the backfill the guard \
             allows below the file's `-- recompute` line; or, if the table keeps its rows \
             unchanged by design, read the field as `{name} ?? {default}` everywhere and \
             name it in KEPT here with the reason.",
            field.table,
            lacking.len(),
            default = field.default.trim(),
        ));
    }
    for (table, field, _) in KEPT {
        if !seen_kept.contains(&(table.to_string(), field.to_string())) {
            wrong.push(format!(
                "KEPT names {table}.{field}, and no old row lacks it: take the line out."
            ));
        }
    }
    for table in &needed {
        if !written.contains(table) && !NOT_WRITTEN.iter().any(|(t, _)| t == table) {
            wrong.push(format!(
                "{table}: it gains a field with a default and this walk wrote no old row in \
                 it ({}), so nothing here vouches for that field. Give it a row in BY_HAND.",
                refused.get(table).map_or("", String::as_str)
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A bce99de workspace with stock on a shelf: an owner, a product in KG, a supplier
/// and a shelf, and a receipt of 10 written under that build's guard, which
/// kept the shelf's row under `[product, lot, place]`. With `stray`, a row
/// under the id this build's guard names stands beside it: 3 against the
/// ledger's 10, so keeping that row instead of rebuilding it from the moves
/// leaves the wrong quantity.
async fn a_bce99de_workspace_with_stock(stray: bool) -> Result<(Db, xlarge_platform::db::Handle)> {
    let (db, handle) = a_bce99de_workspace().await?;
    let mut rows = String::from(
        "CREATE app_user:keeper CONTENT { email: 'keeper@example.com', name: 'Keeper',
                                          role: 'owner', state: 'active' };
         CREATE uom:kg CONTENT { code: 'KG', name: 'Kilogram', category: 'mass', factor: 1dec };
         CREATE product:acid CONTENT { sku: 'ACID-OLD', name: 'Sulphuric acid', unit: uom:kg };
         CREATE stock_location:supplier CONTENT { code: 'SUPPLIER', name: 'Supplier',
                                                  kind: 'supplier' };
         CREATE stock_location:stock CONTENT { code: 'STOCK', name: 'Stock', kind: 'internal' };
         CREATE stock_move CONTENT { product: product:acid, location: stock_location:supplier,
                                     qty: -10dec, reason: 'receipt', by: app_user:keeper,
                                     moved_on: '2026-11-02' };
         CREATE stock_move CONTENT { product: product:acid, location: stock_location:stock,
                                     qty: 10dec, reason: 'receipt', by: app_user:keeper,
                                     moved_on: '2026-11-02' };",
    );
    if stray {
        rows.push_str(
            "CREATE type::record('stock_on_hand',
                                 [product:acid, NONE, NONE, stock_location:stock])
                 CONTENT { product: product:acid, location: stock_location:stock, qty: 3dec };",
        );
    }
    handle
        .conn()
        .query(rows)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok((db, handle))
}

/// Every on-hand row of the acid at STOCK: its id, whether that id is the
/// one this build's guard names for its keys, and its quantity.
async fn acid_rows_at_stock(
    handle: &xlarge_platform::db::Handle,
) -> Result<Vec<(String, bool, String)>> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT <string> id AS id,
                    id = type::record('stock_on_hand',
                        IF owner = NONE THEN [product, variant, lot, location]
                        ELSE [product, variant, lot, location, owner] END) AS named,
                    <string> qty AS qty
             FROM stock_on_hand
             WHERE product = product:acid AND location = stock_location:stock",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap_or_default().to_string(),
                r["named"].as_bool().unwrap_or(false),
                r["qty"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect())
}

/// A shelf a bce99de workspace held stock on keeps one on-hand row after the
/// upgrade, before any new receipt, under the id its keys name with the
/// ledger's 10, so the next receipt adds to it. Its row used to stay under the
/// old id, the receipt's guard wrote a second row beside it, and
/// `stock.levels` added both: 25 for 15.
#[tokio::test]
async fn an_upgraded_shelf_keeps_one_on_hand_row_and_the_next_receipt_adds_to_it() -> Result<()> {
    let (db, handle) = a_bce99de_workspace_with_stock(false).await?;
    upgraded(&db, &handle).await?;

    let rows = acid_rows_at_stock(&handle).await?;
    assert_eq!(
        rows.len(),
        1,
        "one row for the shelf after the upgrade: {rows:?}"
    );
    assert!(
        rows[0].1,
        "the row id names product, variant, lot and place: {rows:?}"
    );
    assert_eq!(
        rows[0].2, "10",
        "the ledger's sum after the upgrade: {rows:?}"
    );
    xlarge_module_stock::actions::move_stock(
        &handle,
        "keeper",
        "receipt",
        xlarge_module_stock::model::Moving {
            sku: "ACID-OLD".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: "5".parse().expect("a number"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-12-16",
    )
    .await?;

    let levels = xlarge_module_stock::levels::levels(&handle, Some("acid"), "2026-10-02").await?;
    assert_eq!(levels.len(), 1, "{levels:?}");
    assert_eq!(levels[0].on_hand.to_string(), "15", "{levels:?}");
    let rows = acid_rows_at_stock(&handle).await?;
    assert_eq!(rows.len(), 1, "one row for the shelf: {rows:?}");
    assert!(rows[0].1, "the row is the one its keys name: {rows:?}");
    assert_eq!(rows[0].2, "15", "{rows:?}");
    Ok(())
}

/// An old row under an id its keys do not name beside the row they do name
/// comes out of the upgrade as one row under the four-part id, carrying the
/// ledger's sum and not either row's figure.
#[tokio::test]
async fn a_stray_on_hand_row_beside_the_named_one_is_folded_into_it() -> Result<()> {
    let (db, handle) = a_bce99de_workspace_with_stock(true).await?;
    assert_eq!(
        acid_rows_at_stock(&handle).await?.len(),
        2,
        "the old workspace has two"
    );
    upgraded(&db, &handle).await?;

    let rows = acid_rows_at_stock(&handle).await?;
    assert_eq!(
        rows.len(),
        1,
        "one row for the shelf after the upgrade: {rows:?}"
    );
    assert!(
        rows[0].1,
        "the row id names product, variant, lot and place: {rows:?}"
    );
    assert_eq!(
        rows[0].2, "10",
        "the ledger's sum after the upgrade: {rows:?}"
    );
    let levels = xlarge_module_stock::levels::levels(&handle, Some("acid"), "2026-10-02").await?;
    assert_eq!(levels[0].on_hand.to_string(), "10", "{levels:?}");
    Ok(())
}

/// A restored takeout of an old workspace runs the place floor in the upgrade
/// path and ends where an in-place upgrade does: one row for each old place,
/// the same flags.
#[tokio::test]
async fn a_restored_old_workspace_runs_the_place_floor_and_ends_the_same() -> Result<()> {
    let (db, handle) = a_bce99de_workspace().await?;
    let store = Store::in_memory();

    // Places a bce99de workspace could hold from before the floor: a customer and
    // a production place below the floor, a shelf that issues to work, and a
    // supplier that does not.
    handle
        .conn()
        .query(
            "REMOVE EVENT stock_location_of_these_kinds_issues_to_work ON TABLE stock_location;
             CREATE stock_location:customer SET code = 'CUSTOMER', name = 'Customers',
                 kind = 'customer', issues_to_work = false;
             CREATE stock_location:production SET code = 'PRODUCTION', name = 'Production',
                 kind = 'production', issues_to_work = false;
             CREATE stock_location:stock SET code = 'STOCK', name = 'Stock',
                 kind = 'internal', issues_to_work = true;
             CREATE stock_location:supplier SET code = 'SUPPLIER', name = 'Suppliers',
                 kind = 'supplier';",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let old_takeout = tenant::export(&db, &store, "acme").await?;
    upgraded(&db, &handle).await?;

    let read = async |handle: &xlarge_platform::db::Handle| -> Result<Vec<serde_json::Value>> {
        handle
            .conn()
            .query(
                "SELECT code, issues_to_work, version, usage,
                     IF warehouse != NONE THEN record::id(warehouse) END AS warehouse
                 FROM stock_location
                 WHERE code IN ['CUSTOMER', 'PRODUCTION', 'STOCK', 'SUPPLIER']
                 ORDER BY code",
            )
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)
    };
    let original = read(&handle).await?;
    let codes: Vec<&str> = original
        .iter()
        .map(|row| row["code"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        codes,
        ["CUSTOMER", "PRODUCTION", "STOCK", "SUPPLIER"],
        "one row for each old place after the upgrade: {original:?}"
    );
    let flags: Vec<(String, serde_json::Value)> = original
        .iter()
        .map(|row| {
            (
                row["code"].as_str().unwrap_or_default().to_string(),
                row["issues_to_work"].clone(),
            )
        })
        .collect();
    assert_eq!(
        flags,
        [
            ("CUSTOMER".to_string(), serde_json::json!(true)),
            ("PRODUCTION".to_string(), serde_json::json!(true)),
            ("STOCK".to_string(), serde_json::json!(true)),
            ("SUPPLIER".to_string(), serde_json::json!(false)),
        ],
        "{original:?}"
    );

    // The old takeout, restored by this build, runs the same upgrade.
    let (restored, _) = restore(
        &db,
        &store,
        "acme_back",
        "Acme",
        &old_takeout,
        "acme.xlarge",
    )
    .await?;
    let back = db.tenant(&restored.id()?).await?;
    assert_eq!(
        read(&back).await?,
        original,
        "the restored old workspace did not end as the upgraded one"
    );

    // A takeout of the upgraded workspace restores with the floor run again
    // and writes nothing.
    let upgraded_takeout = tenant::export(&db, &store, "acme").await?;
    let (again, _) = restore(
        &db,
        &store,
        "acme_again",
        "Acme",
        &upgraded_takeout,
        "acme.xlarge",
    )
    .await?;
    let again = db.tenant(&again.id()?).await?;
    assert_eq!(
        read(&again).await?,
        original,
        "the restored upgraded workspace did not end the same"
    );
    Ok(())
}
