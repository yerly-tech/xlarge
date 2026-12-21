//! The XML-RPC external API that existing ERP client libraries speak, over
//! the door the product already has (spec 195).
//!
//! `/xmlrpc/2/common` answers `version` and `authenticate`. `/xmlrpc/2/object`
//! answers `execute_kw`. A call is an API key (`xl_…`) or it is refused; a
//! password is never looked up. `search_read`, `read`, `create`, `write` and
//! `unlink` are the registry's list, get, create, update and archive (or
//! delete when the module has no archive). The answer is that action's own
//! JSON, written back as XML-RPC. A refusal is the registry's own code.
//!
//! The codec is this file. A `<!` (a doctype, an entity, a comment, a CDATA
//! section) is refused before anything is expanded, and an entity is decoded
//! once into text and never read as markup again. A body past [`MOST_BYTES`]
//! is refused whole.

mod codec;
mod errors;
mod plan;
mod service;
#[cfg(test)]
mod tests;

pub(crate) use service::routes;

/// The most a call may be. The route's body limit is the same number, so a
/// larger upload is refused by the server before this codec sees it.
pub const MOST_BYTES: usize = 1 << 20;
