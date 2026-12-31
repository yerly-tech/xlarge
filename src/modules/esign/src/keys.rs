//! The workspace's signing keys over time, one of them in use.
//!
//! A key's id is the SHA-256 of its public half, so a signature that names a
//! key names its public half too. The public half is never changed or deleted;
//! the sealed private half may be sealed again under a new server key. Which
//! key signs is one row, `signing_key_in_use:the`: two made at once meet on it
//! and one is refused.
//!
//! The key from before (`signing_key:the`, Ed25519) is never in use. It stays
//! for the signatures made with it. A workspace that has one is given its new
//! key by the first signature after the upgrade, and nobody is asked anything.

use surrealdb::types::SurrealValue;
use xlarge_platform::audit::{self, Record, Subject};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::second_step::Key as ServerKey;

use crate::halves;
use crate::model::Published;

/// The key every workspace had before a signature named its own.
const FROM_BEFORE: &str = "the";
const FIELDS: &str = "record::id(id) AS id, public_key, private_sealed, key_id, algorithm";

#[derive(serde::Deserialize, SurrealValue)]
pub(crate) struct Key {
    pub id: String,
    pub public_key: String,
    private_sealed: String,
    key_id: String,
    pub algorithm: String,
}

impl Key {
    pub(crate) fn published(self) -> Published {
        Published {
            id: self.id,
            algorithm: self.algorithm,
            public_key: self.public_key,
        }
    }

    /// Sign with this key. What it made is checked with the published half
    /// before anybody is handed it.
    pub(crate) fn sign(&self, message: &[u8]) -> Result<String> {
        let private = opened(self).ok_or_else(elsewhere)?;
        let signature = halves::sign(&private, message)?;
        if halves::hold(&self.algorithm, &self.public_key, &signature, message) {
            Ok(signature)
        } else {
            Err(AppError::internal("esign.not_signed"))
        }
    }
}

/// A key's id: the SHA-256 of its public half.
pub(crate) fn id_of(public: &str) -> String {
    crate::signing::digest(public.as_bytes())
}

fn elsewhere() -> AppError {
    AppError::new("esign.key_elsewhere")
}

/// The keys this process was given to seal with: the agent's, then the second
/// step's.
fn servers_keys() -> impl Iterator<Item = &'static ServerKey> {
    xlarge_platform::agents::settings()
        .sealing
        .as_deref()
        .into_iter()
        .chain(xlarge_platform::second_step::key())
}

/// Without a key to seal with, the private half would have to be stored in
/// the clear, and it is not.
fn sealing_key() -> Result<&'static ServerKey> {
    servers_keys()
        .next()
        .ok_or_else(|| AppError::new("esign.no_sealing_key"))
}

/// The private half, when one of this server's keys opens it. Asked by opening
/// it: the id beside a damaged seal still names a key this server has.
fn opened(key: &Key) -> Option<Vec<u8>> {
    servers_keys().find_map(|server| server.open(&key.private_sealed).ok())
}

pub(crate) async fn one(handle: &Handle, id: &str) -> Result<Option<Key>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('signing_key', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

async fn in_use(handle: &Handle) -> Result<Option<Key>> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE record::id(key) FROM type::record('signing_key_in_use', 'the')")
        .await
        .map_err(AppError::from)?;
    let id: Option<String> = found.take(0).map_err(AppError::from)?;
    match id {
        Some(id) => one(handle, &id).await,
        None => Ok(None),
    }
}

/// The key in use, or the one from before while there is no other.
pub(crate) async fn newest(handle: &Handle) -> Result<Option<Key>> {
    match in_use(handle).await? {
        Some(key) => Ok(Some(key)),
        None => one(handle, FROM_BEFORE).await,
    }
}

/// Whether this workspace can sign here, asked before the password.
pub(crate) async fn ready(handle: &Handle) -> Result<()> {
    match newest(handle).await? {
        None => Err(AppError::new("esign.no_key")),
        Some(key) if key.algorithm == halves::BEFORE => sealing_key().map(|_| ()),
        Some(key) => opened(&key).map(|_| ()).ok_or_else(elsewhere),
    }
}

