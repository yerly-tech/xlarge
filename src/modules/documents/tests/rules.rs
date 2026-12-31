//! Documents, folders, required reading, signature requests and contracts
//! (spec 021), with a test for each thing that must not happen: a version
//! changed without a trace, a recalled document republished, a document lost
//! with its folder, a reading acknowledged by somebody else or twice, a
//! contract that skips a step or changes its terms as it moves.

use serde_json::json;
use xlarge_module_documents::model::{
    At, ContractChange, ContractFilter, DocumentChange, DocumentFilter, Filing, FolderChange,
    Handing, NewContract, NewDocument, NewFolder, NewSignature, Publishing, Recalling,
};
use xlarge_module_documents::{contracts, documents};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention, Store};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

pub(crate) struct World {
    pub db: Db,
    pub store: Store,
    pub handle: Handle,
    pub owner: Ctx,
    pub reader: Ctx,
    pub partner: String,
}

pub(crate) async fn ready() -> Result<World> {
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
    xlarge_module_documents::migrate(&handle).await?;
    xlarge_module_documents::extend(&handle).await?;
    xlarge_module_documents::seed(&handle).await?;
    for module in ["partners", "documents", "sales"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    for (email, name, role) in [
        ("owner@example.com", "Owner", Role::Owner),
        ("reader@example.com", "Reader", Role::Staff),
        ("other@example.com", "Other", Role::Operator),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: name.into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
    }
    let store = Store::in_memory();
    let owner = acting(&db, &store, &handle, "owner@example.com").await?;
    let reader = acting(&db, &store, &handle, "reader@example.com").await?;
    let partner = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    Ok(World {
        db,
        store,
        handle,
        owner,
        reader,
        partner,
    })
}

async fn acting(db: &Db, store: &Store, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, store, "acme", &grant.token).await
}

async fn a_file(world: &World, name: &str) -> Result<String> {
    Ok(files::attach(
        &world.handle,
        &world.store,
        &TenantId::parse("acme")?,
        "owner@example.com",
        NewAttachment {
            name,
            content_type: "application/pdf",
            bytes: format!("%PDF-1.7 {name}").into_bytes(),
            about: None,
            retention: Retention::Ordinary,
        },
    )
    .await?
    .id)
}

fn new_document(title: &str, file: Option<String>) -> NewDocument {
    NewDocument {
        title: title.into(),
        category: Some("Procedure".into()),
        partner: None,
        note: None,
        reference: Some("Quality binder".into()),
        file,
        review_on: None,
    }
}

async fn direct(handle: &Handle, statement: &str, id: &str) -> Result<()> {
    handle
        .conn()
        .query(statement)
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

fn refused_with(result: Result<()>, code: &str) {
    match result {
        Ok(()) => panic!("expected {code}, but the write went through"),
        Err(err) => assert!(
            err.code == code || format!("{err:?}").contains(code),
            "expected {code}, got {err:?}"
        ),
    }
}

/// A document is numbered and keeps its file; a new version puts the one in
/// force into the history exactly as it was; what it says never changes
/// without a version; recalled once, with a reason, it takes no new version
/// and is never deleted.
// invariant 830
// invariant 842
// invariant 844
#[tokio::test]
async fn a_new_version_keeps_the_old_one_exactly_and_a_recall_is_final() -> Result<()> {
    let world = ready().await?;
    let first = a_file(&world, "procedure-v1.pdf").await?;
    let document = documents::register(
        &world.owner,
        new_document("Sample receipt", Some(first.clone())),
    )
    .await?;
    assert_eq!(document.row.number, "DOK-2026-0001");
    assert_eq!(document.row.revision, 1);
    assert_eq!(document.row.file.as_deref(), Some(first.as_str()));
    assert_eq!(document.row.file_name.as_deref(), Some("procedure-v1.pdf"));
    assert_eq!(
        files::get(&world.handle, &first).await?.about.as_deref(),
        Some(format!("document:{}", document.row.id).as_str())
    );

    let err = documents::publish(
        &world.owner,
        Publishing {
            id: document.row.id.clone(),
            version: document.row.version,
            title: None,
            reference: None,
            file: None,
        },
    )
    .await
    .expect_err("a version that says nothing");
    assert_eq!(err.code, "documents.version_says_nothing");
    let second = a_file(&world, "procedure-v2.pdf").await?;
    let now = documents::publish(
        &world.owner,
        Publishing {
            id: document.row.id.clone(),
            version: document.row.version,
            title: Some("Sample receipt and labelling".into()),
            reference: None,
            file: Some(Some(second.clone())),
        },
    )
    .await?;
    assert_eq!(now.row.revision, 2);
    assert_eq!(now.row.title, "Sample receipt and labelling");
    assert_eq!(now.revisions.len(), 1);
    let kept = &now.revisions[0];
    assert_eq!(kept.revision, 1);
    assert_eq!(kept.title, "Sample receipt");
    assert_eq!(kept.file.as_deref(), Some(first.as_str()));
    assert_eq!(kept.reference.as_deref(), Some("Quality binder"));

    // Straight to the database: no title, file or version moves without the
    // history, and the history never changes.
    for statement in [
        "UPDATE type::record('document', $id) SET title = 'Changed', version = version + 1",
        "UPDATE type::record('document', $id) SET revision = revision + 1, version = version + 1",
    ] {
        refused_with(
            direct(&world.handle, statement, &now.row.id).await,
            "documents.",
        );
    }
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('document_revision', $id) SET title = 'Changed'",
            &kept.id,
        )
        .await,
        "readonly",
    );
    refused_with(
        direct(
            &world.handle,
            "DELETE type::record('document_revision', $id)",
            &kept.id,
        )
        .await,
        "documents.revision_kept",
    );
    refused_with(
        direct(
            &world.handle,
            "DELETE type::record('document', $id)",
            &now.row.id,
        )
        .await,
        "documents.kept",
    );

    let err = documents::recall(
        &world.owner,
        Recalling {
            id: now.row.id.clone(),
            version: now.row.version,
            recall_reason: Some(" ".into()),
        },
    )
    .await
    .expect_err("no reason");
    assert_eq!(err.code, "documents.recall_needs_a_reason");
    let recalled = documents::recall(
        &world.owner,
        Recalling {
            id: now.row.id.clone(),
            version: now.row.version,
            recall_reason: Some("Replaced by the new procedure".into()),
        },
    )
    .await?;
    assert_eq!(recalled.row.state, "recalled");
    assert_eq!(
        recalled.row.recalled_by.as_deref(),
        Some("owner@example.com")
    );
    for result in [
        documents::recall(
            &world.owner,
            Recalling {
                id: recalled.row.id.clone(),
                version: recalled.row.version,
                recall_reason: Some("Again".into()),
            },
        )
        .await
        .map(|_| ()),
        documents::publish(
            &world.owner,
            Publishing {
                id: recalled.row.id.clone(),
                version: recalled.row.version,
                title: None,
                reference: Some(Some("New binder".into())),
                file: None,
            },
        )
        .await
        .map(|_| ()),
    ] {
        assert_eq!(result.expect_err("recalled").code, "documents.recalled");
    }
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('document', $id) SET state = 'active', version = version + 1",
            &recalled.row.id,
        )
        .await,
        "documents.recalled",
    );
    Ok(())
}

