//! The key, the signature, and the check (spec 098, decisions 1, 2 and 4).
//!
//! The private half is sealed with the server's sealing key and is never
//! written in the clear. A signature is inserted once. Who may sign is
//! `matrix`: a refusal there is not a wrong password.

use aws_lc_rs::encoding::AsBigEndian;
use aws_lc_rs::signature::KeyPair;
use base64::Engine;
use sha2::{Digest, Sha256};
use surrealdb::types::SurrealValue;
use xlarge_platform::audit::{self, Record, Subject};
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};

use crate::model::{Checked, Filter, Published, Sign, Signature};

const KEY: &str = "the";
const FIELDS: &str = "record::id(id) AS id, document_kind, document_id, company_name, digest, \
     sig AS signature, record::id(signer) AS signer, signer_name, meaning, at, chain, kind";

/// sha256 of the bytes that were signed, as 64 hex digits.
pub fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) fn kind_of(text: &str) -> Result<&'static str> {
    match text.trim() {
        "report" => Ok("report"),
        "certificate" => Ok("certificate"),
        "review" => Ok("review"),
        "validation" => Ok("validation"),
        "calibration" => Ok("calibration"),
        "notebook" => Ok("notebook"),
        _ => Err(AppError::new("esign.bad_kind").on_field("documentKind")),
    }
}

pub(crate) fn meaning_of(text: &str) -> Result<&'static str> {
    match text.trim() {
        "authored" => Ok("authored"),
        "reviewed" => Ok("reviewed"),
        "approved" => Ok("approved"),
        _ => Err(AppError::new("esign.bad_meaning").on_field("meaning")),
    }
}

fn typed(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// The server's sealing key: the agent's, or the second step's, whichever
/// this process was given. Without one the private half would have to be
/// stored in the clear, and it is not.
fn sealing_key() -> Result<&'static xlarge_platform::second_step::Key> {
    if let Some(key) = xlarge_platform::agents::settings().sealing.as_deref() {
        return Ok(key);
    }
    xlarge_platform::second_step::key().ok_or_else(|| AppError::new("esign.no_sealing_key"))
}

/// The bytes a signature covers, from the source a host wired (`reports`):
/// a report is what it answers for the subject, and a certificate, a
/// validation, a calibration certificate or a notebook page is the frozen
/// document it answers for that kind (spec 099). One changed byte changes
/// the digest. With no source wired, or a source that has no such document,
/// there is nothing to sign. esign reads no other module's table (contract
/// rule 10). A review has no loader yet.
pub async fn document(handle: &Handle, kind: &str, id: &str) -> Result<Vec<u8>> {
    let missing = || AppError::not_found("esign.no_such_document");
    if !matches!(
        kind,
        "report" | "certificate" | "review" | "validation" | "calibration" | "notebook"
    ) {
        return Err(AppError::new("esign.bad_kind").on_field("documentKind"));
    }
    if kind == "review" {
        return Err(missing());
    }
    let source = crate::reports::source().ok_or_else(missing)?;
    let answered = if kind == "report" {
        source.lines(handle, id).await
    } else {
        source.frozen(handle, kind, id).await
    };
    let bytes = answered.map_err(|err| if err.status == 404 { missing() } else { err })?;
    if bytes.is_empty() {
        return Err(missing());
    }
    Ok(bytes)
}

fn checked_id(text: &str) -> Result<String> {
    let document_id = text.trim();
    if document_id.is_empty() || document_id.len() > 80 {
        return Err(AppError::not_found("esign.no_such_document").on_field("documentId"));
    }
    Ok(document_id.to_string())
}

