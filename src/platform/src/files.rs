//! Files, behind one interface.
//!
//! A local folder for a self-hoster with a disk, anything S3-compatible for a
//! hosted one. Nothing above this module knows which: an attachment is a row
//! with a key, and the bytes live wherever the store puts them.
//!
//! Two promises come with that. A tenant's export carries its files, not just
//! its rows, or it is not a takeout. And deleting a tenant takes the bytes with
//! it, or "we deleted your data" is not true.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use futures::StreamExt;
// `ObjectStoreExt` is where the convenient calls live; the bare trait is the
// one that can be held behind a pointer.
use object_store::path::Path as StorePath;
use object_store::{ObjectStore, ObjectStoreExt};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::company::{READ_AND, READ_IN};
use crate::db::{Handle, TenantId};
use crate::error::{AppError, Result};

mod left_out;

pub use left_out::{Kept, REFUSED_FOR_WHAT_IT_IS, attach_once_or_note, refused_for_what_it_is};

/// How long a file has to be kept, and what that means when a tenant leaves.
///
/// ADR 0007 asks for this on every attachment: a laboratory report is not a
/// profile picture, and the answer to "may this be deleted" is a property of
/// the file rather than a decision somebody makes in a hurry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Retention {
    /// Goes when the record it belongs to goes.
    Ordinary,
    /// Kept for as long as the law says, whatever else happens.
    Regulated,
    /// Temporary by nature: a preview, a working copy.
    Scratch,
}

impl Retention {
    pub fn as_str(self) -> &'static str {
        match self {
            Retention::Ordinary => "ordinary",
            Retention::Regulated => "regulated",
            Retention::Scratch => "scratch",
        }
    }
}

impl std::str::FromStr for Retention {
    type Err = AppError;

    fn from_str(raw: &str) -> Result<Self> {
        match raw {
            "ordinary" => Ok(Retention::Ordinary),
            "regulated" => Ok(Retention::Regulated),
            "scratch" => Ok(Retention::Scratch),
            other => Err(AppError::new("files.unknown_retention").with("retention", other)),
        }
    }
}

/// Where the bytes are, and what a caller may do with them.
///
/// Small on purpose. Everything a module needs is here, and nothing about
/// buckets, credentials or paths reaches a module at all.
#[derive(Clone)]
pub struct Store {
    inner: Arc<dyn ObjectStore>,
    /// What the store is, in one word, for a log line that has to be readable.
    kind: &'static str,
    /// The folder, when files live on a disk this process can measure.
    /// A bucket and the in-memory store have none: `/health` then skips the
    /// free-space check and still proves the database will take a write.
    volume: Option<PathBuf>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("kind", &self.kind).finish()
    }
}

