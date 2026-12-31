//! The signature and the check (spec 098, decisions 1, 2 and 4).
//!
//! A signature names its key, its algorithms and its digest. What is signed is
//! its `statement`: those names, the document's digest and what is said of the
//! document, so none of them can be changed afterwards. It is checked with its
//! own key. One from before names none of these: it is Ed25519 over the
//! document's own bytes, and is checked as it was.
//!
//! A signature is inserted once. Who may sign is `matrix`: a refusal there is
//! not a wrong password.

use sha2::{Digest, Sha256};
use surrealdb::types::SurrealValue;
use xlarge_platform::audit::{self, Record, Subject};
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};

use crate::halves;
use crate::keys::{self, Key};
pub use crate::keys::{SealedAgain, seal_again};
use crate::model::{Checked, Filter, Published, Sign, Signature};

/// The digest a signature records. One from before does not name it.
const SHA256: &str = "sha256";

pub(crate) const NEWER: &str = "SELECT VALUE subject_id FROM audit WITH INDEX audit_subject
         WHERE subject_kind = 'signature' AND subject_id IN $ids
           AND action = 'esign.sign' AND after.key != NONE";

/// Old rows lack all three fields. Never fill a missing field in a new
/// row and then check it as if that value had been stored.
const FIELDS: &str = "record::id(id) AS id, record::id(company) AS company, \
     document_kind, document_id, company_name, digest, \
     sig AS signature, record::id(signer) AS signer, signer_name, meaning, at, chain, kind, \
     IF signing_key = NONE THEN 'the' ELSE record::id(signing_key) END AS key, \
     algorithm ?? 'ed25519' AS algorithm, digest_algorithm ?? 'sha256' AS digest_algorithm, \
     IF algorithm = NONE AND signing_key = NONE AND digest_algorithm = NONE THEN 'one' \
     ELSE IF algorithm = 'ecdsa-p384-sha384+ml-dsa-65' AND signing_key != NONE \
          AND digest_algorithm = 'sha256' THEN 'two' ELSE 'invalid' END AS ways";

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
    keys::ready(ctx.handle()).await?;
    again(ctx, input).await
}

/// Make the workspace's key, both halves of it. Refused while the one in use
/// works on this server.
pub async fn generate(ctx: &Ctx) -> Result<Published> {
    keys::generate(ctx).await
}

/// The published half of the key in use. A signature is checked with its own.
pub async fn public_key(ctx: &Ctx) -> Result<Published> {
    keys::newest(ctx.handle())
        .await?
        .map(Key::published)
        .ok_or_else(|| AppError::not_found("esign.no_key"))
}

/// What is signed, as JSON: the names a checker needs, the document's digest
/// and what the signature says of the document. The key id binds the public
/// key, and the algorithm determines the number of ways. The signature is
/// the result. The chain link is assigned afterwards by the audit append
/// and is only a reference for internal readers.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Statement<'a> {
    format: &'static str,
    id: &'a str,
    kind: &'a str,
    key: &'a str,
    algorithm: &'a str,
    digest_algorithm: &'a str,
    digest: &'a str,
    document_kind: &'a str,
    document_id: &'a str,
    company_id_sha256: String,
    company_name: Option<&'a str>,
    signer_account_id_sha256: String,
    signer_name: &'a str,
    meaning: &'a str,
    at: String,
}

