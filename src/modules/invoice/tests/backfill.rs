//! A partner's GLN on the UBL-TR file, and the one-time fill of declaration
//! tags onto issued lines that were written before the rate had one.

use rust_decimal::Decimal;
use serde_json::{Value, json};
use xlarge_module_invoice::identity as fiscal;
use xlarge_module_invoice::model::{IdentityChange, Issuing, NewInvoice, NewLine};
use xlarge_module_invoice::tags::NewRewrite;
use xlarge_module_invoice::{invoices, tags, ubl};
use xlarge_module_tax::actions as tax;
use xlarge_module_tax::model::Change;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::{audit, entitlement, tenant};

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

struct World {
    ctx: Ctx,
    customer: String,
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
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
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_sales::migrate(&handle).await?;
    xlarge_module_sales::extend(&handle).await?;
    xlarge_module_sales::actions::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    entitlement::grant(&db, "acme", "invoice", None, None).await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({
            "name": "Deniz Su",
            "kind": "customer",
            "taxNumber": "1234567890",
            "gln": "1234567890128",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    Ok(World { ctx, customer })
}

async fn issue(world: &World) -> Result<xlarge_module_invoice::model::Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: Some(0),
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("100"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(world.ctx.handle(), &draft.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await
}

fn party<'a>(xml: &'a str, tag: &str) -> &'a str {
    let section = xml.split(tag).nth(1).expect(tag);
    let end = section.find("</cac:Party>").expect("the party");
    &section[..end]
}

#[tokio::test]
async fn a_partners_gln_is_written_after_the_tax_number() -> Result<()> {
    let world = ready().await?;
    fiscal::set(
        &world.ctx,
        IdentityChange {
            legal_name: Some(Some("Acme Laboratuvar".into())),
            tax_number: Some(Some("1111111114".into())),
            ..IdentityChange::default()
        },
    )
    .await?;
    xlarge_module_partners::actions::create(
        world.ctx.handle(),
        serde_json::from_value(serde_json::json!({
            "name": "Acme Laboratuvar",
            "kind": "supplier",
            "taxNumber": "1111111114",
            "gln": "4000000000006",
        }))
        .expect("the seller"),
    )
    .await?;
    let invoice = issue(&world).await?;
    let seller = fiscal::get(world.ctx.handle()).await?;
    let plain = ubl::document(&invoice, &seller);
    assert!(!plain.contains("schemeID=\"GLN\""));
    let xml = ubl::file(world.ctx.handle(), &invoice, &seller).await?;
    let supplier = party(&xml, "<cac:AccountingSupplierParty>");
    let customer = party(&xml, "<cac:AccountingCustomerParty>");
    let supplier_tax = supplier
        .find("schemeID=\"VKN\">1111111114<")
        .expect("the seller's tax number");
    let supplier_gln = supplier
        .find("schemeID=\"GLN\">4000000000006<")
        .expect("the seller's GLN");
    assert!(supplier_tax < supplier_gln);
    let customer_tax = customer
        .find("schemeID=\"VKN\">1234567890<")
        .expect("the customer's tax number");
    let customer_gln = customer
        .find("schemeID=\"GLN\">1234567890128<")
        .expect("the customer's GLN");
    assert!(customer_tax < customer_gln);
    Ok(())
}

async fn set_tag(world: &World, label: Option<&str>) -> Result<()> {
    let rate = tax::by_code(world.ctx.handle(), "KDV20")
        .await?
        .expect("the rate");
    tax::update(
        world.ctx.handle(),
        Change {
            id: rate.id,
            version: rate.version,
            name: None,
            declaration_tag: Some(label.map(str::to_string)),
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn old_issued_lines_take_the_tag_once() -> Result<()> {
    let world = ready().await?;
    let first = issue(&world).await?;
    assert_eq!(first.lines[0].row.declaration_tag, None);
    set_tag(&world, Some("satis-20")).await?;
    assert_eq!(invoices::backfill_tags(world.ctx.handle()).await?, 1);
    let filled = invoices::get(world.ctx.handle(), &first.row.id).await?;
    assert_eq!(
        filled.lines[0].row.declaration_tag.as_deref(),
        Some("satis-20")
    );
    set_tag(&world, None).await?;
    let second = issue(&world).await?;
    assert_eq!(second.lines[0].row.declaration_tag, None);
    set_tag(&world, Some("satis-yeni")).await?;
    assert_eq!(invoices::backfill_tags(world.ctx.handle()).await?, 0);
    let stayed = invoices::get(world.ctx.handle(), &second.row.id).await?;
    assert_eq!(stayed.lines[0].row.declaration_tag, None);
    let kept = invoices::get(world.ctx.handle(), &first.row.id).await?;
    assert_eq!(
        kept.lines[0].row.declaration_tag.as_deref(),
        Some("satis-20")
    );
    Ok(())
}

#[tokio::test]
async fn a_stored_tag_is_rewritten_from_a_chosen_day() -> Result<()> {
    let world = ready().await?;
    let bad = tags::rewrite(
        &world.ctx,
        NewRewrite {
            from_on: "tomorrow".into(),
            old_tag: "satis-20".into(),
            new_tag: "satis-yeni".into(),
        },
    )
    .await
    .expect_err("a day");
    assert_eq!(bad.code, "invoice.bad_post_on");
    let same = tags::rewrite(
        &world.ctx,
        NewRewrite {
            from_on: "2026-09-01".into(),
            old_tag: "satis-20".into(),
            new_tag: "satis-20".into(),
        },
    )
    .await
    .expect_err("a different tag");
    assert_eq!(same.code, "invoice.tag_unchanged");

    set_tag(&world, Some("satis-20")).await?;
    let early = issue(&world).await?;
    assert_eq!(
        early.lines[0].row.declaration_tag.as_deref(),
        Some("satis-20")
    );
    match world
        .ctx
        .handle()
        .guarded("UPDATE type::record('invoice_line', $id) SET declaration_tag = 'nope';")
        .bind("id", early.lines[0].row.id.clone())
        .run()
        .await
    {
        Ok(_) => panic!("a stored tag stays without a log"),
        Err(err) => assert_eq!(err.code, "invoice.frozen"),
    }

    world
        .ctx
        .db()
        .set_clock(Clock::fixed("2026-11-01T09:00:00Z").expect("an instant"));
    let later = issue(&world).await?;
    assert_eq!(
        later.lines[0].row.declaration_tag.as_deref(),
        Some("satis-20")
    );

    let skipped = tags::rewrite(
        &world.ctx,
        NewRewrite {
            from_on: "2026-10-01".into(),
            old_tag: "satis-20".into(),
            new_tag: "satis-yeni".into(),
        },
    )
    .await?;
    assert_eq!(skipped.lines, 1);
    assert_eq!(skipped.from_on, "2026-10-01");
    assert_eq!(skipped.old_tag, "satis-20");
    assert_eq!(skipped.new_tag, "satis-yeni");
    let early_kept = invoices::get(world.ctx.handle(), &early.row.id).await?;
    assert_eq!(
        early_kept.lines[0].row.declaration_tag.as_deref(),
        Some("satis-20")
    );
    let later_moved = invoices::get(world.ctx.handle(), &later.row.id).await?;
    assert_eq!(
        later_moved.lines[0].row.declaration_tag.as_deref(),
        Some("satis-yeni")
    );

    let both = tags::rewrite(
        &world.ctx,
        NewRewrite {
            from_on: "2026-09-01".into(),
            old_tag: "satis-20".into(),
            new_tag: "satis-son".into(),
        },
    )
    .await?;
    assert_eq!(both.lines, 1);
    let early_moved = invoices::get(world.ctx.handle(), &early.row.id).await?;
    assert_eq!(
        early_moved.lines[0].row.declaration_tag.as_deref(),
        Some("satis-son")
    );
    let later_stayed = invoices::get(world.ctx.handle(), &later.row.id).await?;
    assert_eq!(
        later_stayed.lines[0].row.declaration_tag.as_deref(),
        Some("satis-yeni")
    );
    Ok(())
}

async fn rewrite_tags(ctx: &Ctx) -> Result<Value> {
    let mut registry = Registry::new();
    registry.add(xlarge_module_invoice::actions::definitions())?;
    registry.about(xlarge_module_invoice::actions::SUBJECTS)?;
    registry
        .call(
            ctx,
            "invoice.rewrite_tax_tags",
            json!({
                "fromOn": "2026-09-30", "oldTag": "old", "newTag": "new"
            }),
        )
        .await
}

#[tokio::test]
async fn the_rewrite_and_chain_name_only_the_lines_that_moved() -> Result<()> {
    let world = ready().await?;
    set_tag(&world, Some("old")).await?;
    let first = issue(&world).await?;
    let second = issue(&world).await?;
    set_tag(&world, Some("new")).await?;
    let already = issue(&world).await?;
    assert_eq!(already.lines[0].row.declaration_tag.as_deref(), Some("new"));

    let result = rewrite_tags(&world.ctx).await?;
    let handle = world.ctx.handle();
    let entries = audit::all(handle).await?;
    let entry = entries
        .iter()
        .find(|entry| entry.action == "invoice.rewrite_tax_tags")
        .expect("rewrite in the chain");
    let after = entry.after.as_ref().expect("rewrite details");
    assert_eq!(after["lines"], 2);
    let moved = after["moved"].as_array().expect("moved lines");
    assert_eq!(moved.len(), 2);
    for invoice in [&first, &second] {
        assert!(
            moved.contains(&json!({"line": invoice.lines[0].row.id, "invoice": invoice.row.id}))
        );
    }
    let mut stored = handle
        .conn()
        .query("SELECT VALUE moved FROM ONLY type::record('tax_tag_rewrite', $id)")
        .bind(("id", result["id"].as_str().expect("rewrite id").to_owned()))
        .await?
        .check()?;
    let rows: Vec<Value> = stored.take(0)?;
    assert_eq!(json!(rows), after["moved"]);
    Ok(())
}

#[tokio::test]
async fn a_rewrite_cannot_authorize_a_later_line_with_the_same_tag() -> Result<()> {
    let world = ready().await?;
    set_tag(&world, Some("old")).await?;
    issue(&world).await?;
    issue(&world).await?;
    assert_eq!(rewrite_tags(&world.ctx).await?["lines"], 2);
    let third = issue(&world).await?;
    match world
        .ctx
        .handle()
        .guarded("UPDATE type::record('invoice_line', $id) SET declaration_tag = 'new';")
        .bind("id", third.lines[0].row.id.clone())
        .run()
        .await
    {
        Ok(_) => panic!("the rewrite did not name this line"),
        Err(err) => assert_eq!(err.code, "invoice.frozen"),
    }
    Ok(())
}

#[tokio::test]
async fn a_rewrite_only_lists_and_moves_lines_in_the_callers_company() -> Result<()> {
    let world = ready().await?;
    set_tag(&world, Some("old")).await?;
    let local = issue(&world).await?;
    let ctx = &world.ctx;
    let user = identity::create_user(
        ctx.handle(),
        NewUser {
            email: "other@example.com".into(),
            name: "Other".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(ctx.handle(), "the", &ctx.principal().user).await?;
    identity::add_company(ctx.handle(), None, &user.id, &[], None, "other", "Other").await?;
    let grant =
        identity::sign_in(ctx.handle(), "other@example.com", "a long enough password").await?;
    let other = World {
        ctx: Ctx::open(ctx.db(), ctx.files(), "acme", &grant.token).await?,
        customer: world.customer.clone(),
    };
    assert_eq!(other.ctx.current_company().as_deref(), Some("other"));
    let outside = issue(&other).await?;
    assert_eq!(ctx.companies(), ["the"]);
    let result = rewrite_tags(ctx).await?;
    assert_eq!(
        result["moved"],
        json!([{"line": local.lines[0].row.id, "invoice": local.row.id}])
    );
    let kept = invoices::get(other.ctx.handle(), &outside.row.id).await?;
    assert_eq!(kept.lines[0].row.declaration_tag.as_deref(), Some("old"));
    Ok(())
}