impl Store {
    /// A folder on this machine. What a self-hoster gets, and what development
    /// uses, so that nothing has to be configured before anything works.
    pub fn folder(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root).map_err(|err| {
            tracing::error!(error = %err, path = %root.display(), "cannot make the file folder");
            AppError::internal("files.folder_unusable")
        })?;
        // Written to once, now, rather than discovered at the first upload.
        // A folder the server may read and not write is what a Docker volume
        // made for root gives a server that is not root, and it looked like a
        // working install until somebody chose a logo or loaded a spreadsheet
        // and was told `files.not_written` — found by the self-host drill.
        // Named for this process: a server and its backup start on one
        // folder at the same moment, and with one name for both, one of them
        // removed the other's probe and refused to start.
        let probe = root.join(format!(".xlarge-write-check-{}", std::process::id()));
        std::fs::write(&probe, b"")
            .and_then(|()| std::fs::remove_file(&probe))
            .map_err(|err| {
                tracing::error!(error = %err, path = %root.display(), "the file folder cannot be written to");
                AppError::internal("files.folder_not_writable").with("path", root.display())
            })?;
        let local = object_store::local::LocalFileSystem::new_with_prefix(&root).map_err(|err| {
            tracing::error!(error = %err, path = %root.display(), "cannot open the file folder");
            AppError::internal("files.folder_unusable")
        })?;
        Ok(Self {
            inner: Arc::new(local),
            kind: "folder",
            volume: Some(root),
        })
    }

    /// Anything that speaks S3. The endpoint is given, so this is not only
    /// Amazon: it is whatever a customer has, including one they run.
    pub fn s3(bucket: &str, region: &str, endpoint: Option<&str>) -> Result<Self> {
        let mut builder = object_store::aws::AmazonS3Builder::from_env()
            .with_bucket_name(bucket)
            .with_region(region);
        if let Some(endpoint) = endpoint {
            // A bucket somewhere other than Amazon usually addresses by path.
            builder = builder
                .with_endpoint(endpoint)
                .with_virtual_hosted_style_request(false);
        }
        let store = builder.build().map_err(|err| {
            tracing::error!(error = %err, bucket, "cannot reach the bucket");
            AppError::internal("files.bucket_unusable")
        })?;
        Ok(Self {
            inner: Arc::new(store),
            kind: "s3",
            volume: None,
        })
    }

    /// An Azure Blob container (spec 178, B55). The account key is not kept
    /// here after the client is built, and this does not call the network:
    /// the first put is what finds out whether the container is there.
    pub fn azure(account: &str, container: &str, access_key: &str) -> Result<Self> {
        if account.is_empty() || container.is_empty() || access_key.is_empty() {
            return Err(AppError::internal("files.bucket_unusable"));
        }
        let store = object_store::azure::MicrosoftAzureBuilder::new()
            .with_account(account)
            .with_container_name(container)
            .with_access_key(access_key)
            .build()
            .map_err(|err| {
                tracing::error!(error = %err, account, container, "cannot open the container");
                AppError::internal("files.bucket_unusable")
            })?;
        Ok(Self {
            inner: Arc::new(store),
            kind: "azure",
            volume: None,
        })
    }

    /// A store that keeps nothing, for a test that only needs the shape.
    pub fn in_memory() -> Self {
        Self {
            inner: Arc::new(object_store::memory::InMemory::new()),
            kind: "memory",
            volume: None,
        }
    }

    pub fn kind(&self) -> &'static str {
        self.kind
    }

    /// The data volume, when files are a folder on this machine.
    pub fn volume(&self) -> Option<&std::path::Path> {
        self.volume.as_deref()
    }

    /// Whether Harbor has asked this server to refuse writes (ADR 0049).
    ///
    /// The flag is a file named `maintenance` in the files folder
    /// (`XLARGE_FILES`). It is read on each request, and a restart does not
    /// clear it: the file sits on the data volume. A bucket has no such file
    /// the door can see, so maintenance is a folder store's flag.
    pub fn maintenance(&self) -> bool {
        self.volume
            .as_ref()
            .is_some_and(|root| root.join("maintenance").is_file())
    }

    /// Put bytes at a key. Overwrites, because a key is chosen by us and is
    /// never reused for a different file.
    pub async fn put(&self, key: &str, bytes: Vec<u8>) -> Result<()> {
        self.put_bytes(key, bytes.into()).await
    }

    /// Put bytes that are already a `Bytes` without copying them through a
    /// `Vec` first. The upload route hands the request body over this way.
    pub async fn put_bytes(&self, key: &str, bytes: bytes::Bytes) -> Result<()> {
        let path = StorePath::from(key);
        self.inner
            .put(&path, bytes.into())
            .await
            .map_err(|err| {
                tracing::error!(error = %err, key, "a file could not be written");
                AppError::internal("files.not_written")
            })
            .map(|_| ())
    }

    pub async fn get(&self, key: &str) -> Result<Vec<u8>> {
        let path = StorePath::from(key);
        let result = self.inner.get(&path).await.map_err(|err| match err {
            object_store::Error::NotFound { .. } => {
                AppError::not_found("files.not_found").with("key", key)
            }
            other => {
                tracing::error!(error = %other, key, "a file could not be read");
                AppError::internal("files.not_read")
            }
        })?;
        let bytes = result.bytes().await.map_err(|err| {
            tracing::error!(error = %err, key, "a file could not be read to the end");
            AppError::internal("files.not_read")
        })?;
        Ok(bytes.to_vec())
    }

    /// The full size of a file and at most `most` leading bytes, without
    /// holding the rest. The attach guard only needs what a product is shown
    /// to say what a file is, so a large video is not read twice (security
    /// review 2026-11-27, finding 3). A file shorter than `most` is not an
    /// error: its whole self is the answer.
    pub async fn head(&self, key: &str, most: usize) -> Result<(Vec<u8>, u64)> {
        let path = StorePath::from(key);
        let found = self.inner.head(&path).await.map_err(|err| match err {
            object_store::Error::NotFound { .. } => {
                AppError::not_found("files.not_found").with("key", key)
            }
            other => {
                tracing::error!(error = %other, key, "a file could not be read");
                AppError::internal("files.not_read")
            }
        })?;
        let size = found.size;
        // A range must have at least one byte and start inside the object;
        // an empty file and a request for no bytes are both that empty answer.
        if size == 0 || most == 0 {
            return Ok((Vec::new(), size));
        }
        let bytes = self
            .inner
            .get_range(&path, 0..most as u64)
            .await
            .map_err(|err| match err {
                object_store::Error::NotFound { .. } => {
                    AppError::not_found("files.not_found").with("key", key)
                }
                other => {
                    tracing::error!(error = %other, key, "a file could not be read");
                    AppError::internal("files.not_read")
                }
            })?;
        Ok((bytes.to_vec(), size))
    }
    /// Put a file from disk, a part at a time (spec 082): an owner's takeout
    /// may be larger than a server should hold at once, and `put` holds all of
    /// it. Answers how many bytes went. A file that stops half way is not
    /// left behind as if it were whole.
    pub async fn put_file(&self, key: &str, from: &std::path::Path) -> Result<u64> {
        use tokio::io::AsyncReadExt as _;
        let not_written = |err: &dyn std::fmt::Display| {
            tracing::error!(error = %err, key, "a file could not be written");
            AppError::internal("files.not_written")
        };
        let mut file = tokio::fs::File::open(from)
            .await
            .map_err(|err| not_written(&err))?;
        let upload = self
            .inner
            .put_multipart(&StorePath::from(key))
            .await
            .map_err(|err| not_written(&err))?;
        let mut parts = object_store::WriteMultipart::new(upload);
        let mut buffer = vec![0u8; 1 << 20];
        let mut written = 0u64;
        loop {
            let read = match file.read(&mut buffer).await {
                Ok(read) => read,
                Err(err) => {
                    let _ = parts.abort().await;
                    return Err(not_written(&err));
                }
            };
            if read == 0 {
                break;
            }
            // At most a few parts in the air: what is read waits for them.
            if let Err(err) = parts.wait_for_capacity(4).await {
                let _ = parts.abort().await;
                return Err(not_written(&err));
            }
            parts.write(&buffer[..read]);
            written += read as u64;
        }
        parts.finish().await.map_err(|err| not_written(&err))?;
        Ok(written)
    }

    /// A file as its length and a stream of its bytes, handed on as they are
    /// read rather than held whole (spec 082).
    pub async fn stream(
        &self,
        key: &str,
    ) -> Result<(
        u64,
        futures::stream::BoxStream<'static, std::io::Result<bytes::Bytes>>,
    )> {
        let path = StorePath::from(key);
        let found = self.inner.get(&path).await.map_err(|err| match err {
            object_store::Error::NotFound { .. } => {
                AppError::not_found("files.not_found").with("key", key)
            }
            other => {
                tracing::error!(error = %other, key, "a file could not be read");
                AppError::internal("files.not_read")
            }
        })?;
        let size = found.meta.size;
        let bytes = found
            .into_stream()
            .map(|part| part.map_err(std::io::Error::other))
            .boxed();
        Ok((size, bytes))
    }

    pub async fn delete(&self, key: &str) -> Result<()> {
        let path = StorePath::from(key);
        match self.inner.delete(&path).await {
            Ok(()) => Ok(()),
            // Already gone is the outcome the caller wanted.
            Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(err) => {
                tracing::error!(error = %err, key, "a file could not be deleted");
                Err(AppError::internal("files.not_deleted"))
            }
        }
    }

    /// Every key under a prefix. Used by an export and by a delete, which are
    /// the two places that must not miss a file.
    pub async fn keys(&self, prefix: &str) -> Result<Vec<String>> {
        let prefix = StorePath::from(prefix);
        let mut listing = self.inner.list(Some(&prefix));
        let mut keys = Vec::new();
        while let Some(item) = listing.next().await {
            let object = item.map_err(|err| {
                tracing::error!(error = %err, "the file store could not be listed");
                AppError::internal("files.not_listed")
            })?;
            keys.push(object.location.to_string());
        }
        keys.sort();
        Ok(keys)
    }

    /// Remove everything under a prefix. What deleting a tenant does.
    pub async fn delete_prefix(&self, prefix: &str) -> Result<usize> {
        let keys = self.keys(prefix).await?;
        for key in &keys {
            self.delete(key).await?;
        }
        tracing::warn!(prefix, files = keys.len(), "files removed");
        Ok(keys.len())
    }

    /// Copy every file into `dest`, then delete it here (spec 178, B55).
    /// A folder of files moving onto S3, or any other store. A file that does
    /// not land stays here. `dest` is a different store: the same one would
    /// delete what it just wrote.
    pub async fn move_into(&self, dest: &Store) -> Result<usize> {
        let mut listing = self.inner.list(None);
        let mut keys = Vec::new();
        while let Some(item) = listing.next().await {
            let object = item.map_err(|err| {
                tracing::error!(error = %err, "the file store could not be listed");
                AppError::internal("files.not_listed")
            })?;
            keys.push(object.location.to_string());
        }
        keys.sort();
        for key in &keys {
            let bytes = self.get(key).await?;
            dest.put(key, bytes).await?;
            self.delete(key).await?;
        }
        Ok(keys.len())
    }
}

