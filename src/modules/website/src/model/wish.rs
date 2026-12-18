use serde::{Deserialize, Serialize};

/// A published listing a portal customer kept. The subject stays off the wire.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedWish {
    pub id: String,
    pub listing: String,
    pub slug: String,
    pub name: String,
    /// Whether this customer asked to be told when it is back (gap B19).
    pub notify: bool,
}

/// The listing a portal customer wants to keep or leave.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WishTarget {
    pub listing: String,
}