fn statement(row: &Signature) -> Result<String> {
    // Scope each private identifier to this signature so that the digest
    // is not a stable public identifier across documents.
    let private_id = |id: &str| digest(format!("{}\n{id}", row.id).as_bytes());
    let company = row
        .company
        .as_deref()
        .ok_or_else(|| AppError::conflict("esign.does_not_hold"))?;
    serde_json::to_string(&Statement {
        format: "xlarge-signature/2",
        id: &row.id,
        kind: &row.kind,
        key: &row.key,
        algorithm: &row.algorithm,
        digest_algorithm: &row.digest_algorithm,
        digest: &row.digest,
        document_kind: &row.document_kind,
        document_id: &row.document_id,
        company_id_sha256: private_id(company),
        company_name: row.company_name.as_deref(),
        signer_account_id_sha256: private_id(&row.signer),
        signer_name: &row.signer_name,
        meaning: &row.meaning,
        at: row.at.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
    })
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
    keys::ready(ctx.handle()).await?;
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
    let key = keys::for_signing(ctx).await?;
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
    let mut row = Signature {
        id: xlarge_platform::ids::new_id(),
        document_kind: kind.into(),
        document_id: document_id.into(),
        company: Some(company.clone()),
        company_name,
        digest,
        signature: String::new(),
        signer: ctx.actor().into(),
        signer_name: name.trim().into(),
        meaning: meaning.into(),
        at: ctx.now(),
        chain: String::new(),
        kind: "ordinary".into(),
        key: key.id.clone(),
        algorithm: key.algorithm.clone(),
        digest_algorithm: SHA256.into(),
        ways: "two".into(),
    };
    row.signature = key.sign(statement(&row)?.as_bytes())?;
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
            after: Some(serde_json::json!({ "id": row.id, "digest": row.digest, "key": row.key })),
            subject: Some(Subject {
                kind: "signature".into(),
                id: row.id.clone(),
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
                 meaning = $meaning, at = <datetime>$at, chain = $chain, kind = $signature_kind,
                 signing_key = type::record('signing_key', $key), algorithm = $algorithm,
                 digest_algorithm = $digest_algorithm;",
        )
        .bind("id", &row.id)
        .bind("company", company)
        .bind("kind", &row.document_kind)
        .bind("document", &row.document_id)
        .bind("company_name", &row.company_name)
        .bind("digest", &row.digest)
        .bind("sig", &row.signature)
        .bind("signer", &row.signer)
        .bind("name", &row.signer_name)
        .bind("meaning", &row.meaning)
        .bind("at", row.at.to_rfc3339())
        .bind("chain", &entry.hash)
        .bind("signature_kind", &row.kind)
        .bind("key", &row.key)
        .bind("algorithm", &row.algorithm)
        .bind("digest_algorithm", &row.digest_algorithm)
        .run()
        .await?;
    get(ctx, &row.id).await
}

/// Whether a row that names no key is one from before. The single view, the
/// list and the public lookup ask it alike. Even with all three fields
/// stripped, a new signature has a signing entry naming its key; older
/// entries named none. Only the lookup and the check with the document say
/// whether a signature made two ways holds: a list does not check each row.
async fn classify_old(handle: &Handle, rows: &mut [Signature]) -> Result<Option<Key>> {
    let ids: Vec<_> = rows
        .iter()
        .filter(|row| row.ways == "one")
        .map(|row| row.id.clone())
        .collect();
    if ids.is_empty() {
        return Ok(None);
    }
    let key = keys::one(handle, keys::FROM_BEFORE)
        .await?
        .filter(|key| key.algorithm == halves::BEFORE && halves::old_public_key(&key.public_key));
    let mut found = handle
        .conn()
        .query(NEWER)
        .bind(("ids", ids))
        .await
        .map_err(AppError::from)?;
    let newer: Vec<String> = found.take(0).map_err(AppError::from)?;
    for row in rows.iter_mut().filter(|row| row.ways == "one") {
        if key.is_none() || newer.contains(&row.id) || !halves::is_from_before(&row.signature) {
            row.ways = "invalid".into();
        }
    }
    Ok(key)
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<Signature> {
    Ok(read_one(ctx, id).await?.0)
}

async fn read_one(ctx: &Ctx, id: &str) -> Result<(Signature, Option<Key>)> {
    let id = id.trim();
    let missing = || AppError::not_found("esign.no_such_signature").with("id", id);
    if id.is_empty() || id.len() > 80 {
        return Err(missing());
    }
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
        .bind(("id", id.to_owned()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Signature> = found.take(0).map_err(AppError::from)?;
    let mut row = row.ok_or_else(missing)?;
    let key = classify_old(ctx.handle(), std::slice::from_mut(&mut row)).await?;
    Ok((row, key))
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
    let mut page = xlarge_platform::page::read(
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
    .await?;
    classify_old(ctx.handle(), &mut page.rows).await?;
    Ok(page)
}

/// The public lookup checks the signed statement and the key's origin.
/// For earlier signatures it returns a notice that the document is needed.
pub async fn verify(ctx: &Ctx, id: &str) -> Result<Checked> {
    checked(ctx, id, None).await
}

/// [`verify`], for somebody who has the document: the signature is of these
/// bytes, or it is refused. One from before is checked here as well.
pub async fn check(ctx: &Ctx, id: &str, bytes: &[u8]) -> Result<Checked> {
    checked(ctx, id, Some(bytes)).await
}

async fn checked(ctx: &Ctx, id: &str, bytes: Option<&[u8]>) -> Result<Checked> {
    let (row, old_key) = read_one(ctx, id).await?;
    let refused = || AppError::conflict("esign.does_not_hold").with("id", id);
    if bytes.is_some_and(|bytes| digest(bytes) != row.digest) {
        return Err(refused());
    }
    let (key, statement, notice) = match row.ways.as_str() {
        "one" => {
            let key = old_key.ok_or_else(refused)?;
            if let Some(bytes) = bytes
                && !halves::hold(halves::BEFORE, &key.public_key, &row.signature, bytes)
            {
                return Err(refused());
            }
            let notice = bytes.is_none().then(|| {
                xlarge_platform::i18n::say_from(
                    crate::dictionary,
                    ctx.language(),
                    "esign.page.one",
                    &[],
                )
            });
            (key, None, notice)
        }
        "two" => {
            let key = keys::one(ctx.handle(), &row.key)
                .await?
                .ok_or_else(refused)?;
            let text = statement(&row)?;
            if key.algorithm != row.algorithm
                || keys::id_of(&key.public_key) != row.key
                || !keys::generated_here(ctx.handle(), &row.key).await?
                || !halves::hold(
                    &row.algorithm,
                    &key.public_key,
                    &row.signature,
                    text.as_bytes(),
                )
            {
                return Err(refused());
            }
            (key, Some(text), None)
        }
        _ => return Err(refused()),
    };
    Ok(Checked {
        found: true,
        notice,
        id: row.id,
        document_kind: row.document_kind,
        document_id: row.document_id,
        company_name: row.company_name,
        digest: row.digest,
        signer_name: row.signer_name,
        meaning: row.meaning,
        at: row.at,
        kind: row.kind,
        ways: row.ways,
        algorithm: row.algorithm,
        digest_algorithm: row.digest_algorithm,
        key: row.key,
        statement,
        public_key: key.public_key,
        signature: row.signature,
    })
}
