//! Company of a gated create whose destination depends on other records.

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

use super::{ActionKind, Registry};
use crate::context::Ctx;
use crate::error::{AppError, Result};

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

impl Registry {
    /// Register once, alongside the action's subject.
    pub fn declare_write_companies(&mut self, sources: &[WriteCompany]) -> Result<()> {
        for source in sources {
            if self.get(source.action)?.kind != ActionKind::Write
                || self.write_company(source.action).is_some()
            {
                return Err(
                    AppError::internal("registry.bad_write_company").with("action", source.action)
                );
            }
            self.tables_mut()
                .write_companies
                .insert(source.action, *source);
        }
        Ok(())
    }

    pub fn write_company(&self, action: &str) -> Option<&WriteCompany> {
        self.tables.write_companies.get(action)
    }
}
