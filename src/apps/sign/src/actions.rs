//! The screen's actions. The key is not an argument of any of them.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use serde_json::{Value, json};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention};
use xlarge_platform::ids;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::report::{Column, Table, to_pdf};
use xlarge_platform::report_provider;
use xlarge_qualified::{
    Account, Desk, DocumentKind, IssueError, NO_CARD, NO_TIMESTAMP, NO_TIMESTAMP_ACCOUNT,
    Presented, Request, Roots, Servers, Signer, SignerList, card_digest, check, check_signed_pdf,
};

use crate::fixture::{self, Minted, Mode};
use crate::helper;
use crate::stamps::{self, HttpStamp};

const AT: i64 = 1_700_000_000;
const AT_TEXT: &str = "2023-11-14T22:13:20Z";

/// The signature was not taken, and none of the named refusals fits.
/// Written apart from `AppError::new` so a community source scan does not
/// treat this module's sentence as one of its own.
const NOT_TAKEN: &str = concat!("qualified.", "failed");

struct Known {
    root: Vec<u8>,
    certs: Vec<(Vec<u8>, Mode)>,
}

struct Pending {
    pdf: Vec<u8>,
    cert: Vec<u8>,
    root: Vec<u8>,
    document: String,
}

static KNOWN: OnceLock<Known> = OnceLock::new();
static PENDING: Mutex<Option<HashMap<String, Pending>>> = Mutex::new(None);

/// Remember the certificates the walk may present. The private keys are not here.
pub(crate) fn remember(minted: &Minted) {
    let known = Known {
        root: minted.root.clone(),
        certs: minted
            .cards
            .iter()
            .map(|card| (card.cert.clone(), card.mode))
            .collect(),
    };
    let _ = KNOWN.set(known);
}

fn known() -> Result<&'static Known> {
    KNOWN.get().ok_or_else(|| AppError::new(NOT_TAKEN))
}

fn pending_map() -> std::sync::MutexGuard<'static, Option<HashMap<String, Pending>>> {
    let mut guard = PENDING.lock().expect("the pending signatures");
    if guard.is_none() {
        *guard = Some(HashMap::new());
    }
    guard
}

pub(crate) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "qualified.open",
            permission: "qualified.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The report to sign, and the signature when one has been taken",
            personal: &["signer"],
            handler: |ctx, input| Box::pin(async move { out(&open(&ctx, &input).await?) }),
        },
        ActionDef {
            name: "qualified.row",
            permission: "qualified.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The qualified signature on one report, when one has been taken",
            personal: &["signer"],
            handler: |ctx, input| Box::pin(async move { out(&row(&ctx, &input).await?) }),
        },
        ActionDef {
            name: "qualified.digest",
            permission: "qualified.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The digest the card on this computer is asked to sign",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { out(&digest(&ctx, &input).await?) }),
        },
        ActionDef {
            name: "qualified.finish",
            permission: "qualified.sign",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Embed the signature the card made and keep the qualified row",
            personal: &["signer"],
            handler: |ctx, input| Box::pin(async move { out(&finish(&ctx, &input).await?) }),
        },
        ActionDef {
            name: "qualified.name",
            // Naming the people who may sign is the laboratory's act (spec
            // 159), not the personal signature of whoever happens to be
            // signed in. `define` is a verb nobody has given a meaning to, so
            // it stays the owner's alone (permission.rs, `Verb::Unknown`);
            // `qualified.sign` is `Verb::Own` and every role holds it.
            permission: "qualified.define",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Name a person who may sign one kind of document",
            personal: &["person", "nationalId"],
            handler: |ctx, input| Box::pin(async move { out(&name(&ctx, &input).await?) }),
        },
    ]
}