/// A new version keeps the file or the reference the caller left out, and
/// clears one only when an empty value was sent on purpose.
#[tokio::test]
async fn a_new_version_keeps_the_file_or_reference_the_caller_left_out() -> Result<()> {
    let world = ready().await?;
    let first = a_file(&world, "binder-v1.pdf").await?;
    let document =
        documents::register(&world.owner, new_document("Binder", Some(first.clone()))).await?;
    let second = a_file(&world, "binder-v2.pdf").await?;
    let with_file = documents::publish(
        &world.owner,
        Publishing {
            id: document.row.id.clone(),
            version: document.row.version,
            title: None,
            reference: None,
            file: Some(Some(second.clone())),
        },
    )
    .await?;
    assert_eq!(with_file.row.revision, 2);
    assert_eq!(with_file.row.file.as_deref(), Some(second.as_str()));
    assert_eq!(with_file.row.file_name.as_deref(), Some("binder-v2.pdf"));
    assert_eq!(
        with_file.row.reference.as_deref(),
        Some("Quality binder"),
        "a reference the caller left out stays in force"
    );
    assert_eq!(
        with_file.revisions[0].reference.as_deref(),
        Some("Quality binder")
    );
    assert_eq!(with_file.revisions[0].file.as_deref(), Some(first.as_str()));

    let with_reference = documents::publish(
        &world.owner,
        Publishing {
            id: document.row.id.clone(),
            version: with_file.row.version,
            title: None,
            reference: Some(Some("Bench copy".into())),
            file: None,
        },
    )
    .await?;
    assert_eq!(with_reference.row.reference.as_deref(), Some("Bench copy"));
    assert_eq!(
        with_reference.row.file.as_deref(),
        Some(second.as_str()),
        "a file the caller left out stays in force"
    );
    assert_eq!(
        with_reference.row.file_name.as_deref(),
        Some("binder-v2.pdf")
    );

    // Null names the reference in order to clear it. The file was not named,
    // so the file in force stays.
    let cleared = documents::publish(
        &world.owner,
        serde_json::from_value(json!({
            "id": document.row.id,
            "version": with_reference.row.version,
            "reference": null,
        }))
        .expect("null is a mentioned clear"),
    )
    .await?;
    assert_eq!(cleared.row.reference, None, "null clears the reference");
    assert_eq!(cleared.row.file.as_deref(), Some(second.as_str()));
    assert_eq!(cleared.row.file_name.as_deref(), Some("binder-v2.pdf"));

    let blank = documents::publish(
        &world.owner,
        serde_json::from_value(json!({
            "id": document.row.id,
            "version": cleared.row.version,
            "reference": "  ",
            "file": second,
        }))
        .expect("a blank is a mentioned clear"),
    )
    .await?;
    assert_eq!(blank.row.reference, None, "a blank reference clears it");
    assert_eq!(blank.row.file.as_deref(), Some(second.as_str()));
    Ok(())
}