/// Where one tenant's files live. Every key begins with this, so a tenant's
/// files can be listed, exported and deleted as one thing, and so a key can
/// never wander into another tenant's space.
pub fn prefix_of(tenant: &TenantId) -> String {
    format!("tenants/{}", tenant.as_str())
}

/// Whether a key names bytes inside the one folder this workspace owns.
///
/// The separator is part of the prefix: without it `tenants/acme2/x` would
/// pass as `acme`'s. `..` and a leading `/` could climb out of the folder even
/// with the right prefix in front, so neither is a key this workspace wrote.
fn key_is_this_workspaces(handle: &Handle, key: &str) -> bool {
    let own = format!("tenants/{}/", handle.tenant_key());
    !key.contains("..") && !key.starts_with('/') && key.starts_with(&own)
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: String,
    pub key: String,
    pub name: String,
    pub content_type: String,
    pub size: i64,
    pub checksum: String,
    /// Words read from a spreadsheet, a word document, an open document or a
    /// PDF. None for anything this workspace cannot read, or a file past the
    /// reader's size or time limit.
    #[serde(default)]
    pub words: Option<String>,
    /// What it belongs to, as `table:id`, or nothing when it stands alone.
    pub about: Option<String>,
    pub retention: String,
    /// A module permission the session needs in addition to files.read.
    #[serde(default)]
    pub read_permission: Option<String>,
    pub created_at: DateTime<Utc>,
    pub created_by: String,
    /// When an erasure marked it (spec 030): it is gone for everybody from
    /// then, and its bytes go in the sweep that follows.
    #[serde(default, skip_serializing)]
    pub removed_at: Option<DateTime<Utc>>,
}

