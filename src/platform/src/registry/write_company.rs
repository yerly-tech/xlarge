//! Which company's managers are asked to approve a gated write.

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

use super::{ActionKind, Registry};
use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::{company, identity};

type Lookup<'a> = Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>>;

/// Only the declared fields reach the lookup. A company name on a lead
/// or visitor can never accidentally become a workspace company id.
#[derive(Debug, Clone, Copy)]
pub struct WriteCompany {
    pub action: &'static str,
    pub fields: &'static [&'static str],
    pub resolve: for<'a> fn(&'a Ctx, Value) -> Lookup<'a>,
}

impl WriteCompany {
    /// The subset of the action input visible to this lookup.
    pub fn inputs(&self, input: &Value) -> Value {
        Value::Object(
            self.fields
                .iter()
                .map(|&key| (key.to_owned(), input[key].clone()))
                .collect(),
        )
    }

    pub(crate) async fn company(&self, ctx: &Ctx, input: &Value) -> Result<Option<String>> {
        (self.resolve)(ctx, self.inputs(input)).await
    }
}

/// What a module says of its gated writes, beside its `SUBJECTS`: whose
/// managers are asked. A write that changes the record its `id` names, and
/// says in `SUBJECTS` what kind of record it is about, needs no line here: the
/// platform finds that record's company. Every other one is in exactly one of
/// these lists, and the server's walk of its registry names one that is in
/// none (`gated_company_walks.rs`).
#[derive(Debug, Clone, Copy)]
pub struct WriteCompanies {
    /// Found by the module's own read: a record named by its code, or one
    /// whose kind the input says.
    pub lookups: &'static [WriteCompany],
    /// The action, the field that holds a record's id, and the kind of that
    /// record: its company, or that of the record it is reached through
    /// (`company::reads_record`). A field the write also reads by another name
    /// says both, `task|id`: a form opened on the parent sends it as `id`. A
    /// field left empty is the current company.
    pub records: &'static [(&'static str, &'static str, &'static str)],
    /// The current company: the write makes something new that hangs on no
    /// company's record, or changes what every company shares.
    pub current: &'static [&'static str],
}

/// How the company of one gated write is found.
#[derive(Debug, Clone, Copy)]
pub enum WriteSource {
    Lookup(WriteCompany),
    Record {
        field: &'static str,
        kind: &'static str,
    },
    Current,
}

impl WriteSource {
    /// Whether the write's `id` is the record it is about, for an inbox to
    /// name. An extra `id` beside a declared parent is nobody's.
    pub(crate) fn is_about_its_id(&self) -> bool {
        match self {
            Self::Lookup(lookup) => lookup.fields.contains(&"id"),
            Self::Record { field, .. } => field.split('|').any(|name| name == "id"),
            Self::Current => true,
        }
    }

    /// None is the company the person is working in.
    pub(crate) async fn company(&self, ctx: &Ctx, input: &Value) -> Result<Option<String>> {
        match self {
            Self::Lookup(lookup) => lookup.company(ctx, input).await,
            Self::Record { field, kind } => {
                for name in field.split('|') {
                    if let Some(id) = input[name].as_str().filter(|id| !id.trim().is_empty()) {
                        return record_company(ctx.handle(), kind, id, name).await;
                    }
                }
                Ok(None)
            }
            Self::Current => Ok(None),
        }
    }
}

/// The company of a record a write names, for a lookup that has read what kind
/// of record it is and its id (bare, or `kind:id`). One that is not there is
/// refused before anybody is asked. None for a kind every company shares, and
/// in a workspace with one company, where there is nothing to tell apart.
pub async fn record_company(
    handle: &Handle,
    kind: &str,
    id: &str,
    field: &str,
) -> Result<Option<String>> {
    if !company::places(kind) || !tells_companies_apart(handle).await? {
        return Ok(None);
    }
    let id = id.trim();
    let id = id
        .strip_prefix(company::table_of(kind))
        .and_then(|rest| rest.strip_prefix(':'))
        .unwrap_or(id);
    company::reads_record(handle, kind, id)
        .await?
        .flatten()
        .map(Some)
        .ok_or_else(|| AppError::not_found("approvals.no_such_record").on_field(field))
}

/// Whether this workspace has companies to tell apart. With one, a lookup that
/// reads a record by its number has nothing to say, and refuses nothing.
pub async fn tells_companies_apart(handle: &Handle) -> Result<bool> {
    Ok(identity::companies(handle).await?.len() > 1)
}

impl Registry {
    /// Register once, alongside the action's subject.
    pub fn declare_write_companies(&mut self, sources: &[WriteCompany]) -> Result<()> {
        for source in sources {
            self.declare_write_source(source.action, WriteSource::Lookup(*source))?;
        }
        Ok(())
    }

    /// Everything a module says of its gated writes. Refused at boot: an
    /// action that is no write of this build, one said twice, and a record of
    /// a kind the company wall does not place.
    pub fn say_write_companies(&mut self, said: &WriteCompanies) -> Result<()> {
        self.declare_write_companies(said.lookups)?;
        for &(action, field, kind) in said.records {
            if !company::places(kind) {
                return Err(AppError::internal("registry.bad_write_company")
                    .with("action", action)
                    .with("kind", kind));
            }
            self.declare_write_source(action, WriteSource::Record { field, kind })?;
        }
        for action in said.current {
            self.declare_write_source(action, WriteSource::Current)?;
        }
        Ok(())
    }

    fn declare_write_source(&mut self, action: &'static str, source: WriteSource) -> Result<()> {
        if self.get(action)?.kind != ActionKind::Write || self.write_source(action).is_some() {
            return Err(AppError::internal("registry.bad_write_company").with("action", action));
        }
        self.tables_mut().write_sources.insert(action, source);
        Ok(())
    }

    /// How this write's company is found, where its module said.
    pub fn write_source(&self, action: &str) -> Option<&WriteSource> {
        self.tables.write_sources.get(action)
    }

    /// The lookup of its own this write declares.
    pub fn write_company(&self, action: &str) -> Option<&WriteCompany> {
        match self.write_source(action)? {
            WriteSource::Lookup(lookup) => Some(lookup),
            _ => None,
        }
    }
}