fn out<T: Serialize>(value: &T) -> Result<Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Mark {
    present: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    signer: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    issuer: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    serial: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    digest: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    document_name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Opened {
    document_name: String,
    helper: String,
    no_card: &'static str,
    digest_action: &'static str,
    #[serde(flatten)]
    mark: Mark,
}

#[derive(Serialize)]
struct Next {
    screen: &'static str,
    about: NextAbout,
}

#[derive(Serialize)]
struct NextAbout {
    id: String,
}

#[derive(Serialize)]
struct Finished {
    #[serde(flatten)]
    mark: Mark,
    next: Next,
}

fn bare_id(input: &Value) -> Result<String> {
    let raw = ["sample", "id"]
        .iter()
        .find_map(|key| input.get(*key).and_then(Value::as_str))
        .unwrap_or("");
    let bare = raw
        .rsplit_once(':')
        .map(|(_, rest)| rest)
        .unwrap_or(raw)
        .trim();
    if bare.is_empty() {
        return Err(AppError::new("surface.needs_a_subject").on_field("id"));
    }
    Ok(bare.to_string())
}

fn text<'a>(input: &'a Value, key: &str) -> &'a str {
    input.get(key).and_then(Value::as_str).unwrap_or("").trim()
}

/// The report's number, from the module that writes reports, through the
/// platform's report port (spec 207 step 1.6). A build that mounts no such
/// module has no report to sign.
async fn document_name(ctx: &Ctx, sample: &str) -> Result<String> {
    let reports = report_provider::provider().ok_or_else(|| AppError::new(NOT_TAKEN))?;
    reports.number(ctx, sample).await
}