/// The key to sign with. A workspace that has only the one from before is
/// given a new one here, written in the chain as the signer's act.
pub(crate) async fn for_signing(ctx: &Ctx) -> Result<Key> {
    let handle = ctx.handle();
    if let Some(key) = in_use(handle).await? {
        return Ok(key);
    }
    if one(handle, FROM_BEFORE).await?.is_none() {
        return Err(AppError::new("esign.no_key"));
    }
    match create(handle, None).await {
        Ok(made) => {
            audit::write(
                handle,
                Record {
                    tenant: ctx.tenant().as_str(),
                    action: "esign.generate_key",
                    principal: ctx.principal(),
                    input: None,
                    before: None,
                    after: Some(serde_json::json!({
                        "id": made.id, "algorithm": made.algorithm, "insteadOf": FROM_BEFORE,
                    })),
                    subject: Some(Subject {
                        kind: "signing_key".into(),
                        id: made.id.clone(),
                    }),
                },
            )
            .await?;
        }
        // Somebody signing at the same moment made it.
        Err(err) if err.code == "esign.key_exists" => {}
        Err(err) => return Err(err),
    }
    in_use(handle)
        .await?
        .ok_or_else(|| AppError::new("esign.no_key"))
}

/// Make the workspace's key. Refused while the one in use works here. One this
/// server cannot open, as after a restore without the old server's key or when
/// its seal is damaged, is replaced, and its signatures are still checked with it.
pub(crate) async fn generate(handle: &Handle) -> Result<Published> {
    let now = in_use(handle).await?;
    if now.as_ref().is_some_and(|key| opened(key).is_some()) {
        return Err(AppError::conflict("esign.key_exists"));
    }
    create(handle, now.as_ref().map(|key| key.id.as_str())).await
}

/// Write a fresh key and put it in use instead of `was`. When another took
/// that place meanwhile, neither row is written.
async fn create(handle: &Handle, was: Option<&str>) -> Result<Published> {
    let sealing = sealing_key()?;
    let made = halves::make()?;
    let id = id_of(&made.public);
    handle
        .guarded(
            "LET $now = (SELECT VALUE record::id(key)
                 FROM type::record('signing_key_in_use', 'the'))[0] ?? '';
             IF $now != $was { THROW '{\"code\":\"esign.key_exists\"}' };
             CREATE type::record('signing_key', $id) SET
                 public_key = $public_key, private_sealed = $private_sealed,
                 key_id = $key_id, algorithm = $algorithm;
             UPSERT type::record('signing_key_in_use', 'the') SET
                 key = type::record('signing_key', $id);",
        )
        .bind("was", was.unwrap_or_default())
        .bind("id", &id)
        .bind("public_key", &made.public)
        .bind("private_sealed", sealing.seal(made.private.as_bytes())?)
        .bind("key_id", sealing.id())
        .bind("algorithm", halves::TWO_WAYS)
        .run()
        .await?;
    Ok(Published {
        id,
        algorithm: halves::TWO_WAYS.into(),
        public_key: made.public,
    })
}

/// Seal every private half this server key sealed again under a new one, the
/// one from before included. Answers how many. Run twice, or again after it
/// stopped half way, it does what is left.
pub async fn seal_again(handle: &Handle, from: &ServerKey, to: &ServerKey) -> Result<usize> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM signing_key WHERE key_id = $from"
        ))
        .bind(("from", from.id().to_string()))
        .await
        .map_err(AppError::from)?;
    let keys: Vec<Key> = found.take(0).map_err(AppError::from)?;
    for key in &keys {
        handle
            .guarded(
                "UPDATE type::record('signing_key', $id) SET
                     private_sealed = $sealed, key_id = $to WHERE key_id = $from;",
            )
            .bind("id", &key.id)
            .bind("sealed", to.seal(&from.open(&key.private_sealed)?)?)
            .bind("from", from.id())
            .bind("to", to.id())
            .run()
            .await?;
    }
    Ok(keys.len())
}