const FIELDS: &str = "record::id(id) AS id, key, name, content_type, size, checksum, words, \
                      about, retention, read_permission, created_at, created_by, removed_at";

/// What a caller hands over when attaching a file.
pub struct NewAttachment<'a> {
    pub name: &'a str,
    pub content_type: &'a str,
    pub bytes: Vec<u8>,
    pub about: Option<String>,
    pub retention: Retention,
}

/// Promote a scratch attachment to regulated inside the owning module's write.
/// The caller binds `$file`; no other retention class may be promoted.
pub const REGULATE: &str = "UPDATE type::record('attachment', $file) SET retention = 'regulated' WHERE retention = 'scratch'";

/// Give the owning module's readers access to its file inside the same write.
/// The caller binds `$file` and `$read_permission`.
pub const RESTRICT: &str =
    "UPDATE type::record('attachment', $file) SET read_permission = $read_permission";

/// Write the bytes and the row that remembers them.
///
/// The row is written after the bytes, so a failure leaves a file nobody
/// mentions rather than a mention of a file nobody has. The first is rubbish to
/// sweep up; the second is a broken record.
pub async fn attach(
    handle: &Handle,
    store: &Store,
    tenant: &TenantId,
    actor: &str,
    file: NewAttachment<'_>,
) -> Result<Attachment> {
    attach_walled(handle, store, tenant, actor, file, None).await
}

/// Where a file is kept and who opens it, when the caller decides both
/// rather than the record it is about: the company it is written in, and the
/// module permission a session needs to open it.
pub struct Wall<'a> {
    pub company: &'a str,
    pub read_permission: &'a str,
}

/// [`attach`], with the file written in the company the wall names and
/// closed to those without its permission in the same write that makes the
/// row, so it is never open to anybody else.
pub async fn attach_walled(
    handle: &Handle,
    store: &Store,
    tenant: &TenantId,
    actor: &str,
    file: NewAttachment<'_>,
    wall: Option<Wall<'_>>,
) -> Result<Attachment> {
    if let Some(about) = file.about.as_deref() {
        names_a_record(about)?;
    }
    // Asked before the bytes are written, so a refusal leaves nothing behind.
    let company = match &wall {
        Some(wall) => crate::company::write_company(handle, Some(wall.company))?,
        None => company_for(handle, file.about.as_deref()).await?,
    };
    let read_permission = wall.map(|wall| wall.read_permission.to_string());
    let id = crate::ids::new_id();
    let key = format!("{}/{}", prefix_of(tenant), id);
    // A picture is kept without what it says of where and how it was taken,
    // whoever attaches it and from wherever (`pictures`); its size and its
    // checksum are those of what is kept.
    let bytes = match crate::pictures::without_metadata(&file.bytes)? {
        Some(kept) => kept,
        None => file.bytes,
    };
    let size = bytes.len() as i64;
    let checksum = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    let words = crate::extract::words(file.name, file.content_type, &bytes);

    store.put(&key, bytes).await?;

    let response = handle
        .conn()
        .query(format!(
            "CREATE type::record('attachment', $id) SET
                 key = $key, name = $name, content_type = $content_type,
                 size = $size, checksum = $checksum, words = $words, about = $about,
                 retention = $retention, created_by = $actor,
                 company = type::record('company', $company),
                 read_permission = $read_permission ?? NONE
             RETURN {FIELDS}"
        ))
        .bind(("id", id))
        .bind(("key", key.clone()))
        .bind(("name", file.name.to_string()))
        .bind(("content_type", file.content_type.to_string()))
        .bind(("size", size))
        .bind(("checksum", checksum))
        .bind(("words", words))
        .bind(("about", file.about))
        .bind(("retention", file.retention.as_str().to_string()))
        .bind(("actor", actor.to_string()))
        .bind(("company", company))
        .bind(("read_permission", read_permission))
        .await
        .map_err(AppError::from);
    let row = match response {
        Ok(mut response) => response
            .take::<Option<Attachment>>(0)
            .map_err(AppError::from)
            .and_then(|row| row.ok_or_else(|| AppError::internal("files.not_attached"))),
        Err(err) => Err(err),
    };
    if row.is_err() {
        // Bytes no row points at are bytes nothing will ever sweep.
        if let Err(cleanup) = store.delete(&key).await {
            tracing::error!(key, error = %cleanup.code, "bytes of a file that was not attached were left behind");
        }
    }
    row
}

