//! The release manifest: what to run, pinned by digest, and which version it is.
//!
//! For this slice the manifest is a file a person puts beside the install
//! command (spec 147, task 3). Task 5 fetches it and checks its signature
//! before anything is pulled.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Error;

/// One release: a product version and the three images that make it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseManifest {
    /// The product's version, as `just release` tags it.
    pub version: String,
    /// The images this release runs.
    pub images: Images,
    /// The SurrealDB version the database image is, such as `4.1.0`. A
    /// manifest written before SurrealDB 4 does not say: those releases ran
    /// 3.x. An update that crosses a major version moves the database to a
    /// new store through the backup (see [`store_moves`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database_version: Option<String>,
}

/// The major version of a SurrealDB version text: `4` for `4.1.0`.
pub fn surreal_major(version: &str) -> Option<u32> {
    version.trim().split('.').next()?.parse().ok()
}

/// Whether moving from one SurrealDB version to another needs a new store.
///
/// SurrealDB 4.1.2 refuses a store a 3.x release last wrote unless the
/// experimental in-place upgrade is switched on, and that upgrade rewrites the
/// store so no 3.x release opens it again (surrealdb-core 4.1.2,
/// `Datastore::refuse_upgrade_from_3x`; surrealdb-datastore 4.1.2,
/// `UpgradeFrom3xNotEnabled`). This product does not switch it on. A store
/// moves the other way: the old release takes the backup (the server's own
/// export) on the old SurrealDB, the new release starts on an empty store, and
/// the backup is imported into it. The old store is set aside, never opened by
/// the new SurrealDB, and is what a failed move goes back to. An unknown
/// version is taken for a move: every doubt goes through the backup.
pub fn store_moves(from: &str, to: &str) -> bool {
    match (surreal_major(from), surreal_major(to)) {
        (Some(from), Some(to)) => from != to,
        _ => true,
    }
}

/// The SurrealDB version a release with no `database_version` ran.
pub const BEFORE_4: &str = "3.3.5";

/// Where the database container keeps its store for a SurrealDB version. A
/// 3.x store keeps the name it always had, so an install from before this
/// rule is read where it is; a later major has a store of its own beside it.
pub fn compose_store(database_version: &str) -> String {
    match surreal_major(database_version) {
        Some(major) if major >= 4 => format!("surrealkv:///home/nonroot/xlarge-v{major}.db"),
        _ => "surrealkv:///home/nonroot/xlarge.db".to_string(),
    }
}

/// The three images a stack is made of.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Images {
    /// SurrealDB.
    pub database: PinnedImage,
    /// The Yerly XL server.
    pub server: PinnedImage,
    /// Caddy, for TLS and the name in front.
    pub caddy: PinnedImage,
}

/// An image name and the digest it must be run at.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PinnedImage {
    /// The repository, such as `ghcr.io/example/xlarge-server`.
    pub image: String,
    /// `sha256:` and sixty-four hex characters.
    pub digest: String,
}

impl PinnedImage {
    /// The reference a compose file writes: `name@sha256:…`.
    pub fn reference(&self) -> String {
        format!("{}@{}", self.image, self.digest)
    }
}

impl ReleaseManifest {
    /// The SurrealDB version this release's database image runs.
    pub fn database(&self) -> &str {
        self.database_version.as_deref().unwrap_or(BEFORE_4)
    }

    /// Only an already installed release may predate the version field.
    pub(crate) fn require_database_version(&self) -> Result<(), Error> {
        if !self.database_version.as_deref().is_some_and(|v| {
            let parts: Vec<_> = v.split('.').collect();
            parts.len() == 3 && parts.iter().all(|part| part.parse::<u32>().is_ok())
        }) {
            return Err(Error::Manifest(
                "set database_version to the database image version (for example 4.1.2)".into(),
            ));
        }
        Ok(())
    }

    /// Read a manifest from text and check its shape.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let manifest: Self = serde_json::from_str(text)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Read a manifest from a file and check its shape.
    pub fn from_file(path: &Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(path).map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse(&text)
    }

    /// The rules a manifest has to keep before anything is written.
    pub fn validate(&self) -> Result<(), Error> {
        if self.version.trim().is_empty() {
            return Err(Error::Manifest("it names no version".into()));
        }
        for (field, image) in [
            ("database", &self.images.database),
            ("server", &self.images.server),
            ("caddy", &self.images.caddy),
        ] {
            image.validate(field)?;
        }
        Ok(())
    }
}

impl PinnedImage {
    fn validate(&self, field: &str) -> Result<(), Error> {
        if self.image.trim().is_empty() {
            return Err(Error::Manifest(format!("{field} names no image")));
        }
        if self.image.contains('@') {
            return Err(Error::Manifest(format!(
                "{field}'s image already carries a digest; the digest goes in its own field"
            )));
        }
        let last = self.image.rsplit('/').next().unwrap_or_default();
        if last.contains(':') {
            return Err(Error::Manifest(format!(
                "{field}'s image carries a tag; a release pins the digest instead"
            )));
        }
        let Some(hex) = self.digest.strip_prefix("sha256:") else {
            return Err(Error::Manifest(format!(
                "{field}'s digest does not start with sha256:"
            )));
        };
        if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Error::Manifest(format!(
                "{field}'s digest is not sixty-four hex characters"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"{
        "version": "0.1.0",
        "images": {
            "database": {"image": "surrealdb/surrealdb", "digest": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
            "server": {"image": "ghcr.io/example/xlarge-server", "digest": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},
            "caddy": {"image": "caddy", "digest": "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}
        }
    }"#;

    #[test]
    fn a_manifest_names_three_digests() {
        let manifest = ReleaseManifest::parse(GOOD).expect("valid");
        assert_eq!(manifest.version, "0.1.0");
        assert_eq!(
            manifest.images.server.reference(),
            format!("ghcr.io/example/xlarge-server@sha256:{}", "b".repeat(64))
        );
    }

    #[test]
    fn a_manifest_from_before_surrealdb_4_ran_3x_and_a_major_change_moves_the_store() {
        let old = ReleaseManifest::parse(GOOD).expect("valid");
        assert_eq!(old.database(), "3.3.5");
        let new = ReleaseManifest::parse(&GOOD.replacen(
            "\"images\"",
            "\"database_version\": \"4.1.0\", \"images\"",
            1,
        ))
        .expect("valid");
        assert_eq!(new.database(), "4.1.0");
        assert!(store_moves(old.database(), new.database()));
        assert!(store_moves(new.database(), old.database()));
        assert!(!store_moves("4.1.0", "4.2.3"));
        assert!(store_moves("4.1.0", "not a version"));
        assert_eq!(
            compose_store("3.3.5"),
            "surrealkv:///home/nonroot/xlarge.db"
        );
        assert_eq!(
            compose_store("4.1.0"),
            "surrealkv:///home/nonroot/xlarge-v4.db"
        );
        let written = serde_json::to_string(&old).expect("json");
        assert!(
            !written.contains("database_version"),
            "an old manifest is written as it was read: {written}"
        );
    }

    #[test]
    fn a_manifest_without_a_digest_is_refused() {
        let text = GOOD.replace(
            "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
            "latest",
        );
        assert!(ReleaseManifest::parse(&text).is_err());
    }

    #[test]
    fn a_tag_where_a_repository_belongs_is_refused() {
        let text = GOOD.replace("\"image\": \"caddy\"", "\"image\": \"caddy:2\"");
        assert!(ReleaseManifest::parse(&text).is_err());
    }
}
