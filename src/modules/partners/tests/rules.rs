//! Every rule the partners module promises, with a test that tries to break it.
//!
//! The module contract asks for this: a test that only walks the happy path
//! proves nothing about a rule. Each test here attempts the illegal write and
//! expects to be refused, by name.

use xlarge_module_partners::actions;
use xlarge_module_partners::model::{Kind, NewPartner, PartnerEdit};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::page::Page;
use xlarge_platform::tenant::{self, NewTenant};

/// A tenant with this module's schema applied. One per test, in memory.
pub(crate) async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    // The platform's own tables first: a partner's code comes from the
    // workspace's number series, which is one of them.
    xlarge_platform::identity::migrate(&handle).await?;
    actions::migrate(&handle).await?;
    // The handle keeps the connection alive, so the database outlives `db`.
    Ok(handle)
}

/// One named tenant on a database the caller keeps, for the rules that are
/// about what one workspace can see of another. Two of them, side by side, is
/// the only way to ask that question honestly.
async fn ready_in(db: &Db, key: &str) -> Result<Handle> {
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    actions::migrate(&handle).await?;
    Ok(handle)
}

fn named(name: &str) -> NewPartner {
    NewPartner {
        name: name.to_string(),
        kind: Kind::Customer,
        ..NewPartner::default()
    }
}

/// The search a person types into the box above the list.
fn searching(text: &str) -> Page {
    Page {
        cursor: None,
        limit: None,
        query: Some(text.to_string()),
    }
}

/// Fifty partners made at once, on as many threads as a server has, each get
/// a code of their own. The first ones also declare the series, together.
/// Moving the codes from a SEQUENCE to the workspace's series answered two
/// saves in five with `db.conflict` when two hundred arrived at once; the
/// tests had one thread and never saw it.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn fifty_partners_made_at_once_get_fifty_codes() -> Result<()> {
    let handle = ready().await?;
    let mut work = Vec::new();
    for n in 0..50 {
        let handle = handle.clone();
        work.push(tokio::spawn(async move {
            actions::create(&handle, named(&format!("Made at once {n}"))).await
        }));
    }
    let mut codes = std::collections::BTreeSet::new();
    for task in work {
        codes.insert(task.await.expect("the task ran")?.code);
    }
    assert_eq!(codes.len(), 50, "fifty partners, fifty codes: {codes:?}");
    Ok(())
}