/// One attachment's bytes, checked against what was written.
pub async fn read(handle: &Handle, store: &Store, id: &str) -> Result<(Attachment, Vec<u8>)> {
    let row = get(handle, id).await?;
    checked_bytes(handle, store, id, row).await
}

/// The bytes of a file a workspace row links to, the workspace's logo, read
/// whichever company uploaded it. The id is the row's, never a caller's: the
/// link was checked when it was written (`branding::set_logo` reads the file
/// through [`get`]), the way a line is reached through its parent.
pub(crate) async fn read_linked(
    handle: &Handle,
    store: &Store,
    id: &str,
) -> Result<(Attachment, Vec<u8>)> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('attachment', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Attachment> = response.take(0).map_err(AppError::from)?;
    let row = row.ok_or_else(|| AppError::not_found("files.not_found").with("id", id))?;
    checked_bytes(handle, store, id, row).await
}

async fn checked_bytes(
    handle: &Handle,
    store: &Store,
    id: &str,
    row: Attachment,
) -> Result<(Attachment, Vec<u8>)> {
    if row.removed_at.is_some() {
        return Err(AppError::not_found("files.not_found").with("id", id));
    }
    // A row is not a permission: a takeout can carry one whose key names
    // another workspace's file. The bytes this workspace may read are the
    // ones under its own prefix, wherever the row came from.
    if !key_is_this_workspaces(handle, &row.key) {
        tracing::error!(id, key = %row.key, "an attachment names a file outside its workspace");
        return Err(AppError::forbidden("files.not_yours").with("id", id));
    }
    let bytes = store.get(&row.key).await?;
    let checksum = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    if checksum != row.checksum {
        tracing::error!(
            id,
            key = row.key,
            "a file is not what it was when it was written"
        );
        return Err(AppError::internal("files.changed_underneath"));
    }
    Ok((row, bytes))
}

/// One file's row, when it is in a company this request sees. Another
/// company's file is `files.not_found`, the same answer as no file at all.
pub async fn get(handle: &Handle, id: &str) -> Result<Attachment> {
    let (open, companies) = crate::company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('attachment', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Attachment> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("files.not_found").with("id", id))
}

/// Enforce the owning module's extra reader rule at the session boundary.
pub fn may_read(principal: &crate::identity::Principal, row: &Attachment) -> Result<()> {
    if row
        .read_permission
        .as_deref()
        .is_some_and(|permission| !crate::permission::allows_for(principal, permission))
    {
        return Err(AppError::forbidden("files.not_yours").with("id", &row.id));
    }
    Ok(())
}

/// The company a new file is written in: the company of the tagged record it
/// is about, or else the one this request is working in. A narrowed request
/// that names another company's record is `identity.not_in_company`.
async fn company_for(handle: &Handle, about: Option<&str>) -> Result<String> {
    let owner = match about {
        Some(about) => company_of_record(handle, about).await?,
        None => None,
    };
    crate::company::write_company(handle, owner.as_deref())
}

/// The company of the record `about` names, when its table is behind the
/// company wall and the record is there.
async fn company_of_record(handle: &Handle, about: &str) -> Result<Option<String>> {
    match about.split_once(':') {
        Some((table, id)) => crate::company::of_record(handle, table, id).await,
        None => Ok(None),
    }
}