/// A document is filed in folders that exist, once in each; filing and
/// taking out touch nothing about it, and taking it out of a folder it is not
/// in does nothing. A deleted folder's subfolders move to the root, and a
/// document filed only there is on the list of documents in no folder.
// invariant 825
// invariant 833
// invariant 835
// invariant 836
// invariant 837
// invariant 854
#[tokio::test]
async fn a_folder_goes_and_nothing_filed_in_it_is_lost() -> Result<()> {
    let world = ready().await?;
    let quality = documents::add_folder(
        &world.owner,
        NewFolder {
            name: "Quality".into(),
            parent: None,
        },
    )
    .await?;
    let procedures = documents::add_folder(
        &world.owner,
        NewFolder {
            name: "Procedures".into(),
            parent: Some(quality.id.clone()),
        },
    )
    .await?;
    let err = documents::add_folder(
        &world.owner,
        NewFolder {
            name: "Nowhere".into(),
            parent: Some("no-such-folder".into()),
        },
    )
    .await
    .expect_err("a parent that does not exist");
    assert_eq!(err.code, "documents.no_such_folder");
    let err = documents::update_folder(
        &world.owner,
        FolderChange {
            id: quality.id.clone(),
            version: quality.version,
            name: None,
            parent: Some(Some(procedures.id.clone())),
        },
    )
    .await
    .expect_err("inside its own subfolder");
    assert_eq!(err.code, "documents.folder_in_itself");

    let only_here =
        documents::register(&world.owner, new_document("Only in quality", None)).await?;
    let in_both = documents::register(&world.owner, new_document("In both", None)).await?;
    let filing = |id: &str, folder: &str| Filing {
        id: id.into(),
        folder: folder.into(),
    };
    for (id, folder) in [
        (&only_here.row.id, &quality.id),
        (&in_both.row.id, &quality.id),
        (&in_both.row.id, &procedures.id),
        (&in_both.row.id, &procedures.id),
    ] {
        documents::file_into(&world.owner, filing(id, folder)).await?;
    }
    let both = documents::get(&world.handle, &in_both.row.id).await?;
    assert_eq!(both.folders.len(), 2, "once in each folder");
    assert_eq!(
        both.row.version, in_both.row.version,
        "filing touched nothing about it"
    );
    refused_with(
        direct(
            &world.handle,
            &format!(
                "CREATE document_in_folder SET document = type::record('document', $id),
                     folder = type::record('document_folder', '{}')",
                procedures.id
            ),
            &in_both.row.id,
        )
        .await,
        "document_in_folder_once",
    );
    refused_with(
        direct(
            &world.handle,
            "CREATE document_in_folder SET document = type::record('document', $id),
                 folder = type::record('document_folder', 'gone')",
            &in_both.row.id,
        )
        .await,
        "folder",
    );
    let err = documents::file_into(&world.owner, filing(&in_both.row.id, "gone"))
        .await
        .expect_err("no such folder");
    assert_eq!(err.code, "documents.no_such_folder");
    // Out of a folder it is not in: nothing happens, and nothing is refused.
    let out = documents::take_out(&world.owner, filing(&only_here.row.id, &procedures.id)).await?;
    assert_eq!(out.folders.len(), 1);

    let quality = documents::folder(&world.handle, &quality.id).await?;
    assert_eq!(quality.documents.len(), 2);
    documents::delete_folder(
        &world.owner,
        At {
            id: quality.row.id.clone(),
            version: quality.row.version,
        },
    )
    .await?;
    let moved = documents::folder(&world.handle, &procedures.id).await?;
    assert_eq!(moved.row.parent, None, "the subfolder moved to the root");
    let unfiled = documents::unfiled(&world.handle, Page::default()).await?;
    let ids: Vec<&str> = unfiled.rows.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, [only_here.row.id.as_str()], "the company's rule");
    let listed = documents::list(&world.handle, Page::default(), DocumentFilter::default()).await?;
    assert_eq!(listed.rows.len(), 2, "both documents are still there");
    Ok(())
}