/// A workspace whose partners were numbered before the series existed: the
/// series starts where their codes end, rather than handing out the first
/// thousand again — which is also what a workspace brought back from a
/// takeout made before this change looks like.
#[tokio::test]
async fn a_series_made_late_starts_where_the_codes_end() -> Result<()> {
    let handle = ready().await?;
    for _ in 0..3 {
        actions::create(&handle, named("Numbered before")).await?;
    }
    // The series nobody made yet: as a workspace from before looks.
    handle
        .conn()
        .query("DELETE number_series WHERE key = 'partners.code'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let next = actions::create(&handle, named("After")).await?;
    assert_eq!(next.code, "C-000004");
    Ok(())
}

#[tokio::test]
async fn a_new_partner_gets_its_code_from_the_sequence() -> Result<()> {
    let handle = ready().await?;
    let first = actions::create(&handle, named("Acme")).await?;
    let second = actions::create(&handle, named("Globex")).await?;
    assert_eq!(first.code, "C-000001");
    assert_eq!(second.code, "C-000002");
    assert_eq!(first.version, 1);
    assert!(!first.archived);
    Ok(())
}

#[tokio::test]
async fn a_blank_name_is_refused_by_the_database() -> Result<()> {
    let handle = ready().await?;
    let refused = actions::create(&handle, named("   ")).await;
    assert!(
        refused.is_err(),
        "a partner with no name must not be created"
    );
    Ok(())
}

#[tokio::test]
async fn a_code_cannot_be_used_twice() -> Result<()> {
    let handle = ready().await?;
    let mut input = named("Acme");
    input.code = Some("C-9".into());
    actions::create(&handle, input).await?;

    let mut duplicate = named("Globex");
    duplicate.code = Some("C-9".into());
    let err = actions::create(&handle, duplicate)
        .await
        .expect_err("must refuse");
    assert_eq!(err.code, "partners.code_taken");
    assert_eq!(err.field.as_deref(), Some("code"));
    assert_eq!(err.status, 409);
    Ok(())
}

#[tokio::test]
async fn the_schema_defines_the_index_the_code_translates() -> Result<()> {
    // The module turns one index name into one error code. If the schema
    // renames it, this fails here rather than returning db.duplicate to a user.
    assert!(
        xlarge_module_partners::SCHEMA.contains("partner_code_unique"),
        "the schema must define the index the actions translate"
    );
    Ok(())
}

#[tokio::test]
// invariant 184
async fn an_unknown_kind_is_refused() -> Result<()> {
    let handle = ready().await?;
    // The list of valid kinds lives in the schema, so this goes straight at it.
    let refused = handle
        .conn()
        .query("CREATE partner SET code = 'C-1', name = 'Acme', kind = 'vendor'")
        .await
        .map_err(xlarge_platform::AppError::from)?
        .check();
    assert!(
        refused.is_err(),
        "only the three kinds the schema names are allowed"
    );
    Ok(())
}

#[tokio::test]
async fn an_update_carries_the_version_it_read() -> Result<()> {
    let handle = ready().await?;
    let partner = actions::create(&handle, named("Acme")).await?;

    let edit = PartnerEdit {
        version: partner.version,
        name: Some("Acme Kimya".into()),
        kind: None,
        tax_number: None,
        email: None,
        phone: None,
        address: None,
        city: None,
        ..PartnerEdit::default()
    };
    let updated = actions::update(&handle, &partner.id, edit).await?;
    assert_eq!(updated.name, "Acme Kimya");
    assert_eq!(updated.version, 2, "a write moves the version on");

    // Someone still holding the old copy must not overwrite the new one.
    let stale = PartnerEdit {
        version: partner.version,
        name: Some("Acme Ltd".into()),
        kind: None,
        tax_number: None,
        email: None,
        phone: None,
        address: None,
        city: None,
        ..PartnerEdit::default()
    };
    let err = actions::update(&handle, &partner.id, stale)
        .await
        .expect_err("must refuse");
    assert_eq!(err.code, "partners.stale");
    assert_eq!(err.field.as_deref(), Some("version"));

    // And the refused write changed nothing.
    assert_eq!(actions::get(&handle, &partner.id).await?.name, "Acme Kimya");
    Ok(())
}

/// A national number is stored as Turkey, an international one keeps its
/// country, and a number that is not one is refused (spec 178).
#[tokio::test]
async fn a_phone_is_stored_as_e164_and_a_bad_one_is_refused() -> Result<()> {
    let handle = ready().await?;
    let mut input = named("Acme");
    input.phone = Some("0212 555 00 00".into());
    let partner = actions::create(&handle, input).await?;
    assert_eq!(partner.phone.as_deref(), Some("+902125550000"));

    let abroad = PartnerEdit {
        version: partner.version,
        name: None,
        kind: None,
        tax_number: None,
        email: None,
        phone: Some(Some("+1 631-555-1234".into())),
        ..PartnerEdit::default()
    };
    let updated = actions::update(&handle, &partner.id, abroad).await?;
    assert_eq!(updated.phone.as_deref(), Some("+16315551234"));

    let cleared = PartnerEdit {
        version: updated.version,
        name: None,
        kind: None,
        tax_number: None,
        email: None,
        phone: Some(None),
        ..PartnerEdit::default()
    };
    let gone = actions::update(&handle, &partner.id, cleared).await?;
    assert_eq!(gone.phone, None);

    let mut bad = named("Refused");
    bad.phone = Some("123".into());
    let err = actions::create(&handle, bad).await.expect_err("too short");
    assert_eq!(err.code, "phone.not_a_number");
    Ok(())
}

#[tokio::test]
async fn a_missing_partner_says_so_rather_than_failing_obscurely() -> Result<()> {
    let handle = ready().await?;
    let err = actions::get(&handle, "01NOSUCHID")
        .await
        .expect_err("must be missing");
    assert_eq!(err.code, "partners.not_found");
    assert_eq!(err.status, 404);

    let edit = PartnerEdit {
        version: 1,
        name: Some("x".into()),
        kind: None,
        tax_number: None,
        email: None,
        phone: None,
        address: None,
        city: None,
        ..PartnerEdit::default()
    };
    let err = actions::update(&handle, "01NOSUCHID", edit)
        .await
        .expect_err("must be missing");
    assert_eq!(err.code, "partners.not_found");
    Ok(())
}

#[tokio::test]
async fn an_archived_partner_leaves_the_list_but_not_the_database() -> Result<()> {
    let handle = ready().await?;
    let partner = actions::create(&handle, named("Acme")).await?;
    actions::create(&handle, named("Globex")).await?;

    actions::archive(&handle, &partner.id, partner.version).await?;

    let visible = actions::list(&handle, Page::default(), false).await?;
    assert_eq!(visible.rows.len(), 1);
    assert_eq!(visible.rows[0].name, "Globex");

    let all = actions::list(&handle, Page::default(), true).await?;
    assert_eq!(all.rows.len(), 2, "nothing is deleted, only put away");

    // It is still reachable by id, because documents point at it.
    assert!(actions::get(&handle, &partner.id).await?.archived);
    Ok(())
}

#[tokio::test]
async fn a_list_pages_by_key_and_never_repeats_a_row() -> Result<()> {
    let handle = ready().await?;
    for index in 0..7 {
        actions::create(&handle, named(&format!("Partner {index}"))).await?;
    }

    let mut seen = Vec::new();
    let mut cursor = None;
    // A ceiling, and it is not decoration. An unbounded `loop` here is a
    // machine-killer: the day the cursor stops advancing, this grows `seen`
    // until the computer running it has no memory left. That happened — three
    // copies of this binary at sixty gigabytes each, and the laptop stopped.
    // A paging test asserts that paging ends; it must not depend on it.
    for _ in 0..1000 {
        let page = Page {
            cursor: cursor.clone(),
            limit: Some(3),
            query: None,
        };
        let listing = actions::list(&handle, page, false).await?;
        assert!(listing.rows.len() <= 3, "a page never exceeds its limit");
        seen.extend(listing.rows.iter().map(|row| row.id.clone()));
        match listing.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
        assert!(
            seen.len() <= 7,
            "the cursor is not advancing: {} rows from a table of 7",
            seen.len()
        );
    }

    assert_eq!(seen.len(), 7, "every row appears exactly once");
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 7, "no row is served twice");

    let mut ordered = seen.clone();
    ordered.sort();
    ordered.reverse();
    assert_eq!(seen, ordered, "paging walks back from the newest");
    Ok(())
}

#[tokio::test]
// invariant 14
async fn a_search_matches_name_or_code_without_case() -> Result<()> {
    let handle = ready().await?;
    actions::create(&handle, named("Acme Kimya")).await?;
    actions::create(&handle, named("Globex")).await?;

    let page = Page {
        cursor: None,
        limit: None,
        query: Some("acme".into()),
    };
    let listing = actions::list(&handle, page, false).await?;
    assert_eq!(listing.rows.len(), 1);
    assert_eq!(listing.rows[0].name, "Acme Kimya");
    Ok(())
}

/// Without case in Turkish too. The search lower-cased the name and the typed
/// word, and lower case in Turkish is not a fold: the capital dotted I becomes
/// an `i` with a combining dot above it, which no keyboard types, so
/// `istanbul` found nothing.
#[tokio::test]
async fn a_search_folds_the_turkish_i_both_ways() -> Result<()> {
    let handle = ready().await?;
    // turkish-on-purpose: the dotted and dotless I are what is under test.
    actions::create(&handle, named("İstanbul Kimya")).await?;
    actions::create(&handle, named("ISPARTA GIDA")).await?;

    // turkish-on-purpose: what a person types, in both cases, against both.
    for (typed, found) in [
        ("istanbul", "İstanbul Kimya"),
        ("İSTANBUL", "İstanbul Kimya"),
        ("ısparta", "ISPARTA GIDA"),
    ] {
        let listing = actions::list(&handle, searching(typed), false).await?;
        let names: Vec<&str> = listing.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, [found], "`{typed}`");
    }
    // Spaces alone are not a search: every partner, as if nothing was typed.
    let listing = actions::list(&handle, searching("   "), false).await?;
    assert_eq!(listing.rows.len(), 2);
    Ok(())
}