/// Give every file from before attachments carried a company its company
/// (identity schema 98). A file about a tagged record that is still there
/// takes that record's company. Any other file takes its uploader's company
/// when the uploader belongs to exactly one, and `company:the`, the
/// workspace's first, otherwise. Run on the machine's open handle by the
/// upgrade; a second run finds no row without a company.
pub async fn assign_companies(handle: &Handle) -> Result<usize> {
    #[derive(Deserialize, SurrealValue)]
    struct Old {
        id: String,
        about: Option<String>,
        created_by: String,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, about, created_by FROM attachment
             WHERE company = NONE",
        )
        .await
        .map_err(AppError::from)?;
    let old: Vec<Old> = response.take(0).map_err(AppError::from)?;
    let mut uploaders: std::collections::HashMap<String, String> = Default::default();
    for row in &old {
        let tagged = match row.about.as_deref() {
            Some(about) => company_of_record(handle, about).await?,
            None => None,
        };
        let company = match tagged {
            Some(company) => company,
            None => {
                if let Some(known) = uploaders.get(&row.created_by) {
                    known.clone()
                } else {
                    let of = crate::identity::companies_of(handle, &row.created_by).await?;
                    let company = match of.as_slice() {
                        [only] => only.clone(),
                        _ => crate::identity::DEFAULT_COMPANY.to_string(),
                    };
                    uploaders.insert(row.created_by.clone(), company.clone());
                    company
                }
            }
        };
        handle
            .conn()
            .query(
                "UPDATE type::record('attachment', $id)
                 SET company = type::record('company', $company)",
            )
            .bind(("id", row.id.clone()))
            .bind(("company", company))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
    }
    if !old.is_empty() {
        tracing::info!(
            files = old.len(),
            "files from before the company wall were given their company"
        );
    }
    Ok(old.len())
}