/// The checks a signature makes before it writes: the lock, the matrix, the
/// key, and the password or the app code. A caller that builds the bytes
/// itself asks this first, so a wrong password does not spend a number.
pub async fn will_sign(ctx: &Ctx, input: &Sign) -> Result<()> {
    let kind = kind_of(&input.document_kind)?;
    let meaning = meaning_of(&input.meaning)?;
    let _id = checked_id(&input.document_id)?;
    if locked(ctx).await? {
        return Err(AppError::new("esign.locked"));
    }
    if !crate::matrix::permits(ctx, kind, meaning).await? {
        return Err(AppError::forbidden("esign.not_allowed"));
    }
    if sealed_key(ctx.handle()).await?.is_none() {
        return Err(AppError::new("esign.no_key"));
    }
    again(ctx, input).await
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct SealedKey {
    public_key: String,
    private_sealed: String,
    algorithm: String,
}

async fn sealed_key(handle: &Handle) -> Result<Option<SealedKey>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT public_key, private_sealed, algorithm
             FROM type::record('signing_key', $id)",
        )
        .bind(("id", KEY.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

fn published(row: &SealedKey) -> Published {
    Published {
        algorithm: row.algorithm.clone(),
        public_key: row.public_key.clone(),
    }
}

/// Generate the workspace's one key. A second ask is refused: the key is
/// not rotated here, because every signature already made names this one.
pub async fn generate(ctx: &Ctx) -> Result<Published> {
    if sealed_key(ctx.handle()).await?.is_some() {
        return Err(AppError::conflict("esign.key_exists"));
    }
    let sealing = sealing_key()?;
    let pair = aws_lc_rs::signature::Ed25519KeyPair::generate()
        .map_err(|_| AppError::internal("esign.not_signed"))?;
    let seed = pair
        .seed()
        .map_err(|_| AppError::internal("esign.not_signed"))?
        .as_be_bytes()
        .map_err(|_| AppError::internal("esign.not_signed"))?;
    let seed: &[u8] = (*seed).as_ref();
    let private_sealed = sealing.seal(seed)?;
    let public_key = base64::engine::general_purpose::STANDARD.encode(pair.public_key().as_ref());
    ctx.handle()
        .guarded(
            "CREATE type::record('signing_key', $id) SET
                 public_key = $public_key, private_sealed = $private_sealed,
                 key_id = $key_id, algorithm = 'ed25519';",
        )
        .bind("id", KEY)
        .bind("public_key", &public_key)
        .bind("private_sealed", &private_sealed)
        .bind("key_id", sealing.id())
        .run()
        .await?;
    Ok(Published {
        algorithm: "ed25519".into(),
        public_key,
    })
}

pub async fn public_key(ctx: &Ctx) -> Result<Published> {
    sealed_key(ctx.handle())
        .await?
        .map(|row| published(&row))
        .ok_or_else(|| AppError::not_found("esign.no_key"))
}

fn open_pair(
    sealing: &xlarge_platform::second_step::Key,
    row: &SealedKey,
) -> Result<aws_lc_rs::signature::Ed25519KeyPair> {
    let seed = sealing.open(&row.private_sealed)?;
    aws_lc_rs::signature::Ed25519KeyPair::from_seed_unchecked(&seed)
        .map_err(|_| AppError::internal("esign.not_signed"))
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct LockRow {
    locked_until: Option<chrono::DateTime<chrono::Utc>>,
}

async fn locked(ctx: &Ctx) -> Result<bool> {
    let mut found = ctx
        .handle()
        .conn()
        .query("SELECT locked_until FROM type::record('signing_lock', $user)")
        .bind(("user", ctx.actor().to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<LockRow> = found.take(0).map_err(AppError::from)?;
    Ok(row.is_some_and(|row| row.locked_until.is_some_and(|until| until > ctx.now())))
}

async fn note_failure(ctx: &Ctx) -> Result<i64> {
    let until = (ctx.now() + chrono::Duration::minutes(15)).to_rfc3339();
    let mut committed = ctx
        .handle()
        .guarded(
            "LET $n = (UPSERT type::record('signing_lock', $user)
                 SET failures = (failures ?? 0) + 1
                 RETURN VALUE failures);
             IF $n[0] >= 3 {
                 UPDATE type::record('signing_lock', $user) SET locked_until = <datetime>$until;
             };
             RETURN $n[0];",
        )
        .bind("user", ctx.actor())
        .bind("until", until)
        .run()
        .await?;
    let n: Option<i64> = committed.answer()?;
    Ok(n.unwrap_or(1))
}

async fn clear_failures(ctx: &Ctx) -> Result<()> {
    ctx.handle()
        .guarded(
            "UPSERT type::record('signing_lock', $user) SET failures = 0, locked_until = NONE;",
        )
        .bind("user", ctx.actor())
        .run()
        .await?;
    Ok(())
}

/// Password or app code, one of them right. A wrong answer counts toward the
/// signing lock and never toward the account's.
async fn again(ctx: &Ctx, input: &Sign) -> Result<()> {
    let password = typed(&input.password);
    let code = typed(&input.app_code);
    if password.is_none() && code.is_none() {
        return Err(AppError::new("esign.say_again"));
    }
    let password_ok = match &password {
        Some(password) => {
            xlarge_platform::identity::password_matches(ctx.handle(), ctx.actor(), password).await?
        }
        None => false,
    };
    let code_ok = match &code {
        Some(code) => {
            xlarge_platform::second_step::code_matches(ctx.handle(), ctx.actor(), code, ctx.now())
                .await?
        }
        None => false,
    };
    if password_ok || code_ok {
        clear_failures(ctx).await?;
        return Ok(());
    }
    let n = note_failure(ctx).await?;
    if n >= 3 {
        Err(AppError::new("esign.locked"))
    } else {
        Err(AppError::new("esign.wrong_again"))
    }
}

pub async fn sign(ctx: &Ctx, input: Sign) -> Result<Signature> {
    let kind = kind_of(&input.document_kind)?;
    let meaning = meaning_of(&input.meaning)?;
    let document_id = checked_id(&input.document_id)?;
    if locked(ctx).await? {
        return Err(AppError::new("esign.locked"));
    }
    // Before the password, so a missing right is not a failed attempt.
    if !crate::matrix::permits(ctx, kind, meaning).await? {
        return Err(AppError::forbidden("esign.not_allowed"));
    }
    // Another company's record is no document of this person's to sign.
    let (open, mine) = company::bound(ctx.handle());
    let whose = company::of_bare_id(ctx.handle(), &document_id).await?;
    if whose.is_some_and(|company| !open && !mine.contains(&company)) {
        return Err(AppError::not_found("esign.no_such_document"));
    }
    let bytes = document(ctx.handle(), kind, &document_id).await?;
    if sealed_key(ctx.handle()).await?.is_none() {
        return Err(AppError::new("esign.no_key"));
    }
    again(ctx, &input).await?;
    write_signature(ctx, kind, &document_id, meaning, &bytes).await
}

/// Sign these bytes. The caller has already decided they are the document,
/// which is how a certificate is signed before its row exists (spec 099).
pub async fn sign_bytes(ctx: &Ctx, input: Sign, bytes: &[u8]) -> Result<Signature> {
    let kind = kind_of(&input.document_kind)?;
    let meaning = meaning_of(&input.meaning)?;
    let document_id = checked_id(&input.document_id)?;
    will_sign(ctx, &input).await?;
    write_signature(ctx, kind, &document_id, meaning, bytes).await
}

async fn write_signature(
    ctx: &Ctx,
    kind: &str,
    document_id: &str,
    meaning: &str,
    bytes: &[u8],
) -> Result<Signature> {
    let row = sealed_key(ctx.handle())
        .await?
        .ok_or_else(|| AppError::new("esign.no_key"))?;
    let pair = open_pair(sealing_key()?, &row)?;
    let sig = base64::engine::general_purpose::STANDARD.encode(pair.sign(bytes).as_ref());
    let digest = digest(bytes);
    // Only the issuer explicitly printed by the source. Neither the current
    // workspace nor the signer's company identifies a historical document.
    // Text in the document's own object, as long as the signer's name may be.
    let company_name = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|document| {
            let name = document.as_object()?.get("companyName")?.as_str()?.trim();
            let kept: String = name.chars().take(200).collect();
            Some(kept.trim_end().to_owned()).filter(|name| !name.is_empty())
        });
    let user = xlarge_platform::identity::get_by_id(ctx.handle(), ctx.actor()).await?;
    let name: String = user.name.chars().take(200).collect();
    if name.trim().is_empty() {
        return Err(AppError::internal("esign.not_signed"));
    }
    // The record's company. Bytes signed before their record is written, as an
    // annual report's, are the company's they are signed in.
    let company = company::of_bare_id(ctx.handle(), document_id).await?;
    let company = company::kept_in(ctx.handle(), company)?;
    let company = company::write_company(ctx.handle(), Some(&company))?;
    let id = xlarge_platform::ids::new_id();
    let entry = audit::write(
        ctx.handle(),
        Record {
            tenant: ctx.tenant().as_str(),
            action: "esign.sign",
            principal: ctx.principal(),
            input: Some(serde_json::json!({
                "documentKind": kind,
                "documentId": document_id,
                "meaning": meaning,
            })),
            before: None,
            after: Some(serde_json::json!({ "id": id, "digest": digest })),
            subject: Some(Subject {
                kind: "signature".into(),
                id: id.clone(),
            }),
        },
    )
    .await?;
    ctx.handle()
        .guarded(
            "CREATE type::record('signature', $id) SET
                 company = type::record('company', $company),
                 document_kind = $kind, document_id = $document,
                 company_name = $company_name ?? NONE, digest = $digest, sig = $sig,
                 signer = type::record('app_user', $signer), signer_name = $name,
                 meaning = $meaning, at = <datetime>$at, chain = $chain, kind = 'ordinary';",
        )
        .bind("id", &id)
        .bind("company", company)
        .bind("kind", kind)
        .bind("document", document_id)
        .bind("company_name", company_name)
        .bind("digest", &digest)
        .bind("sig", &sig)
        .bind("signer", ctx.actor())
        .bind("name", name.trim())
        .bind("meaning", meaning)
        .bind("at", ctx.now().to_rfc3339())
        .bind("chain", &entry.hash)
        .run()
        .await?;
    get(ctx, &id).await
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<Signature> {
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('signature', $id) WHERE {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Signature> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("esign.no_such_signature").with("id", id))
}

pub async fn list(ctx: &Ctx, filter: Filter) -> Result<Listing<Signature>> {
    let page = Page {
        cursor: filter.cursor,
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query,
    };
    let mut binds = page.query_binds();
    company::extend_binds(ctx.handle(), &mut binds);
    let mut conditions: Vec<&str> = vec![READ_IN];
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(signer_name) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(document_id) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "signature",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Signature| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// What was signed and by whom. No address, no account id.
pub async fn verify(ctx: &Ctx, id: &str) -> Result<Checked> {
    let row = get(ctx, id).await?;
    let key = public_key(ctx).await?;
    Ok(Checked {
        found: true,
        id: row.id,
        document_kind: row.document_kind,
        document_id: row.document_id,
        company_name: row.company_name,
        digest: row.digest,
        signer_name: row.signer_name,
        meaning: row.meaning,
        at: row.at,
        kind: row.kind,
        algorithm: key.algorithm,
        public_key: key.public_key,
        signature: row.signature,
    })
}