/// The version in force is handed to people — once each — and acknowledged
/// by each of them once, never by somebody else; the summary counts the rows.
// invariant 818
// invariant 820
// invariant 824
// invariant 843
#[tokio::test]
async fn required_reading_is_acknowledged_once_by_its_own_reader() -> Result<()> {
    let world = ready().await?;
    let document = documents::register(&world.owner, new_document("Safety rules", None)).await?;
    let handing = |person: Option<&str>, role: Option<&str>| Handing {
        id: document.row.id.clone(),
        person: person.map(str::to_string),
        role: role.map(str::to_string),
    };
    let handed = documents::hand(&world.owner, handing(Some("reader@example.com"), None)).await?;
    assert_eq!(handed.added, 1);
    let again = documents::hand(&world.owner, handing(None, Some("everybody"))).await?;
    assert_eq!(again.added, 2, "the reader is not handed it twice");
    assert_eq!(
        (
            again.reading.handed,
            again.reading.acknowledged,
            again.reading.pending
        ),
        (3, 0, 3)
    );
    let err = documents::hand(&world.owner, handing(Some("nobody@example.com"), None))
        .await
        .expect_err("nobody");
    assert_eq!(err.code, "documents.no_such_person");

    let mine = documents::my_reading(&world.reader).await?;
    assert_eq!(mine.rows.len(), 1);
    assert_eq!(mine.rows[0].id, document.row.id, "a row opens the document");
    assert!(
        documents::get_for(&world.reader, &document.row.id)
            .await?
            .to_acknowledge
    );
    let read = documents::acknowledge(&world.reader, &document.row.id).await?;
    assert!(read.acknowledged);
    let err = documents::acknowledge(&world.reader, &document.row.id)
        .await
        .expect_err("twice");
    assert_eq!(err.code, "documents.acknowledged_once");
    let stranger = acting(&world.db, &world.store, &world.handle, "other@example.com").await?;
    let other_reading: Vec<String> = {
        let mut response = world
            .handle
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM document_reading
                 WHERE person.email = 'owner@example.com'",
            )
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)?
    };
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('document_reading', $id) SET acknowledged_at = time::now(),
                 acknowledged_by = (SELECT VALUE id FROM app_user WHERE email = 'other@example.com')[0]",
            &other_reading[0],
        )
        .await,
        "documents.not_yours_to_acknowledge",
    );
    let summary = documents::get_for(&stranger, &document.row.id).await?;
    assert_eq!(
        (
            summary.reading.handed,
            summary.reading.acknowledged,
            summary.reading.pending
        ),
        (3, 1, 2)
    );
    assert!(documents::my_reading(&world.reader).await?.rows.is_empty());
    Ok(())
}

/// A signature request is for a document that exists; it starts pending with
/// no time, and is signed with the time or declined, each only from pending.
// invariant 838
// invariant 848
// invariant 849
#[tokio::test]
async fn a_signature_is_decided_once_from_pending() -> Result<()> {
    let world = ready().await?;
    let document =
        documents::register(&world.owner, new_document("Supply agreement", None)).await?;
    let err = documents::request_signature(
        &world.owner,
        NewSignature {
            id: "no-such-document".into(),
            signer_name: "Ayse".into(),
            signer_email: "ayse@example.com".into(),
        },
    )
    .await
    .expect_err("no document");
    assert_eq!(err.code, "documents.no_such_document");
    let asked = documents::request_signature(
        &world.owner,
        NewSignature {
            id: document.row.id.clone(),
            signer_name: "Ayse Demir".into(),
            signer_email: "Ayse@Example.com".into(),
        },
    )
    .await?;
    assert_eq!(asked.state, "pending");
    assert_eq!(asked.decided_at, None);
    assert_eq!(asked.signer_email, "ayse@example.com");
    let signed = documents::decide_signature(
        &world.owner,
        At {
            id: asked.id.clone(),
            version: asked.version,
        },
        "signed",
    )
    .await?;
    assert_eq!(signed.state, "signed");
    assert!(signed.decided_at.is_some());
    let err = documents::decide_signature(
        &world.owner,
        At {
            id: signed.id.clone(),
            version: signed.version,
        },
        "declined",
    )
    .await
    .expect_err("signed already");
    assert_eq!(err.code, "documents.signature_decided");
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('signature_request', $id) SET state = 'declined', version = version + 1",
            &signed.id,
        )
        .await,
        "documents.signature_decided",
    );
    refused_with(
        direct(
            &world.handle,
            "CREATE signature_request SET document = type::record('document', 'gone'),
                 signer_name = 'X', signer_email = 'x@example.com',
                 requested_by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0]",
            "",
        )
        .await,
        "document",
    );
    Ok(())
}

fn a_contract(world: &World, ends: Option<&str>) -> NewContract {
    NewContract {
        title: "Water analysis".into(),
        partner: world.partner.clone(),
        kind: None,
        starts_on: "2026-01-01".into(),
        ends_on: ends.map(str::to_string),
        value: Some(rust_decimal::Decimal::from(120_000)),
        currency: Some("try".into()),
        renewal: Some("notice".into()),
        renewal_months: None,
        document: None,
        note: None,
    }
}