/// Whether a key is already some file's own.
///
/// `files.attach` writes the bytes it is handed again under a key of the new
/// row's, then deletes them under the key it was handed. Handed a kept file's
/// own key, it deleted that file's bytes: a picture somebody chose, gone
/// (Yerly's audit, 2026-10-05).
pub async fn is_attached(handle: &Handle, key: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM attachment WHERE key = $key LIMIT 1")
        .bind(("key", key.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

/// Say what a file is about, after the fact: `table:id`, or nothing.
///
/// What a file belongs to is named as its record is, `<kind>:<id>` (a
/// document's file is `document:<id>`), never a bare id: the kind is what
/// tells whose module the file is, so that a person narrowed away from that
/// module is refused it at the door (spec 037).
pub fn names_a_record(about: &str) -> Result<()> {
    let named = about.split_once(':').is_some_and(|(kind, id)| {
        kind.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && kind
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            && !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    });
    if named {
        Ok(())
    } else {
        Err(AppError::new("files.about_names_its_record").on_field("about"))
    }
}

/// A file uploaded from a form arrives before the record it is for is saved,
/// so it arrives about nothing; the action that keeps it says what it belongs
/// to here. That is also what a product reads to decide whether a file is
/// public (`xlarge_door::Product::public_file`, ADR 0031).
///
/// A file told it is about a company-tagged record moves to that record's
/// company, which must be one this request may write in. Any other record
/// leaves the file in the company it already has.
pub async fn set_about(handle: &Handle, id: &str, about: Option<&str>) -> Result<Attachment> {
    if let Some(about) = about {
        names_a_record(about)?;
    }
    let owner = match about {
        Some(about) => company_of_record(handle, about).await?,
        None => None,
    };
    let company = match owner {
        Some(owner) => Some(crate::company::write_company(handle, Some(&owner))?),
        None => None,
    };
    let (open, companies) = crate::company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('attachment', $id)
             SET about = $about,
                 company = IF $company THEN type::record('company', $company) ELSE company END
             WHERE {READ_IN} RETURN {FIELDS}"
        ))
        .bind(("company", company))
        .bind(("id", id.to_string()))
        .bind(("about", about.map(str::to_string)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Attachment> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("files.not_found").with("id", id))
}

/// Change the module permission a session needs to open a file. A caller makes
/// a restriction before the write that needs it, so a failure stays closed.
pub async fn set_read_permission(
    handle: &Handle,
    id: &str,
    permission: &str,
) -> Result<Attachment> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('attachment', $id) SET read_permission = $permission
             RETURN {FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("permission", permission.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Attachment> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("files.not_found").with("id", id))
}

/// Attach a file to a record unless that record already holds it: the same
/// name and the same bytes, as they are kept. A letter read again after a
/// failure keeps each of its files once. Answers the
/// file, and whether it was attached now.
pub async fn attach_once(
    handle: &Handle,
    store: &Store,
    tenant: &TenantId,
    actor: &str,
    file: NewAttachment<'_>,
) -> Result<(Attachment, bool)> {
    if let Some(about) = file.about.as_deref() {
        names_a_record(about)?;
        // What `attach` keeps, so the checksum is the one it would store.
        let kept = crate::pictures::without_metadata(&file.bytes)?;
        let checksum = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(
            kept.as_deref().unwrap_or(&file.bytes),
        ));
        let mut response = handle
            .conn()
            .query(format!(
                "SELECT {FIELDS} FROM attachment
                 WHERE about = $about AND name = $name AND checksum = $checksum
                   AND removed_at = NONE
                 ORDER BY id LIMIT 1"
            ))
            .bind(("about", about.to_string()))
            .bind(("name", file.name.to_string()))
            .bind(("checksum", checksum))
            .await
            .map_err(AppError::from)?;
        let found: Option<Attachment> = response.take(0).map_err(AppError::from)?;
        if let Some(found) = found {
            return Ok((found, false));
        }
    }
    Ok((attach(handle, store, tenant, actor, file).await?, true))
}

/// Everything attached to one record.
pub async fn about(handle: &Handle, about: &str) -> Result<Vec<Attachment>> {
    let (open, companies) = crate::company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM attachment WHERE about = $about AND removed_at = NONE{READ_AND}
             ORDER BY created_at DESC"
        ))
        .bind(("about", about.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// A page of files, newest first, all of them or the ones on one record.
pub async fn list_page(
    handle: &Handle,
    page: &crate::page::Page,
    about: Option<String>,
) -> Result<crate::page::Listing<Attachment>> {
    // A file an erasure marked is gone from every list at once, before the
    // sweep that removes its bytes (spec 030).
    // Another company's file is not named either (spec 189).
    let mut filter: Vec<&str> = if about.is_some() {
        vec!["about = $about", "removed_at = NONE", READ_IN]
    } else {
        vec!["removed_at = NONE", READ_IN]
    };
    if page.searched().is_some() {
        filter.push("words @@ $query");
    }
    let mut binds = page.query_binds();
    crate::company::extend_binds(handle, &mut binds);
    if let Some(about) = about {
        binds.push(("about", serde_json::Value::String(about)));
    }
    crate::page::read(
        handle,
        crate::page::Source {
            table: "attachment",
            fields: FIELDS,
            order_by: "id",
            sort_key: crate::page::SortKey::Id,
            newest_first: true,
            filter: &filter,
        },
        page,
        binds,
        |row: &Attachment| crate::page::Cursor::by_id(row.id.clone()),
    )
    .await
}

pub async fn list(handle: &Handle) -> Result<Vec<Attachment>> {
    let (open, companies) = crate::company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM attachment WHERE removed_at = NONE{READ_AND}
             ORDER BY created_at DESC"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Remove a regulated attachment after its owning module recorded its expiry.
/// Missing bytes or a missing row are already expired, so a retry can finish
/// the owning record's write.
pub async fn expire_regulated(handle: &Handle, store: &Store, id: &str) -> Result<()> {
    match get(handle, id).await {
        Ok(_) => {}
        Err(err) if err.code == "files.not_found" => return Ok(()),
        Err(err) => return Err(err),
    }
    handle
        .conn()
        .query(
            "UPDATE type::record('attachment', $id)
             SET retention = 'ordinary', read_permission = NONE",
        )
        .bind(("id", id.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    remove(handle, store, id).await
}

/// Remove one attachment, bytes and row.
///
/// A regulated file is refused: keeping it is the point of the class, and a
/// caller that means it has to change the class first, deliberately.
pub async fn remove(handle: &Handle, store: &Store, id: &str) -> Result<()> {
    let row = get(handle, id).await?;
    if row.retention == Retention::Regulated.as_str() {
        return Err(AppError::forbidden("files.kept_by_law").with("id", id));
    }
    // Removing is deleting bytes, and a row that points outside this workspace
    // must not take another workspace's file with it.
    if !key_is_this_workspaces(handle, &row.key) {
        tracing::error!(id, key = %row.key, "an attachment names a file outside its workspace");
        return Err(AppError::forbidden("files.not_yours").with("id", id));
    }
    store.delete(&row.key).await?;
    handle
        .conn()
        .query("DELETE type::record('attachment', $id)")
        .bind(("id", id.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// Every file of one tenant, as the export carries them: the row, and the bytes
/// encoded so that a text dump can hold them.
pub async fn export(handle: &Handle, store: &Store) -> Result<Vec<(Attachment, Vec<u8>)>> {
    let mut out = Vec::new();
    for row in list(handle).await? {
        // A takeout must not carry another workspace's bytes home just
        // because a bad row names them.
        if !key_is_this_workspaces(handle, &row.key) {
            tracing::error!(id = %row.id, key = %row.key, "an attachment names a file outside its workspace");
            return Err(AppError::forbidden("files.not_yours").with("id", row.id));
        }
        let bytes = store.get(&row.key).await?;
        out.push((row, bytes));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tenants_files_are_under_its_own_name() {
        let tenant = TenantId::parse("acme").expect("a key");
        assert_eq!(prefix_of(&tenant), "tenants/acme");
        // Two tenants cannot reach each other's prefix, whatever a key says.
        let other = TenantId::parse("acme_two").expect("a key");
        assert!(!prefix_of(&other).starts_with(&format!("{}/", prefix_of(&tenant))));
    }

    #[test]
    fn maintenance_is_a_file_in_the_files_folder() {
        let root = std::env::temp_dir().join(format!(
            "xlarge-maintenance-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let store = Store::folder(&root).expect("folder");
        assert!(!store.maintenance(), "a fresh folder is not updating");
        assert!(!Store::in_memory().maintenance());
        std::fs::write(root.join("maintenance"), b"").expect("flag");
        assert!(
            store.maintenance(),
            "the door reads the flag on each request"
        );
        std::fs::remove_file(root.join("maintenance")).expect("clear");
        assert!(
            !store.maintenance(),
            "clearing the file is what turns it off"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_retention_class_nobody_defined_is_refused() {
        assert_eq!(
            "regulated".parse::<Retention>().expect("a class"),
            Retention::Regulated
        );
        let err = "forever".parse::<Retention>().expect_err("not a class");
        assert_eq!(err.code, "files.unknown_retention");
    }

    /// The public Azurite account key, from Microsoft's emulator docs. It
    /// builds a client and does not open a connection.
    const EMULATOR_KEY: &str =
        "Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==";

    #[test]
    fn an_azure_container_is_a_store_before_it_is_called() {
        let store = Store::azure("devstoreaccount1", "files", EMULATOR_KEY).expect("a container");
        assert_eq!(store.kind(), "azure");
        assert!(store.volume().is_none());
        assert!(Store::azure("", "files", EMULATOR_KEY).is_err());
    }

    #[tokio::test]
    async fn a_folder_of_files_moves_and_the_source_is_left_empty() {
        let from = Store::in_memory();
        let dest = Store::in_memory();
        from.put("tenants/acme/a.txt", b"one".to_vec())
            .await
            .expect("put");
        from.put("tenants/acme/b.txt", b"two".to_vec())
            .await
            .expect("put");
        assert_eq!(from.move_into(&dest).await.expect("move"), 2);
        assert!(from.keys("tenants/acme").await.expect("list").is_empty());
        assert_eq!(dest.get("tenants/acme/a.txt").await.expect("a"), b"one");
        assert_eq!(dest.get("tenants/acme/b.txt").await.expect("b"), b"two");
        assert_eq!(from.move_into(&dest).await.expect("nothing left"), 0);
    }

    /// The attach guard asks for a header, not the whole file (security
    /// review 2026-11-27, finding 3). Each shape a store can hold answers the
    /// same way, in memory and on a folder.
    async fn head_cases(store: &Store) {
        let cases: [(&str, &[u8]); 4] = [
            ("tenants/acme/short", b"short"),
            ("tenants/acme/exact", b"eight888"),
            ("tenants/acme/long", b"0123456789"),
            ("tenants/acme/empty", b""),
        ];
        for (key, body) in cases {
            store.put(key, body.to_vec()).await.expect("put");
        }

        let (head, size) = store.head("tenants/acme/short", 1445).await.expect("short");
        assert_eq!(head, b"short");
        assert_eq!(size, 5);

        let (head, size) = store.head("tenants/acme/exact", 8).await.expect("exact");
        assert_eq!(head, b"eight888");
        assert_eq!(size, 8);

        let (head, size) = store.head("tenants/acme/long", 4).await.expect("long");
        assert_eq!(head, b"0123");
        assert_eq!(size, 10);

        let (head, size) = store.head("tenants/acme/empty", 4).await.expect("empty");
        assert!(head.is_empty());
        assert_eq!(size, 0);

        let err = store
            .head("tenants/acme/missing", 4)
            .await
            .expect_err("missing");
        assert_eq!(err.code, "files.not_found");
    }

    #[tokio::test]
    async fn a_head_from_memory_is_at_most_what_was_asked_for() {
        head_cases(&Store::in_memory()).await;
    }

    #[tokio::test]
    async fn a_head_from_a_folder_is_at_most_what_was_asked_for() {
        let root = std::env::temp_dir().join(format!(
            "xlarge-head-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let store = Store::folder(&root).expect("folder");
        head_cases(&store).await;
        let _ = std::fs::remove_dir_all(&root);
    }
}