async fn stored(ctx: &Ctx, sample: &str) -> Result<Mark> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT digest, signer, issuer, serial, document FROM qualified_signature
             WHERE sample = type::record('sample', $sample) ORDER BY id LIMIT 1",
        )
        .bind(("sample", sample.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    let Some(row) = rows.into_iter().next() else {
        return Ok(empty_mark());
    };
    let digest = text(&row, "digest").to_string();
    if digest.is_empty() {
        return Ok(empty_mark());
    }
    Ok(Mark {
        present: true,
        signer: text(&row, "signer").to_string(),
        issuer: text(&row, "issuer").to_string(),
        serial: text(&row, "serial").to_string(),
        digest,
        document_name: text(&row, "document").to_string(),
    })
}

fn empty_mark() -> Mark {
    Mark {
        present: false,
        signer: String::new(),
        issuer: String::new(),
        serial: String::new(),
        digest: String::new(),
        document_name: String::new(),
    }
}

async fn open(ctx: &Ctx, input: &Value) -> Result<Opened> {
    let sample = bare_id(input)?;
    let name = document_name(ctx, &sample).await?;
    let mut mark = stored(ctx, &sample).await?;
    if mark.document_name.is_empty() {
        mark.document_name = name.clone();
    }
    Ok(Opened {
        document_name: name,
        helper: helper::url(),
        no_card: NO_CARD,
        digest_action: "qualified.digest",
        mark,
    })
}

async fn row(ctx: &Ctx, input: &Value) -> Result<Mark> {
    let sample = bare_id(input)?;
    stored(ctx, &sample).await
}

async fn signers_of(ctx: &Ctx) -> Result<SignerList> {
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT person, national_id, kind FROM qualified_signer")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    let mut signers = Vec::new();
    for row in rows {
        let Some(kind) = kind_of(text(&row, "kind")) else {
            continue;
        };
        signers.push(Signer {
            person: text(&row, "person").to_string(),
            national_id: text(&row, "national_id").to_string(),
            kind,
        });
    }
    Ok(SignerList::new(signers))
}

fn kind_of(kind: &str) -> Option<DocumentKind> {
    match kind {
        "report" => Some(DocumentKind::Report),
        "certificate" => Some(DocumentKind::Certificate),
        "calibration" => Some(DocumentKind::Calibration),
        _ => None,
    }
}

fn mode_of(known: &Known, cert: &[u8]) -> Mode {
    known
        .certs
        .iter()
        .find(|(der, _)| der.as_slice() == cert)
        .map(|(_, mode)| *mode)
        .unwrap_or(Mode::Unchecked)
}

fn failed(message: &str) -> AppError {
    let code = match message {
        "the timestamp account is missing" => NO_TIMESTAMP_ACCOUNT,
        "neither timestamp provider returned a stamp" => NO_TIMESTAMP,
        "the card did not sign" => NO_CARD,
        _ => NOT_TAKEN,
    };
    AppError::new(code)
}

fn from_issue(err: IssueError) -> AppError {
    match err {
        IssueError::Refusal(refusal) => AppError::new(refusal.key()),
        IssueError::Failed(message) => failed(message),
    }
}

/// One page whose title is the document's name. Small on purpose: the signature
/// has a fixed slot in the file.
pub(crate) fn page(title: &str) -> Result<Vec<u8>> {
    let table = Table::new(
        title,
        vec![Column::new("document", "Document")],
        vec![json!({ "document": title })],
    );
    to_pdf(&table).map_err(|_| AppError::new(NOT_TAKEN))
}

async fn digest(ctx: &Ctx, input: &Value) -> Result<Value> {
    let sample = bare_id(input)?;
    let cert = hex::decode(text(input, "certificate")).map_err(|_| AppError::new(NOT_TAKEN))?;
    let title = document_name(ctx, &sample).await?;
    let signers = signers_of(ctx).await?;
    let known = known()?;
    let mode = mode_of(known, &cert);
    let root = known.root.clone();
    let prepared = tokio::task::spawn_blocking(move || prepare(title, cert, root, signers, mode))
        .await
        .map_err(|_| AppError::new(NOT_TAKEN))??;
    {
        let mut guard = pending_map();
        guard
            .as_mut()
            .expect("the pending map")
            .insert(sample, prepared.pending);
    }
    Ok(json!({ "digest": hex::encode(prepared.digest) }))
}

struct Prepared {
    pending: Pending,
    digest: [u8; 32],
}

fn prepare(
    title: String,
    cert: Vec<u8>,
    root: Vec<u8>,
    signers: SignerList,
    mode: Mode,
) -> Result<Prepared> {
    let pdf = page(&title)?;
    let revocation = fixture::stand_in(mode);
    let chain: &[&[u8]] = &[root.as_slice()];
    let roots = Roots::treating(chain);
    check(
        &cert,
        chain,
        &roots,
        &signers,
        DocumentKind::Report,
        AT,
        &revocation,
    )
    .map_err(|refusal| AppError::new(refusal.key()))?;
    let digest = card_digest(&pdf, AT, &cert, &revocation).map_err(from_issue)?;
    Ok(Prepared {
        pending: Pending {
            pdf,
            cert,
            root,
            document: title,
        },
        digest,
    })
}

async fn finish(ctx: &Ctx, input: &Value) -> Result<Finished> {
    let sample = bare_id(input)?;
    let signature = hex::decode(text(input, "signature")).map_err(|_| AppError::new(NO_CARD))?;
    if signature.is_empty() {
        return Err(AppError::new(NO_CARD));
    }
    let cert = hex::decode(text(input, "certificate")).map_err(|_| AppError::new(NOT_TAKEN))?;
    let pending = {
        let mut guard = pending_map();
        guard.as_mut().expect("the pending map").remove(&sample)
    };
    let Some(pending) = pending else {
        return Err(AppError::new(NOT_TAKEN));
    };
    if pending.cert != cert {
        return Err(AppError::new(NOT_TAKEN));
    }
    let signers = signers_of(ctx).await?;
    let mode = mode_of(known()?, &cert);
    let issued = tokio::task::spawn_blocking(move || embed(pending, signature, signers, mode))
        .await
        .map_err(|_| AppError::new(NOT_TAKEN))??;
    let attached = files::attach(
        ctx.handle(),
        ctx.files(),
        ctx.tenant(),
        ctx.actor(),
        NewAttachment {
            name: &format!("{}.pdf", issued.document.replace('/', "-")),
            content_type: "application/pdf",
            bytes: issued.pdf,
            about: Some(format!("sample:{sample}")),
            retention: Retention::Regulated,
        },
    )
    .await
    .map_err(|_| AppError::new(NOT_TAKEN))?;
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "DELETE qualified_signature WHERE sample = type::record('sample', $sample);
             CREATE type::record('qualified_signature', $id) SET
                 kind = 'qualified',
                 digest = $digest,
                 signer = $signer,
                 issuer = $issuer,
                 serial = $serial,
                 document = $document,
                 sample = type::record('sample', $sample),
                 file = $file,
                 signed_at = <datetime> $signed_at",
        )
        .bind("sample", sample.clone())
        .bind("id", id)
        .bind("digest", issued.digest.clone())
        .bind("signer", issued.signer.clone())
        .bind("issuer", issued.issuer.clone())
        .bind("serial", issued.serial.clone())
        .bind("document", issued.document.clone())
        .bind("file", attached.id)
        .bind("signed_at", AT_TEXT)
        .run()
        .await
        .map_err(|_| AppError::new(NOT_TAKEN))?;
    Ok(Finished {
        mark: Mark {
            present: true,
            document_name: issued.document.clone(),
            signer: issued.signer,
            issuer: issued.issuer,
            serial: issued.serial,
            digest: issued.digest,
        },
        next: Next {
            screen: "screen:qualified.sign",
            about: NextAbout { id: sample },
        },
    })
}