/// A contract is with a partner that exists, starts as a draft, and moves
/// only along its steps, each step moving nothing else; past the draft, each
/// change of terms keeps the terms before, and a terminated contract is
/// closed. Expiring soon is worked out from the day it is asked.
// invariant 821
// invariant 834
// invariant 845
// invariant 846
// invariant 847
#[tokio::test]
async fn a_contract_moves_along_its_steps_and_keeps_its_amendments() -> Result<()> {
    let world = ready().await?;
    let mut wrong = a_contract(&world, None);
    wrong.partner = "no-such-partner".into();
    let err = contracts::create(&world.owner, wrong)
        .await
        .expect_err("no partner");
    assert_eq!(err.code, "documents.no_such_partner");
    let mut backwards = a_contract(&world, Some("2025-12-31"));
    backwards.title = "Backwards".into();
    let err = contracts::create(&world.owner, backwards)
        .await
        .expect_err("ends first");
    assert!(err.code.contains("ends_before_it_starts"), "{err:?}");
    refused_with(
        direct(
            &world.handle,
            "CREATE contract SET number = 'SZL-2026-9999', title = 'Direct', state = 'active',
                 partner = type::record('partner', $id), starts_on = '2026-01-01',
                 created_by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0]",
            &world.partner,
        )
        .await,
        "documents.contract_starts_as_a_draft",
    );

    let contract = contracts::create(&world.owner, a_contract(&world, Some("2026-10-20"))).await?;
    assert_eq!(contract.row.number, "SZL-2026-0001");
    assert_eq!(contract.row.state, "draft");
    assert_eq!(contract.row.currency.as_deref(), Some("TRY"));
    assert!(!contract.expiring, "a draft is not expiring");
    // A draft changes freely, and keeps no trail.
    let contract = contracts::update(
        &world.owner,
        ContractChange {
            id: contract.row.id.clone(),
            version: contract.row.version,
            title: Some("Water analysis 2026".into()),
            partner: None,
            kind: None,
            starts_on: None,
            ends_on: None,
            value: None,
            currency: None,
            renewal: None,
            renewal_months: None,
            document: None,
            note: None,
        },
    )
    .await?;
    assert!(contract.amendments.is_empty());
    let at = |c: &xlarge_module_documents::model::Contract| At {
        id: c.row.id.clone(),
        version: c.row.version,
    };
    let err = contracts::step(&world.owner, at(&contract), &["active"], "expired")
        .await
        .expect_err("a draft does not expire");
    assert_eq!(err.code, "documents.contract_cannot_move");
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('contract', $id) SET state = 'terminated', version = version + 1",
            &contract.row.id,
        )
        .await,
        "documents.contract_cannot_move",
    );
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('contract', $id) SET state = 'active', title = 'Sneaked',
                 version = version + 1",
            &contract.row.id,
        )
        .await,
        "documents.a_step_moves_alone",
    );
    let active = contracts::step(&world.owner, at(&contract), &["draft"], "active").await?;
    assert_eq!(active.row.title, "Water analysis 2026");
    assert!(
        active.expiring,
        "ends on 20 October, within thirty days of 30 September"
    );
    let soon = contracts::list(
        &world.owner,
        Page::default(),
        ContractFilter {
            state: None,
            kind: None,
            expiring: Some("yes".into()),
        },
    )
    .await?;
    assert_eq!(soon.rows.len(), 1);

    let amended = contracts::update(
        &world.owner,
        ContractChange {
            id: active.row.id.clone(),
            version: active.row.version,
            title: None,
            partner: None,
            kind: None,
            starts_on: None,
            ends_on: Some(Some("2027-10-20".into())),
            value: Some(Some(rust_decimal::Decimal::from(150_000))),
            currency: None,
            renewal: None,
            renewal_months: None,
            document: None,
            note: None,
        },
    )
    .await?;
    assert_eq!(amended.amendments.len(), 1);
    let before = &amended.amendments[0];
    assert_eq!(before.ends_on.as_deref(), Some("2026-10-20"));
    assert_eq!(before.value, Some(rust_decimal::Decimal::from(120_000)));
    assert_eq!(
        amended.row.state, "active",
        "a change of terms moves no state"
    );
    assert!(!amended.expiring);
    refused_with(
        direct(
            &world.handle,
            &format!(
                "DELETE contract_amendment WHERE contract = type::record('contract', '{}')",
                amended.row.id
            ),
            "",
        )
        .await,
        "documents.amendment_kept",
    );

    let expired = contracts::step(&world.owner, at(&amended), &["active"], "expired").await?;
    let renewed = contracts::step(&world.owner, at(&expired), &["expired"], "active").await?;
    let ended = contracts::step(&world.owner, at(&renewed), &["active"], "terminated").await?;
    assert!(!ended.open);
    let err = contracts::update(
        &world.owner,
        ContractChange {
            id: ended.row.id.clone(),
            version: ended.row.version,
            title: Some("After the end".into()),
            partner: None,
            kind: None,
            starts_on: None,
            ends_on: None,
            value: None,
            currency: None,
            renewal: None,
            renewal_months: None,
            document: None,
            note: None,
        },
    )
    .await
    .expect_err("terminated");
    assert_eq!(err.code, "documents.contract_closed");
    let err = contracts::step(&world.owner, at(&ended), &["expired"], "active")
        .await
        .expect_err("terminated is the end");
    assert_eq!(err.code, "documents.contract_cannot_move");
    Ok(())
}