#[tokio::test]
async fn the_creation_time_cannot_be_rewritten() -> Result<()> {
    let handle = ready().await?;
    let partner = actions::create(&handle, named("Acme")).await?;
    let refused = handle
        .conn()
        .query("UPDATE type::record('partner', $id) SET created_at = d'2020-01-01T00:00:00Z'")
        .bind(("id", partner.id.clone()))
        .await
        .map_err(xlarge_platform::AppError::from)?
        .check();
    assert!(refused.is_err(), "a record's own history is not editable");
    Ok(())
}

#[tokio::test]
async fn every_screen_this_module_ships_is_drawable() -> Result<()> {
    // A screen that names a component the catalog does not have, or hangs a
    // component from a parent that does not exist, must fail here rather than
    // in someone's browser.
    for (name, text) in xlarge_module_partners::SURFACES {
        let def = xlarge_catalog::SurfaceDef::parse(text)
            .unwrap_or_else(|err| panic!("{name} does not parse: {err}"));
        assert_eq!(def.surface, name, "a definition must know its own name");
        def.validate().unwrap_or_else(|err| panic!("{name}: {err}"));
    }
    Ok(())
}

#[tokio::test]
async fn no_screen_points_at_something_nobody_wrote() -> Result<()> {
    let actions: Vec<&str> = xlarge_module_partners::actions::definitions()
        .iter()
        .map(|def| def.name)
        .collect();
    let surfaces: Vec<&str> = xlarge_module_partners::SURFACES
        .iter()
        .map(|(name, _)| *name)
        .collect();

    for (name, text) in xlarge_module_partners::SURFACES {
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("parses");
        for reference in def.references() {
            // This module's own names. A name of the platform's — a record's
            // history, `audit.history` (spec 009) — is checked where every
            // module's actions are known, by the server's
            // `every_screen_in_this_build_is_drawable_and_points_at_real_work`.
            let target = xlarge_catalog::screen_of(&reference).unwrap_or(&reference);
            if !target.starts_with("partners.") {
                continue;
            }
            // A screen is named with the prefix that says so, and an action
            // without it. A button that points at a screen by its bare name
            // would run an action of that name instead, and this is where that
            // is caught rather than in a browser.
            let found = match xlarge_catalog::screen_of(&reference) {
                Some(screen) => surfaces.contains(&screen),
                None => actions.contains(&reference.as_str()),
            };
            assert!(
                found,
                "{name} points at '{reference}', which is neither an action nor a screen"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn every_action_the_manifest_declares_actually_exists() -> Result<()> {
    // The manifest is what the catalog, the navigation and the documentation
    // read. If it promises an action nobody wrote, this is where it shows.
    let manifest = xlarge_module_partners::manifest()?;
    let defined: Vec<&str> = xlarge_module_partners::actions::definitions()
        .iter()
        .map(|def| def.name)
        .collect();
    for promised in &manifest.extends.actions {
        assert!(
            defined.contains(&promised.as_str()),
            "{promised} is declared but not written"
        );
    }
    assert_eq!(
        defined.len(),
        manifest.extends.actions.len(),
        "and nothing is written but undeclared"
    );
    Ok(())
}

#[tokio::test]
async fn a_thousand_rows_are_served_in_pages_and_never_all_at_once() -> Result<()> {
    let handle = ready().await?;
    for index in 0..1000 {
        actions::create(&handle, named(&format!("Partner {index:04}"))).await?;
    }

    // Asking for everything does not get everything. A list that hands back a
    // thousand rows because somebody asked nicely is a list that will one day
    // hand back a million.
    let asking_for_too_much = Page {
        cursor: None,
        limit: Some(5000),
        query: None,
    };
    let page = actions::list(&handle, asking_for_too_much, false).await?;
    assert!(
        page.rows.len() <= xlarge_platform::page::MAX_LIMIT as usize,
        "a page of {} rows is not a page",
        page.rows.len()
    );
    assert!(page.next_cursor.is_some(), "and it says there is more");

    // Asking for nothing in particular gets a sensible page rather than the lot.
    let default = actions::list(&handle, Page::default(), false).await?;
    assert_eq!(
        default.rows.len(),
        xlarge_platform::page::DEFAULT_LIMIT as usize
    );

    // And walking the cursor gets every row exactly once.
    let mut seen = std::collections::BTreeSet::new();
    let mut cursor = None;
    let mut pages = 0;
    // Bounded, for the reason written above the other one: a thousand rows in
    // pages of two hundred is five pages, and anything past twenty means the
    // cursor is stuck rather than that the table is large.
    for _ in 0..20 {
        let listing = actions::list(
            &handle,
            Page {
                cursor: cursor.clone(),
                limit: Some(200),
                query: None,
            },
            false,
        )
        .await?;
        pages += 1;
        for row in &listing.rows {
            assert!(seen.insert(row.id.clone()), "a row was served twice");
        }
        match listing.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
        assert!(pages < 20, "a thousand rows should not take twenty pages");
    }
    assert_eq!(seen.len(), 1000, "every row, exactly once");
    assert_eq!(pages, 5, "a thousand rows in pages of two hundred");
    Ok(())
}

#[tokio::test]
// invariant 13
async fn an_archived_partner_is_not_found_by_a_search() -> Result<()> {
    let handle = ready().await?;
    let put_away = actions::create(&handle, named("Acme Kimya")).await?;
    actions::create(&handle, named("Acme Boya")).await?;

    // While both are live the same word finds both, so what hides one of them
    // afterwards is the archiving and not a search that stopped matching.
    let both = actions::list(&handle, searching("acme"), false).await?;
    assert_eq!(both.rows.len(), 2);

    actions::archive(&handle, &put_away.id, put_away.version).await?;

    // The word still matches the archived partner's name. It must still not
    // come back.
    let hits = actions::list(&handle, searching("acme"), false).await?;
    assert_eq!(hits.rows.len(), 1, "a search is not a way back in");
    assert_eq!(hits.rows[0].name, "Acme Boya");

    // Nor does going straight at it: its whole name, and its code, which is the
    // other thing a search matches on.
    assert!(
        actions::list(&handle, searching("acme kimya"), false)
            .await?
            .rows
            .is_empty(),
        "an archived partner must not be found by its own name"
    );
    assert!(
        actions::list(&handle, searching(&put_away.code), false)
            .await?
            .rows
            .is_empty(),
        "nor by its own code"
    );

    // Asked for on purpose it is still there: archived is put away, not gone.
    let asked_for = actions::list(&handle, searching("acme kimya"), true).await?;
    assert_eq!(asked_for.rows.len(), 1);
    assert!(asked_for.rows[0].archived);
    Ok(())
}

#[tokio::test]
// invariant 186 188
async fn a_tenants_partners_are_invisible_to_another_tenant() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = ready_in(&db, "acme").await?;
    let globex = ready_in(&db, "globex").await?;

    let ours = actions::create(&acme, named("Acme Kimya")).await?;
    let theirs = actions::create(&globex, named("Globex Sanayi")).await?;
    // Both are the first partner their workspace ever had, and both are called
    // C-000001: a code is unique inside a workspace, not across the product.
    // Two workspaces sharing one counter would mean two workspaces sharing one
    // database, which is the thing this test is about.
    assert_eq!(
        ours.code, theirs.code,
        "each workspace numbers its own partners from one"
    );

    // Listing, including the archived, which is the widest list there is.
    let listing = actions::list(&acme, Page::default(), true).await?;
    assert_eq!(listing.rows.len(), 1);
    assert_eq!(listing.rows[0].name, "Acme Kimya");

    // Searching, in both directions, for the other one by name.
    assert!(
        actions::list(&acme, searching("globex"), true)
            .await?
            .rows
            .is_empty(),
        "one workspace's search must not reach another's partners"
    );
    assert!(
        actions::list(&globex, searching("acme"), true)
            .await?
            .rows
            .is_empty(),
        "and not in the other direction either"
    );

    // And by the code they both carry, which is the search most likely to cross
    // if anything ever did: each asker gets its own partner and only that one.
    let found = actions::list(&globex, searching(&ours.code), true).await?;
    assert_eq!(found.rows.len(), 1);
    assert_eq!(found.rows[0].name, "Globex Sanayi");

    // Named outright by its id, the other workspace's partner is missing rather
    // than returned. There is no filter here to forget: the row is in a
    // database this handle cannot name.
    let err = actions::get(&acme, &theirs.id)
        .await
        .expect_err("must be missing");
    assert_eq!(err.code, "partners.not_found");
    assert_eq!(err.status, 404);

    // A write aimed at it is refused the same way, and changes nothing there.
    let edit = PartnerEdit {
        version: theirs.version,
        name: Some("Taken".into()),
        kind: None,
        tax_number: None,
        email: None,
        phone: None,
        address: None,
        city: None,
        ..PartnerEdit::default()
    };
    let err = actions::update(&acme, &theirs.id, edit)
        .await
        .expect_err("must be missing");
    assert_eq!(err.code, "partners.not_found");
    assert_eq!(
        actions::get(&globex, &theirs.id).await?.name,
        "Globex Sanayi"
    );
    assert_eq!(actions::get(&globex, &theirs.id).await?.version, 1);
    Ok(())
}

#[tokio::test]
// invariant 30
async fn a_tenants_export_carries_only_its_own_partners() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    for (key, name) in [("acme", "Acme Kimya"), ("globex", "Globex Sanayi")] {
        tenant::create(
            &db,
            NewTenant {
                key: key.into(),
                name: name.into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await?;
    }
    let acme = ready_in(&db, "acme").await?;
    let globex = ready_in(&db, "globex").await?;

    let ours = actions::create(&acme, named("Ankara Laboratuvar")).await?;
    let archived = actions::create(&acme, named("Eski Musteri")).await?;
    actions::archive(&acme, &archived.id, archived.version).await?;
    let theirs = actions::create(&globex, named("Globex Ithalat")).await?;

    let takeout = tenant::export(&db, &store, "acme").await?;

    // Everything of ours leaves with us, the archived partner included: a
    // takeout is the whole workspace, not the part of it somebody is using today.
    assert!(
        takeout.contains("Ankara Laboratuvar"),
        "a workspace's own partners must be in its takeout"
    );
    assert!(takeout.contains(&ours.id), "and by their own ids");
    assert!(
        takeout.contains("Eski Musteri"),
        "an archived partner is still this workspace's partner"
    );

    // And nothing of theirs. Name, id and the code the two workspaces share
    // would each be enough to identify a partner that is not ours.
    assert!(
        !takeout.contains("Globex Ithalat"),
        "one workspace's takeout must not carry another's partners"
    );
    assert!(
        !takeout.contains(&theirs.id),
        "not even the id of another workspace's partner"
    );

    // Said the other way round, so that neither assertion is passing because
    // the takeout is empty: theirs carries theirs, and only theirs.
    let other = tenant::export(&db, &store, "globex").await?;
    assert!(other.contains("Globex Ithalat"));
    assert!(!other.contains("Ankara Laboratuvar"));
    assert!(!other.contains(&ours.id));
    Ok(())
}

#[tokio::test]
// invariant 439
async fn the_partner_record_keeps_no_balance_of_its_own() -> Result<()> {
    // A balance is what the journal lines tagged with a partner add up to, so
    // the partner record must have nowhere to keep one. A stored balance is a
    // second answer to the same question, and the two drift.
    let handle = ready().await?;
    let partner = actions::create(&handle, named("Acme")).await?;

    // The forbidden thing. The version moves with the write, so the
    // optimistic-concurrency event is satisfied and what answers is the table's
    // own shape and nothing else.
    let attempt = handle
        .conn()
        .query(
            "UPDATE type::record('partner', $id)
             SET balance = 1250.00, version += 1",
        )
        .bind(("id", partner.id.clone()))
        .await
        .map_err(xlarge_platform::AppError::from)?
        .check();

    // Whether the database refuses the statement or drops the field, what must
    // not exist afterwards is a balance on the partner.
    let mut response = handle
        .conn()
        .query("SELECT * FROM type::record('partner', $id)")
        .bind(("id", partner.id.clone()))
        .await
        .map_err(xlarge_platform::AppError::from)?;
    let stored: Vec<serde_json::Value> =
        response.take(0).map_err(xlarge_platform::AppError::from)?;
    assert_eq!(stored.len(), 1, "the partner is still there");
    assert!(
        stored[0].get("balance").is_none(),
        "a partner kept a balance of its own: {}\n(the write was {})",
        stored[0],
        if attempt.is_err() {
            "refused"
        } else {
            "accepted"
        }
    );

    // And there is no column for one, under that name or any other: what the
    // table holds is what the schema names, and none of it is money.
    let mut response = handle
        .conn()
        .query("INFO FOR TABLE partner")
        .await
        .map_err(xlarge_platform::AppError::from)?;
    let info: Option<serde_json::Value> =
        response.take(0).map_err(xlarge_platform::AppError::from)?;
    let fields = info
        .as_ref()
        .and_then(|value| value.get("fields"))
        .and_then(|value| value.as_object())
        .expect("a table says what fields it has");
    for name in fields.keys() {
        assert!(
            !name.contains("balance") && !name.contains("debit") && !name.contains("credit"),
            "the partner table defines '{name}', which is a figure the ledger owns"
        );
    }

    // The record that crosses the wire carries none either, so nobody can read
    // a balance off a partner and believe it.
    let on_the_wire = serde_json::to_value(actions::get(&handle, &partner.id).await?)
        .expect("a partner serialises");
    assert!(on_the_wire.get("balance").is_none());
    assert!(
        !xlarge_module_partners::SCHEMA.contains("balance"),
        "the schema must not grow a balance column without this test being read again"
    );
    Ok(())
}

#[tokio::test]
async fn an_update_that_omits_a_field_says_so_rather_than_clearing_it() -> Result<()> {
    // The previous system wrote every column from the payload, so an edit that
    // did not repeat the e-mail address erased it and told nobody. This edition
    // refuses that, which needs three answers per field and not two: absent,
    // null, or a value. A plain `Option` cannot carry three, and the shape that
    // can is `xlarge_platform::wire::mentioned`.
    let handle = ready().await?;
    let made = actions::create(
        &handle,
        NewPartner {
            code: None,
            name: "Acme".into(),
            kind: Kind::Customer,
            tax_number: Some("1234567890".into()),
            email: Some("hello@acme.example".into()),
            phone: None,
            address: None,
            city: None,
            ..NewPartner::default()
        },
    )
    .await?;

    // Mentions the name and nothing else.
    let quiet: PartnerEdit = serde_json::from_value(serde_json::json!({
        "version": made.version,
        "name": "Acme Kimya",
    }))
    .expect("a change");
    let kept = actions::update(&handle, &made.id, quiet).await?;
    assert_eq!(kept.name, "Acme Kimya");
    assert_eq!(
        kept.email.as_deref(),
        Some("hello@acme.example"),
        "a field nobody mentioned must survive the update"
    );
    assert_eq!(
        kept.tax_number.as_deref(),
        Some("1234567890"),
        "a field nobody mentioned must survive the update"
    );

    // Says null, and means it.
    let spoken: PartnerEdit = serde_json::from_value(serde_json::json!({
        "version": kept.version,
        "email": serde_json::Value::Null,
    }))
    .expect("a change");
    let cleared = actions::update(&handle, &made.id, spoken).await?;
    assert_eq!(
        cleared.email, None,
        "an explicit null must clear the field, because the caller said so"
    );
    assert_eq!(
        cleared.tax_number.as_deref(),
        Some("1234567890"),
        "and must clear only the field it named"
    );
    Ok(())
}

#[tokio::test]
async fn a_partner_archived_by_mistake_can_be_brought_back() -> Result<()> {
    // Until this test there was no path back at all: `PartnerEdit` carries no
    // archived field and there was no restore action, so a partner archived by
    // a wrong click was gone from every list in the product for good. An
    // archive nobody can undo is a delete with extra steps, which is the thing
    // this module exists not to do.
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = ready_in(&db, "acme").await?;
    let ctx = xlarge_platform::context::Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let made = actions::create(&handle, named("Acme")).await?;

    let away = actions::archive(&handle, &made.id, made.version).await?;
    assert!(away.archived);
    assert_eq!(
        actions::list(&handle, Page::default(), false)
            .await?
            .rows
            .len(),
        0,
        "an archived partner is out of the ordinary list"
    );

    use serde_json::json;
    let screen =
        xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/list.toml")).expect("list");
    let control = |id: &str| {
        screen
            .components
            .iter()
            .find(|c| c.id == id)
            .expect("control")
    };
    let filter = control("include_archived");
    assert_eq!(filter.properties["input"].as_str(), Some("flag"));
    let form = control(filter.parent.as_deref().expect("filter"));
    let table = control(form.properties["filters"].as_str().expect("table"));
    assert_eq!(
        table.properties["row_action"].as_str(),
        Some("screen:partners.partner")
    );
    let key = filter.properties["field"].as_str().expect("key");
    let read = actions::definitions()
        .into_iter()
        .find(|a| a.name == screen.surface)
        .expect("list");
    for checked in [false, true] {
        let data = (read.handler)(ctx.clone(), json!({(key):checked,"query":"Acme"})).await?;
        assert_eq!(
            data["rows"].as_array().expect("rows").len(),
            usize::from(checked)
        );
        if checked {
            let detail =
                xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/partner.toml"))
                    .expect("detail");
            let path = detail
                .components
                .iter()
                .find(|c| c.id == "restore")
                .expect("restore")
                .properties["when"]
                .as_str()
                .expect("when");
            let row = &data["rows"][0];
            assert_eq!(row["id"], made.id);
            assert_eq!(json!({"partner":row}).pointer(path), Some(&json!(true)));
        }
    }
    let back = actions::restore(&handle, &made.id, away.version).await?;
    assert!(!back.archived, "restore must put it back");
    assert_eq!(back.name, "Acme", "and must change nothing else");
    assert_eq!(
        back.version,
        away.version + 1,
        "a write moves the version on"
    );
    assert_eq!(
        actions::list(&handle, Page::default(), false)
            .await?
            .rows
            .len(),
        1
    );

    // It carries the version like every other write: somebody holding a stale
    // copy cannot undo an archive they never saw.
    let err = actions::restore(&handle, &made.id, away.version)
        .await
        .expect_err("a stale restore must be refused");
    assert_eq!(err.code, "partners.stale");
    Ok(())
}

/// A partner created with a blank or padded value is stored the way an updated
/// one is.
///
/// `update` put both of these through `tidy` and `create` did not, so the same
/// column had two ways to be empty depending on which door the row came in by:
/// a cleared box arrived as `""` and was stored as `""`, and a pasted
/// `" 1234567890 "` kept its padding so a later lookup missed it. Anything
/// asking "does this partner have an e-mail" then answered yes for a partner
/// with none — and re-saving the same partner silently changed the stored
/// value, because the update path cleaned what the create path had kept.
#[tokio::test]
async fn a_partner_is_stored_the_same_way_whichever_door_it_came_in_by() -> Result<()> {
    let handle = ready().await?;

    let created = actions::create(
        &handle,
        NewPartner {
            code: None,
            name: "Acme".into(),
            kind: Kind::Customer,
            // A browser clearing a box sends the empty string, and somebody
            // pasting from a spreadsheet brings the spaces with them.
            tax_number: Some("  1234567890  ".into()),
            email: Some("   ".into()),
            phone: None,
            address: None,
            city: None,
            ..NewPartner::default()
        },
    )
    .await?;

    assert_eq!(
        created.tax_number.as_deref(),
        Some("1234567890"),
        "a pasted value keeps its padding and a later lookup misses it"
    );
    assert_eq!(
        created.email, None,
        "a blank box is nobody writing anything, not an address that is empty"
    );
    Ok(())
}

/// The client's own rule for `checks = ["email"]`, transcribed from
/// `src/apps/web/src/checks.ts`: something, an `@`, something, and no spaces.
///
/// Here so that this test asks the same question the browser asks, rather than
/// a question somebody made up beside it. The server is allowed to be stricter
/// — that is what "the server stays the authority" means — but it is never
/// allowed to be looser, and that is what is asserted below.
fn the_browser_would_accept(value: &str) -> bool {
    let trimmed = value.trim();
    match trimmed.split_once('@') {
        Some((before, after)) => {
            !before.is_empty()
                && !after.is_empty()
                && !trimmed.contains(char::is_whitespace)
                && !after.contains('@')
        }
        None => false,
    }
}

/// Every field a screen of this module declares `checks = ["email"]` on is
/// refused at the door too, with the code the browser already shows.
///
/// `partners/surfaces/form.toml` declared the check and only the browser read
/// it. Anything else calling `partners.create` — an agent through `mcp.rs`, a
/// script, the browser's own request replayed — posted `sadfsadf` and the
/// column took it; the junk address survived a reload and came back on the
/// list. Meanwhile the importer refused the same value. One rule, three doors,
/// three answers.
///
/// The fields are read off the surface rather than named here, so a `checks`
/// added to another box tomorrow is covered by this test without it being
/// edited.
#[tokio::test]
async fn an_address_the_form_refuses_is_refused_at_the_door() -> Result<()> {
    let handle = ready().await?;

    // What the browser refuses. Each is a value a person can type, and each
    // one was stored before this rule existed.
    const JUNK: [&str; 5] = ["sadfsadf", "a@b c", "no-at-sign", "@alan.com", "ad@"];
    // What the browser accepts and an ordinary workspace uses. `dev@localhost`
    // is here on purpose: a rule that wanted a dot after the `@` refused the
    // development account at the door, and every test with it.
    const GOOD: [&str; 3] = [
        "ad@alan.com",
        "dev@localhost",
        "Ali.Veli+etiket@alan.com.tr",
    ];

    let mut checked = 0;
    for (surface, text) in xlarge_module_partners::SURFACES {
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("parses");
        for component in &def.components {
            if component.component_type != "Field" {
                continue;
            }
            let declares_email = component
                .properties
                .get("checks")
                .and_then(|value| value.as_array())
                .is_some_and(|checks| {
                    checks
                        .iter()
                        .any(|check| check.as_str() == Some(xlarge_catalog::check::EMAIL))
                });
            if !declares_email {
                continue;
            }
            let field = component
                .properties
                .get("field")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| panic!("{surface}: a Field names the column it writes"));
            checked += 1;

            for junk in JUNK {
                assert!(
                    !the_browser_would_accept(junk),
                    "the sample {junk:?} is not one the browser refuses; the test is wrong"
                );
                let mut input = serde_json::Map::new();
                input.insert("name".into(), serde_json::json!("Acme"));
                input.insert(field.into(), serde_json::json!(junk));
                let outcome = actions::create(
                    &handle,
                    serde_json::from_value(serde_json::Value::Object(input))
                        .expect("a payload a client could have sent"),
                )
                .await;
                let err = match outcome {
                    Ok(stored) => panic!(
                        "{surface}: `{field}` stored {junk:?}, which the browser refuses \
                         — partner {} came back holding {:?}",
                        stored.code, stored.email
                    ),
                    Err(err) => err,
                };
                assert_eq!(
                    err.code, "field.not_an_email",
                    "{surface}: `{field}` must answer with the code the browser shows"
                );
                assert_eq!(
                    err.field.as_deref(),
                    Some(field),
                    "and must name the box the person has to fix"
                );
            }

            // And the same rule on the way through an update: a partner saved
            // with a good address must not be editable into a bad one.
            let mut good = serde_json::Map::new();
            good.insert("name".into(), serde_json::json!("Acme"));
            good.insert(field.into(), serde_json::json!(GOOD[0]));
            let made = actions::create(
                &handle,
                serde_json::from_value(serde_json::Value::Object(good)).expect("a payload"),
            )
            .await?;
            let mut edit = serde_json::Map::new();
            edit.insert("version".into(), serde_json::json!(made.version));
            edit.insert(field.into(), serde_json::json!(JUNK[0]));
            let err = actions::update(
                &handle,
                &made.id,
                serde_json::from_value(serde_json::Value::Object(edit)).expect("a change"),
            )
            .await
            .expect_err("an update must be refused the same way a create is");
            assert_eq!(err.code, "field.not_an_email");
            assert_eq!(err.field.as_deref(), Some(field));
            assert_eq!(
                actions::get(&handle, &made.id).await?.email.as_deref(),
                Some(GOOD[0]),
                "and the refused write changed nothing"
            );

            // What the browser lets through still goes through, so the rule is
            // not simply "refuse everything".
            for address in GOOD {
                assert!(the_browser_would_accept(address), "{address:?}");
                let mut input = serde_json::Map::new();
                input.insert("name".into(), serde_json::json!("Globex"));
                input.insert(field.into(), serde_json::json!(address));
                let made = actions::create(
                    &handle,
                    serde_json::from_value(serde_json::Value::Object(input)).expect("a payload"),
                )
                .await?;
                assert_eq!(made.email.as_deref(), Some(address));
            }

            // An empty box is not a bad address: the check has nothing to say
            // about one, in the browser and here.
            let blank = actions::create(&handle, named("Initech")).await?;
            assert_eq!(blank.email, None);
        }
    }
    assert_eq!(
        checked, 1,
        "the partner form declares one address box; if that changed, read this test again"
    );
    Ok(())
}

/// A refusal names a field the screen has, or names none.
///
/// `partners` read serde's message and took whatever was between the first pair
/// of backticks. That is the field name for a missing field and the *value* for
/// a wrong type — so `partners.update` with a numeric tax number was refused
/// with `field: "1234567890"`: no screen has that field, so the mark landed
/// nowhere, and the person's own data travelled back in the slot meant for a
/// field name.
#[tokio::test]
async fn a_refusal_never_names_the_callers_own_value_as_a_field() -> Result<()> {
    let handle = ready().await?;
    let partner = actions::create(&handle, named("Acme")).await?;

    let definitions = actions::definitions();
    let update = definitions
        .iter()
        .find(|def| def.name == "partners.update")
        .expect("partners.update");

    // A number where a string belongs. Serde does not say which field, so
    // neither do we — and an unnamed refusal is shown against the form, which
    // is honest.
    let refusal = xlarge_platform::error::AppError::bad_input(
        &serde_json::from_value::<xlarge_module_partners::model::PartnerEdit>(serde_json::json!({
            "version": partner.version,
            "taxNumber": 1234567890,
        }))
        .expect_err("a number is not a tax number"),
    );
    assert_eq!(refusal.code, "action.bad_input");
    assert_eq!(
        refusal.field, None,
        "the caller's own value must never travel back as a field name, and this one was \
         reported as the field `1234567890`"
    );

    // And a field that really is missing is named.
    let named_field = xlarge_platform::error::AppError::bad_input(
        &serde_json::from_value::<xlarge_module_partners::model::PartnerEdit>(
            serde_json::json!({}),
        )
        .expect_err("version is required"),
    );
    assert_eq!(named_field.field.as_deref(), Some("version"));
    let _ = update;
    Ok(())
}

/// A tax number is the tax authority's: ten digits for a company and eleven
/// for a person, check digits right, and one partner's (spec 020).
#[tokio::test]
async fn a_tax_number_is_checked_and_is_one_partner_s() -> Result<()> {
    use xlarge_module_partners::actions::tax_number_checked;
    for good in ["1234567890", "0010000009", "10000000146", " 123 456 7890 "] {
        let checked = tax_number_checked(Some(good.into()));
        assert!(checked.is_ok(), "{good}: {checked:?}");
    }
    for bad in ["1234567891", "12345", "abcdefghij", "00000000000"] {
        assert!(
            tax_number_checked(Some(bad.into())).is_err(),
            "{bad} was taken"
        );
    }
    Ok(())
}

/// Two partners may have no tax number. One number is one partner's even when
/// the count event is not what stops the second write: two creates at once
/// both used to see no other row and both commit.
#[tokio::test]
async fn one_tax_number_is_one_partner_even_without_the_count_event() -> Result<()> {
    let handle = ready().await?;
    actions::create(&handle, named("Ada")).await?;
    actions::create(&handle, named("Bob")).await?;
    handle
        .conn()
        .query("REMOVE EVENT partner_tax_number_is_one_partner_s ON TABLE partner")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let first = actions::create(
        &handle,
        NewPartner {
            tax_number: Some("1234567890".into()),
            ..named("Cem")
        },
    )
    .await?;
    let second = actions::create(
        &handle,
        NewPartner {
            tax_number: Some("1234567890".into()),
            ..named("Duru")
        },
    )
    .await;
    assert_eq!(
        second.expect_err("one tax number").code,
        "partners.tax_number_taken"
    );
    assert_eq!(first.tax_number.as_deref(), Some("1234567890"));
    Ok(())
}

/// The district, and a person's name in the two parts an e-invoice writes:
/// each is optional, kept trimmed, cleared by an empty box, and what another
/// module reads for the file.
#[tokio::test]
async fn a_partner_keeps_a_district_and_a_persons_two_names() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(
        &handle,
        NewPartner {
            district: Some(" Konak ".into()),
            first_name: Some("Ada".into()),
            family_name: Some("Kaya".into()),
            ..named("Ada Kaya")
        },
    )
    .await?;
    let read = xlarge_module_partners::published::fiscal_of(&handle, &made.id)
        .await?
        .expect("the partner");
    assert_eq!(read.district.as_deref(), Some("Konak"));
    assert_eq!(read.first_name.as_deref(), Some("Ada"));
    assert_eq!(read.family_name.as_deref(), Some("Kaya"));

    let long = "x".repeat(81);
    for (field, code) in [
        ("district", "partners.bad_district"),
        ("firstName", "partners.bad_person_name"),
        ("familyName", "partners.bad_person_name"),
    ] {
        let err = actions::update(
            &handle,
            &made.id,
            serde_json::from_value(serde_json::json!({ "version": made.version, field: long }))
                .expect("a change"),
        )
        .await
        .expect_err(field);
        assert_eq!(err.code, code, "{field}");
    }
    let cleared = actions::update(
        &handle,
        &made.id,
        serde_json::from_value(serde_json::json!({ "version": made.version, "district": "" }))
            .expect("a change"),
    )
    .await?;
    assert_eq!(cleared.district, None);
    assert_eq!(cleared.first_name.as_deref(), Some("Ada"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn first_sign_in_names_only_the_placeholder_partner() -> Result<()> {
    use xlarge_platform::{context::Ctx, identity};
    let db = Db::in_memory().await?;
    for (key, initial, expected) in [
        ("acme", "acme", "Northwind Lab"),
        ("east", "Already corrected", "Already corrected"),
    ] {
        tenant::create(
            &db,
            NewTenant {
                key: key.into(),
                name: "Northwind Lab".into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await?;
        let handle = ready_in(&db, key).await?;
        let own = actions::create(&handle, named(initial)).await?;
        identity::set_company_partner(&handle, "the", &own.id).await?;
        let email = "owner@example.com";
        let password = "a long enough password";
        identity::create_user(
            &handle,
            identity::NewUser {
                email: email.into(),
                name: "Owner".into(),
                role: identity::Role::Owner,
                password: Some(password.into()),
            },
        )
        .await?;
        let grant = identity::sign_in(&handle, email, password).await?;
        let start = std::sync::Arc::new(tokio::sync::Barrier::new(8));
        let mut sessions = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let db = db.clone();
            let token = grant.token.clone();
            let start = start.clone();
            sessions.spawn(async move {
                start.wait().await;
                Ctx::open(&db, &Store::in_memory(), key, &token)
                    .await
                    .map(|_| ())
            });
        }
        while let Some(result) = sessions.join_next().await {
            result.expect("sign-in task")?;
        }
        assert_eq!(
            identity::company_of(&handle, "the").await?.name,
            "Northwind Lab"
        );
        let stored: Vec<String> = handle
            .conn()
            .query("SELECT VALUE name FROM partner")
            .await?
            .take(0)?;
        assert_eq!(stored, [expected]);
        let card = actions::get(&handle, &own.id).await?;
        assert_eq!(card.name, expected);
        assert_eq!(card.code, own.code);
    }
    Ok(())
}

#[tokio::test]
async fn startup_repairs_only_a_linked_placeholder_once() -> Result<()> {
    use xlarge_platform::{company_partner, identity};
    for (initial, expected) in [
        ("Company", "Workshop"),
        ("acme", "Workshop"),
        ("Manual", "Manual"),
    ] {
        let handle = ready().await?;
        let own = actions::create(&handle, named(initial)).await?;
        identity::set_company_partner(&handle, "the", &own.id).await?;
        identity::use_workspace_name(&handle, "Workshop").await?;
        // An ordinary request does not repair an older installation.
        company_partner::use_workspace_name(&handle, "Different workspace").await?;
        assert_eq!(actions::get(&handle, &own.id).await?.name, initial);
        company_partner::at_startup(&handle, "Different workspace").await?;
        let first = actions::get(&handle, &own.id).await?;
        assert_eq!(first.name, expected);
        company_partner::at_startup(&handle, "Different workspace").await?;
        let again = actions::get(&handle, &own.id).await?;
        assert_eq!(again.name, expected);
        assert_eq!(again.version, first.version);
        assert_eq!(again.code, own.code);
    }
    Ok(())
}

#[tokio::test]
async fn partner_pickers_filter_before_both_pages_of_a_search() -> Result<()> {
    use serde_json::json;
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = ready_in(&db, "acme").await?;
    let ctx = xlarge_platform::context::Ctx::system(&db, &Store::in_memory(), "acme").await?;
    for (name, kind, email) in [
        ("Find buyer", Kind::Customer, true),
        ("Find seller", Kind::Supplier, true),
        ("Find both", Kind::Both, true),
        ("Find one", Kind::Both, true),
        ("Find two", Kind::Both, true),
        ("Find three", Kind::Both, true),
        ("Find silent", Kind::Supplier, false),
        ("Elsewhere", Kind::Both, true),
    ] {
        actions::create(
            &handle,
            NewPartner {
                kind,
                email: email.then(|| "sales@example.com".into()),
                ..named(name)
            },
        )
        .await?;
    }
    let list = actions::definitions()
        .into_iter()
        .find(|a| a.name == "partners.list")
        .expect("registered action");
    for (mut input, last) in [
        (json!({"kind":"customer"}), "Find buyer"),
        (
            json!({"kind":"supplier","emailRequired":true}),
            "Find seller",
        ),
    ] {
        // Searches of three rows or fewer are palette suggestions without a cursor.
        input["limit"] = json!(4);
        input["query"] = json!("find");
        let first = (list.handler)(ctx.clone(), input.clone()).await?;
        assert!(first["nextCursor"].is_string());
        input["cursor"] = first["nextCursor"].clone();
        let second = (list.handler)(ctx.clone(), input).await?;
        let mut names = Vec::new();
        for page in [&first, &second] {
            for row in page["rows"].as_array().expect("array of choices") {
                names.push(row["name"].as_str().expect("text value"));
            }
        }
        names.sort();
        let mut expected = ["Find both", "Find one", "Find three", "Find two", last];
        expected.sort();
        assert_eq!(names, expected);
        assert!(second["nextCursor"].is_null());
    }
    Ok(())
}