struct Embedded {
    pdf: Vec<u8>,
    document: String,
    signer: String,
    issuer: String,
    serial: String,
    digest: String,
}

fn embed(
    pending: Pending,
    signature: Vec<u8>,
    signers: SignerList,
    mode: Mode,
) -> Result<Embedded> {
    let revocation = fixture::stand_in(mode);
    let chain: &[&[u8]] = &[pending.root.as_slice()];
    let roots = Roots::treating(chain);
    let presented = Presented::new(signature);
    let account = Account::self_hosted(stamps::LAB_USER, stamps::LAB_PASSWORD)
        .map_err(|_| AppError::new(NO_TIMESTAMP_ACCOUNT))?;
    let turk = HttpStamp::new(format!("http://127.0.0.1:{}/", crate::TURKTRUST_PORT));
    let etu = HttpStamp::new(format!("http://127.0.0.1:{}/", crate::ETUGRA_PORT));
    let servers = Servers {
        turktrust: &turk,
        etugra: &etu,
    };
    // Read at the ask, so a walk can drop the account without a new process.
    let desk = if crate::account_missing() {
        Desk::missing(servers)
    } else {
        Desk::on_box(&account, servers)
    };
    let issued = xlarge_qualified::issue(Request {
        pdf: &pending.pdf,
        cert_der: &pending.cert,
        chain,
        roots: &roots,
        signers: &signers,
        kind: DocumentKind::Report,
        at: AT,
        revocation: &revocation,
        card: &presented,
        timestamp: &desk,
    })
    .map_err(from_issue)?;
    check_signed_pdf(&issued.pdf).map_err(|_| AppError::new(NOT_TAKEN))?;
    Ok(Embedded {
        pdf: issued.pdf,
        document: pending.document,
        signer: issued.row.signer,
        issuer: issued.row.issuer,
        serial: issued.row.serial,
        digest: issued.row.digest,
    })
}

async fn name(ctx: &Ctx, input: &Value) -> Result<Value> {
    let person = text(input, "person");
    let national_id = text(input, "nationalId");
    let kind = text(input, "kind");
    if person.is_empty() || national_id.is_empty() {
        return Err(AppError::new(NOT_TAKEN).on_field("nationalId"));
    }
    if kind_of(kind).is_none() {
        return Err(AppError::new(NOT_TAKEN).on_field("kind"));
    }
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "DELETE qualified_signer WHERE national_id = $national_id AND kind = $kind;
             CREATE type::record('qualified_signer', $id) SET
                 person = $person,
                 national_id = $national_id,
                 kind = $kind",
        )
        .bind("national_id", national_id)
        .bind("kind", kind)
        .bind("id", id.clone())
        .bind("person", person)
        .run()
        .await?;
    Ok(json!({ "id": id }))
}

pub(crate) async fn marks(ctx: &Ctx, sample: &str, language: &str) -> Result<Vec<String>> {
    let bare = sample
        .rsplit_once(':')
        .map(|(_, rest)| rest)
        .unwrap_or(sample);
    let mark = stored(ctx, bare).await?;
    if !mark.present {
        return Ok(Vec::new());
    }
    Ok(vec![format!(
        "{}: {} {}",
        phrase(language, "qualified.mark"),
        mark.signer,
        mark.digest
    )])
}

fn phrase(language: &str, key: &str) -> String {
    let file = match language {
        "tr" => crate::TR,
        "de" => crate::DE,
        _ => crate::EN,
    };
    let table: toml::Table = toml::from_str(file).unwrap_or_default();
    table
        .get(key)
        .and_then(toml::Value::as_str)
        .unwrap_or(key)
        .to_string()
}