/// Thirty days before a document's review date and a contract's end the
/// managers are told — once per document or contract and date.
// invariant 179
#[tokio::test]
async fn the_review_and_the_contract_end_are_told_ahead() -> Result<()> {
    let world = ready().await?;
    let mut due = new_document("Calibration procedure", None);
    due.review_on = Some("2026-10-15".into());
    let document = documents::register(&world.owner, due).await?;
    let mut later = new_document("Archive procedure", None);
    later.review_on = Some("2027-03-01".into());
    documents::register(&world.owner, later).await?;
    let contract = contracts::create(&world.owner, a_contract(&world, Some("2026-10-25"))).await?;
    contracts::step(
        &world.owner,
        At {
            id: contract.row.id.clone(),
            version: contract.row.version,
        },
        &["draft"],
        "active",
    )
    .await?;

    let first = xlarge_platform::notify::evaluate(&world.owner).await?;
    assert_eq!(first.broken, 0);
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT code, role, params.number AS number FROM notification
             WHERE string::starts_with(code, 'documents.') ORDER BY code",
        )
        .await
        .map_err(AppError::from)?;
    let told: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let said: Vec<(String, String)> = told
        .iter()
        .map(|row| {
            (
                row["code"].as_str().unwrap_or("").to_string(),
                row["number"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    assert_eq!(
        said,
        [
            (
                "documents.alert.contract_ending".to_string(),
                contract.row.number.clone()
            ),
            (
                "documents.alert.review_due".to_string(),
                document.row.number.clone()
            ),
        ]
    );
    assert_eq!(
        xlarge_platform::notify::evaluate(&world.owner)
            .await?
            .raised,
        0,
        "once"
    );

    // A new review date is new news.
    documents::update(
        &world.owner,
        DocumentChange {
            id: document.row.id.clone(),
            version: document.row.version,
            category: None,
            partner: None,
            note: None,
            review_on: Some(Some("2026-10-20".into())),
        },
    )
    .await?;
    assert_eq!(
        xlarge_platform::notify::evaluate(&world.owner)
            .await?
            .raised,
        1
    );
    Ok(())
}

/// Every rule this module names as held has a test above that says so.
#[test]
fn every_rule_held_is_tested() {
    let manifest = xlarge_module_documents::manifest().expect("a manifest");
    let source = include_str!("rules.rs");
    for rule in &manifest.invariants.held {
        assert!(
            source.contains(&format!("// invariant {rule}\n")),
            "rule {rule} is held without a test"
        );
    }
}

/// Two people changing one document at the version they both read: one change
/// is kept and the other is told the document moved, not that it was saved
/// (spec 072).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_changes_at_one_version_keep_one_and_refuse_the_other() -> Result<()> {
    let world = ready().await?;
    for round in 0..10 {
        let document =
            documents::register(&world.owner, new_document(&format!("Rules {round}"), None))
                .await?;
        let mut tasks = Vec::new();
        for day in ["2026-10-20", "2026-11-20"] {
            let ctx = world.owner.clone();
            let change = DocumentChange {
                id: document.row.id.clone(),
                version: document.row.version,
                category: None,
                partner: None,
                note: None,
                review_on: Some(Some(day.into())),
            };
            tasks.push(tokio::spawn(async move {
                documents::update(&ctx, change).await.map(|_| ())
            }));
        }
        let mut outcomes = Vec::new();
        for task in tasks {
            outcomes.push(
                task.await
                    .expect("a writer panicked")
                    .map_err(|err| err.code),
            );
        }
        outcomes.sort();
        assert_eq!(
            outcomes,
            vec![Ok(()), Err("documents.stale".to_string())],
            "round {round}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn late_documents_date_contracts() -> Result<()> {
    let world = ready().await?;
    let mut input = a_contract(&world, None);
    input.starts_on = "2025-12-31".into();
    assert_eq!(
        contracts::create(&world.owner, input).await?.row.number,
        "SZL-2025-0001"
    );
    Ok(())
}

#[tokio::test]
async fn year_end_automatic_renewal_runs_once_and_leaves_overdue_terms_for_review() -> Result<()> {
    let w = ready().await?;
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_module_documents::actions::definitions())?;
    xlarge_module_documents::seed(&w.handle).await?;
    let job = xlarge_platform::jobs::get(&w.handle, "documents.renew_due")
        .await?
        .expect("renewal job");
    assert_eq!(job.schedule, "daily");
    let system = Ctx::system(&w.db, &w.store, "acme").await?;
    for state in ["expired", "terminated"] {
        let mut input = a_contract(&w, Some("2026-09-30"));
        input.renewal = Some("automatic".into());
        input.renewal_months = Some(1);
        let draft = contracts::create(&w.owner, input).await?.row;
        let active = contracts::step(
            &w.owner,
            At {
                id: draft.id,
                version: draft.version,
            },
            &["draft"],
            "active",
        )
        .await?
        .row;
        let ended = contracts::step(
            &w.owner,
            At {
                id: active.id,
                version: active.version,
            },
            &["active"],
            state,
        )
        .await?;
        registry.call(&system, &job.action, json!({})).await?;
        let kept = contracts::get(&w.owner, &ended.row.id).await?;
        assert_eq!(kept.row.ends_on, ended.row.ends_on);
        assert!(kept.amendments.is_empty());
    }
    for (day, expected, count) in [
        ("2026-09-30", "2026-10-31", 1),
        ("2026-09-29", "2026-09-29", 0),
    ] {
        let mut input = a_contract(&w, Some(day));
        input.starts_on = "2026-09-01".into();
        input.renewal = Some("automatic".into());
        input.renewal_months = (count > 0).then_some(1);
        let draft = contracts::create(&w.owner, input).await?;
        let at = At {
            id: draft.row.id,
            version: draft.row.version,
        };
        let active = contracts::step(&w.owner, at, &["draft"], "active").await?;
        for _ in 0..2 {
            registry.call(&system, &job.action, json!({})).await?;
        }
        let now = contracts::get(&w.owner, &active.row.id).await?;
        assert_eq!(now.row.ends_on.as_deref(), Some(expected));
        assert_eq!(now.amendments.len(), count);
        if count == 0 {
            assert!(now.expiring);
        } else {
            let then =
                w.db.clone()
                    .with_clock(Clock::fixed("2026-10-31T09:00:00Z").unwrap());
            let owner = acting(&then, &w.store, &w.handle, "owner@example.com").await?;
            registry
                .call(&owner, "documents.renew_due", json!({}))
                .await?;
            let next = contracts::get(&owner, &active.row.id).await?;
            assert_eq!(next.row.ends_on.as_deref(), Some("2026-11-30"));
            assert_eq!(next.row.starts_on, "2026-09-01");
            assert_eq!(next.amendments.len(), 2);
        }
    }
    Ok(())
}

#[tokio::test]
async fn year_end_draft_contract_takes_a_fresh_number() -> Result<()> {
    let w = ready().await?;
    let draft = contracts::create(&w.owner, a_contract(&w, None)).await?;
    use xlarge_platform::series;
    let version = series::shown_one(&w.handle, "documents.contract", "UTC")
        .await?
        .unwrap()
        .version;
    series::change(
        &w.handle,
        "UTC",
        series::Changing {
            id: "documents.contract".into(),
            prefix: Some("AGR-".into()),
            padding: None,
            next_count: None,
            version,
        },
    )
    .await?;
    let change = serde_json::from_value(
        json!({"id":draft.row.id,"version":draft.row.version,"startsOn":"2027-01-01"}),
    )
    .unwrap();
    let moved = contracts::update(&w.owner, change).await?;
    assert_eq!(moved.row.number, "AGR-2027-0001");
    assert_eq!(
        contracts::create(&w.owner, a_contract(&w, None))
            .await?
            .row
            .number,
        "AGR-2026-0002"
    );
    Ok(())
}

async fn automatic(w: &World, start: &str, end: &str, months: i64) -> Result<String> {
    let mut input = a_contract(w, Some(end));
    input.starts_on = start.into();
    input.renewal_months = Some(months);
    input.renewal = Some("automatic".into());
    let draft = contracts::create(&w.owner, input).await?.row;
    Ok(contracts::step(
        &w.owner,
        At {
            id: draft.id,
            version: draft.version,
        },
        &["draft"],
        "active",
    )
    .await?
    .row
    .id)
}
async fn run_on(w: &World, on: &str) -> Result<()> {
    let db =
        w.db.clone()
            .with_clock(Clock::fixed(&format!("{on}T09:00:00Z")).expect("fixed renewal day"));
    let system = Ctx::system(&db, &w.store, "acme").await?;
    contracts::renew_due(&system).await?;
    Ok(())
}
#[tokio::test]
async fn year_end_month_and_leap_year_renewals() -> Result<()> {
    let w = ready().await?;
    let month = automatic(&w, "2027-01-01", "2027-01-31", 1).await?;
    let year = automatic(&w, "2027-01-01", "2027-12-31", 12).await?;
    run_on(&w, "2027-01-31").await?;
    assert_eq!(
        contracts::get(&w.owner, &month)
            .await?
            .row
            .ends_on
            .as_deref(),
        Some("2027-02-28")
    );
    run_on(&w, "2027-12-31").await?;
    assert_eq!(
        contracts::get(&w.owner, &year)
            .await?
            .row
            .ends_on
            .as_deref(),
        Some("2028-12-31")
    );
    Ok(())
}
#[tokio::test]
async fn year_end_missed_terms_and_one_bad_contract() -> Result<()> {
    let w = ready().await?;
    run_on(&w, "2026-09-30").await?;
    let bad = automatic(&w, "2026-09-01", "2026-09-30", 1).await?;
    direct(
        &w.handle,
        "UPDATE type::record('contract',$id) SET ends_on='2026-09-31',version+=1",
        &bad,
    )
    .await?;
    let id = automatic(&w, "2026-09-01", "2026-09-30", 1).await?;
    let later =
        w.db.clone()
            .with_clock(Clock::fixed("2026-12-05T09:00:00Z").unwrap());
    let handle = later.tenant(&TenantId::parse("acme")?).await?;
    for _ in 0..2 {
        xlarge_module_documents::migrate(&handle).await?;
        run_on(&w, "2026-12-05").await?;
    }
    let now = contracts::get(&w.owner, &id).await?;
    assert_eq!(now.row.ends_on.as_deref(), Some("2026-12-31"));
    assert_eq!(now.amendments.len(), 3);
    Ok(())
}
#[tokio::test]
async fn year_end_amended_end_does_not_multiply_the_original_term() -> Result<()> {
    let w = ready().await?;
    let id = automatic(&w, "2024-01-01", "2024-12-31", 12).await?;
    let change =
        serde_json::from_value(json!({"id":id,"version":2,"endsOn":"2026-12-31"})).unwrap();
    contracts::update(&w.owner, change).await?;
    run_on(&w, "2026-12-31").await?;
    assert_eq!(
        contracts::get(&w.owner, &id).await?.row.ends_on.as_deref(),
        Some("2027-12-31")
    );
    Ok(())
}

#[tokio::test]
async fn explicit_term_missing_needs_a_person() -> Result<()> {
    let w = ready().await?;
    let mut input = a_contract(&w, Some("2027-01-31"));
    input.renewal = Some("automatic".into());
    let draft = contracts::create(&w.owner, input).await?.row;
    let active = contracts::step(
        &w.owner,
        At {
            id: draft.id,
            version: draft.version,
        },
        &["draft"],
        "active",
    )
    .await?;
    run_on(&w, "2027-01-31").await?;
    let now = contracts::get(&w.owner, &active.row.id).await?;
    assert_eq!(now.row.ends_on, active.row.ends_on);
    assert!(now.expiring);
    assert_eq!(json!(now)["missingTerm"], true);
    assert_eq!(json!(now)["suggestedMonths"], 13);
    let listed = contracts::list(
        &w.owner,
        Page::default(),
        ContractFilter {
            expiring: Some("yes".into()),
            ..Default::default()
        },
    )
    .await?;
    assert!(listed.rows.iter().any(|r| r.id == now.row.id));
    Ok(())
}
#[tokio::test]
async fn explicit_term_keeps_the_day_even_after_edits() -> Result<()> {
    let w = ready().await?;
    let id = automatic(&w, "2026-01-01", "2036-12-31", 12).await?;
    let change = serde_json::from_value(
        json!({"id":id,"version":2,"endsOn":"2027-03-15","renewalMonths":12}),
    )
    .unwrap();
    contracts::update(&w.owner, change).await?;
    run_on(&w, "2027-03-15").await?;
    assert_eq!(
        contracts::get(&w.owner, &id).await?.row.ends_on.as_deref(),
        Some("2028-03-15")
    );
    let id = automatic(&w, "2026-12-31", "2027-01-30", 1).await?;
    run_on(&w, "2027-02-28").await?;
    assert_eq!(
        contracts::get(&w.owner, &id).await?.row.ends_on.as_deref(),
        Some("2027-03-30")
    );
    Ok(())
}

#[tokio::test]
async fn explicit_term_new_contract_accepts_typed_months() -> Result<()> {
    let w = ready().await?;
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_module_documents::actions::definitions())?;
    let made = registry
        .call(
            &w.owner,
            "documents.new_contract",
            json!({
                "title":"Annual agreement","partner":w.partner,"startsOn":"2027-01-01",
                "endsOn":"2027-12-31","renewal":"automatic","renewalMonths":"12"
            }),
        )
        .await?;
    assert_eq!(made["renewalMonths"], 12);
    let mut other = a_contract(&w, Some("2027-01-01"));
    other.renewal_months = Some(12);
    refused_with(
        contracts::create(&w.owner, other).await.map(|_| ()),
        "documents.term_requires_automatic",
    );
    Ok(())
}

#[tokio::test]
async fn explicit_term_update_accepts_typed_months() -> Result<()> {
    let w = ready().await?;
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_module_documents::actions::definitions())?;
    let id = automatic(&w, "2027-01-01", "2027-12-31", 12).await?;
    let changed = registry
        .call(
            &w.owner,
            "documents.update_contract",
            json!({
                "id":id,"version":2,"renewalMonths":"24"
            }),
        )
        .await?;
    assert_eq!(changed["renewalMonths"], 24);
    assert_eq!(changed["amendments"][0]["renewalMonths"], 12);
    Ok(())
}

#[tokio::test]
async fn explicit_term_note_keeps_the_first_end_day() -> Result<()> {
    let w = ready().await?;
    let id = automatic(&w, "2026-12-29", "2027-01-28", 1).await?;
    run_on(&w, "2027-01-28").await?;
    contracts::update(
        &w.owner,
        serde_json::from_value(json!({"id":id,"version":3,"note":"Updated note"})).unwrap(),
    )
    .await?;
    run_on(&w, "2027-02-28").await?;
    assert_eq!(
        contracts::get(&w.owner, &id).await?.row.ends_on.as_deref(),
        Some("2027-03-28")
    );
    Ok(())
}
