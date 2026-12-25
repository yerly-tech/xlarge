use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::manifest::ReleaseManifest;
use crate::signature::{self, ReleaseKeys, Side, Signatures};
use crate::system::System;

/// Where a release manifest comes from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseSource {
    /// A file a person downloaded, with its `.sig` beside it.
    File(PathBuf),
    /// An address: the manifest, and its `.sig` at the same address with
    /// `.sig` after it.
    Url(String),
}

impl ReleaseSource {
    /// A file or an address, read the way a person writes it.
    pub fn parse(value: &str) -> Self {
        if value.starts_with("http://") || value.starts_with("https://") {
            ReleaseSource::Url(value.to_string())
        } else {
            ReleaseSource::File(PathBuf::from(value))
        }
    }

    /// What this source is, for a line a person reads.
    pub fn describe(&self) -> String {
        match self {
            ReleaseSource::File(path) => path.display().to_string(),
            ReleaseSource::Url(url) => url.clone(),
        }
    }

    /// The manifest's text and its two signatures' text. A signature that is
    /// not there is `None`, which [`signature::verify_release`] refuses by name.
    pub fn read(&self, system: &dyn System) -> Result<(String, Signatures), Error> {
        match self {
            ReleaseSource::File(path) => {
                let text = std::fs::read_to_string(path).map_err(|source| Error::Io {
                    path: path.clone(),
                    source,
                })?;
                Ok((text, Signatures::beside(path)))
            }
            // `curl` is the one program every Debian and Ubuntu has that speaks
            // https with the machine's own certificate store.
            ReleaseSource::Url(url) => {
                let text = system
                    .run("curl", &["-fsSL", "--max-time", "60", url])
                    .map_err(|error| {
                        Error::Plan(format!("the manifest could not be fetched: {error}"))
                    })?;
                let fetch = |side: Side| {
                    system
                        .run(
                            "curl",
                            &[
                                "-fsSL",
                                "--max-time",
                                "60",
                                &format!("{url}{}", side.suffix()),
                            ],
                        )
                        .ok()
                };
                Ok((
                    text,
                    Signatures {
                        ed25519: fetch(Side::Ed25519),
                        mldsa: fetch(Side::MlDsa87),
                    },
                ))
            }
        }
    }
}

/// Read a release manifest from `source` and check both of its detached
/// signatures, Ed25519 and ML-DSA-87, against `keys` (spec 234). A side with no
/// key refuses: a build that cannot check a signature must not take a release.
/// An update and an install both read a release through here (ADR 0044). The
/// manifest's text comes back with it.
pub fn read_signed(
    source: &ReleaseSource,
    keys: &ReleaseKeys,
    system: &dyn System,
) -> Result<(ReleaseManifest, String), Error> {
    if keys.is_empty() {
        return Err(Error::Signature(
            "this build carries no release key, so it cannot check a release".into(),
        ));
    }
    let (text, signatures) = source.read(system)?;
    signature::verify_release(text.as_bytes(), &signatures, keys)?;
    let manifest = ReleaseManifest::parse(&text)?;
    Ok((manifest, text))
}
