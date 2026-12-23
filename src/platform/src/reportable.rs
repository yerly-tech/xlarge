//! The sources a report may read (spec 148, part D).
//!
//! A module declares them in its `module.toml`; this reads every declaration
//! of a build against the schema that module applies and keeps the answer.
//! Nothing a model sends reaches the database as a name: the table and every
//! field in a report's query come from here, and the only thing that travels
//! from the input is a bound value.
//!
//! A field is personal when the module's existing `[[personal]]` names it. It
//! is not declared again here, so a reportable source cannot disagree with the
//! erasure catalog about what is somebody's.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::{AppError, Result};
use crate::identity::Role;
use crate::manifest::ModuleManifest;

/// The sources of one build, by the name a model gives.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    sources: BTreeMap<String, Source>,
}

/// One module as the catalog reads it: its manifest and each schema text it
/// applies.
pub struct SourceSchema<'a> {
    pub manifest: &'a ModuleManifest,
    pub schema: Vec<&'a str>,
}

/// One reportable source: a table, its fields, and the module that owns it.
#[derive(Debug, Clone)]
pub struct Source {
    pub name: String,
    pub module: String,
    pub table: String,
    /// The read action that says whether this person reaches the module:
    /// `<module>.read`.
    pub action: String,
    pub date: Option<String>,
    pub date_kind: Option<Kind>,
    pub fields: Vec<Field>,
}

impl Source {
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|field| field.matches(name))
    }

    pub fn shown(&self, role: Role) -> Vec<&Field> {
        self.fields
            .iter()
            .filter(|field| field.show && field.readable_by(role))
            .collect()
    }
}

/// What a report may do with one field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub kind: Kind,
    /// What a report reads when it is not the column of the field's own name:
    /// a path through a link (`invoice.partner`), or another column of the
    /// source's own table (a payment's `held` under `amount`).
    pub path: Option<String>,
    pub filter: bool,
    pub group: bool,
    pub sum: bool,
    pub count: bool,
    pub sort: bool,
    pub show: bool,
    /// Its module's `[[personal]]` names it: erasing a person clears it.
    pub personal: bool,
    /// Roles a read policy keeps it from (spec 023).
    pub hidden_from: Vec<Role>,
}

impl Field {
    pub fn readable_by(&self, role: Role) -> bool {
        !self.hidden_from.contains(&role)
    }

    /// The input field names a model uses (`taxNumber`) and the schema's
    /// (`tax_number`) are one field. The input is only ever a key into this
    /// list; the name written into a query is always `self.name`.
    pub fn matches(&self, asked: &str) -> bool {
        crate::registry::folded(asked) == crate::registry::folded(&self.name)
    }

    pub fn numeric(&self) -> bool {
        matches!(self.kind, Kind::Number | Kind::Money)
    }

    /// The name a query reads: the column itself, or what `path` names.
    /// It is always build text, never a model's word.
    pub fn sql(&self) -> &str {
        self.path.as_deref().unwrap_or(&self.name)
    }
}

/// A field's type, as a module declares it and the schema bears it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
    Money,
    Date,
    DateTime,
    Bool,
    Enum,
    Ref(String),
}

impl Kind {
    pub fn parse(raw: &str) -> Result<Self> {
        Ok(match raw {
            "text" => Kind::Text,
            "number" => Kind::Number,
            "money" => Kind::Money,
            "date" => Kind::Date,
            "datetime" => Kind::DateTime,
            "bool" => Kind::Bool,
            "enum" => Kind::Enum,
            other => match other.strip_prefix("ref:") {
                Some(table) if !table.is_empty() => Kind::Ref(table.to_string()),
                _ => {
                    return Err(
                        AppError::internal("reportable.bad_kind").with("kind", other.to_string())
                    );
                }
            },
        })
    }

    pub fn as_str(&self) -> &str {
        match self {
            Kind::Text => "text",
            Kind::Number => "number",
            Kind::Money => "money",
            Kind::Date => "date",
            Kind::DateTime => "datetime",
            Kind::Bool => "bool",
            Kind::Enum => "enum",
            Kind::Ref(table) => table,
        }
    }

    pub fn numeric(&self) -> bool {
        matches!(self, Kind::Number | Kind::Money)
    }
}

impl Catalog {
    /// Read every `[[reportable]]` of a build against its schema.
    ///
    /// All the ways a declaration is wrong are answered at once, so a build
    /// check says them in one run instead of one per run: an unknown table or
    /// field, a kind the schema does not bear out, a sum on words, a period
    /// field that is not a day, a source named twice.
    pub fn read(sources: &[SourceSchema<'_>]) -> std::result::Result<Self, Vec<String>> {
        let mut owner: BTreeMap<String, String> = BTreeMap::new();
        let mut types: BTreeMap<(String, String), String> = BTreeMap::new();
        for source in sources {
            for text in &source.schema {
                let (tables, fields) = crate::erasure::defined(text);
                for table in tables {
                    owner
                        .entry(table)
                        .or_insert_with(|| source.manifest.key.clone());
                }
                for (table, field, ty) in fields {
                    types.insert((table, field), ty);
                }
            }
        }
        let type_of = |table: &str, field: &str| types.get(&(table.to_string(), field.to_string()));

        let mut wrong = Vec::new();
        let mut catalog = Catalog::default();
        let mut names: BTreeSet<String> = BTreeSet::new();
        for source in sources {
            let module = &source.manifest.key;
            for decl in &source.manifest.reportable {
                let at = format!("{module}: [[reportable]] {}", decl.name);
                for name in [&decl.name, &decl.table]
                    .into_iter()
                    .chain(decl.date.iter())
                    .chain(decl.fields.iter().map(|field| &field.name))
                {
                    if !crate::erasure::plain(name) {
                        wrong.push(format!(
                            "{at}: `{name}` is not a plain name: small letters, digits and \
                             underscores"
                        ));
                    }
                }
                if decl.name.is_empty() {
                    wrong.push(format!("{at} has no name"));
                }
                if !names.insert(decl.name.clone()) {
                    wrong.push(format!("{at} is declared twice; one source, one name"));
                    continue;
                }
                if owner.get(&decl.table) != Some(module) {
                    wrong.push(format!(
                        "{at} names a table `{}` that {module} does not define; a module reports \
                         only its own tables",
                        decl.table
                    ));
                    continue;
                }
                if decl.fields.is_empty() {
                    wrong.push(format!("{at} names no field"));
                }

                // What the module's own `[[personal]]` says, never a second
                // copy: a reportable field is personal exactly when erasure
                // clears it.
                let personal: BTreeSet<String> = source
                    .manifest
                    .personal
                    .iter()
                    .filter(|entry| entry.table == decl.table)
                    .flat_map(|entry| entry.fields.iter().cloned())
                    .collect();
                // What a read policy hides, by the schema spelling of its
                // field. `taxNumber` and `tax_number` are one field.
                let hidden_from = |field: &str| -> Vec<Role> {
                    source
                        .manifest
                        .read_policies
                        .iter()
                        .filter(|policy| {
                            policy.fields.iter().any(|guarded| {
                                crate::registry::folded(guarded) == crate::registry::folded(field)
                            })
                        })
                        .flat_map(|policy| {
                            policy
                                .hidden_from
                                .iter()
                                .filter_map(|role| role.parse().ok())
                        })
                        .collect()
                };

                let mut fields = Vec::new();
                let mut seen: BTreeSet<String> = BTreeSet::new();
                for field in &decl.fields {
                    let kind = match Kind::parse(&field.kind) {
                        Ok(kind) => kind,
                        Err(err) => {
                            wrong.push(format!("{at}: `{}`: {err:?}", field.name));
                            continue;
                        }
                    };
                    if !seen.insert(field.name.clone()) {
                        wrong.push(format!(
                            "{at} names `{}` twice; one field, one declaration",
                            field.name
                        ));
                        continue;
                    }
                    if let Some(path) = field.path.as_ref().filter(|path| path.contains('.')) {
                        // A path is read through a link this source already
                        // declares: every segment is a plain name, and the
                        // first is a ref field. The build's own text, never a
                        // model's.
                        let first = path.split('.').next().unwrap_or_default();
                        let linked = decl
                            .fields
                            .iter()
                            .any(|one| one.name == first && one.kind.starts_with("ref:"));
                        if !linked || !path.split('.').all(crate::erasure::plain) {
                            wrong.push(format!(
                                "{at} `{}` reads `{path}`, which is not a path through a \
                                 declared ref field",
                                field.name
                            ));
                            continue;
                        }
                    } else {
                        // The field's own column, or the one it is read from.
                        let column = field.path.as_ref().unwrap_or(&field.name);
                        let Some(ty) =
                            type_of(&decl.table, column).filter(|_| crate::erasure::plain(column))
                        else {
                            wrong.push(format!(
                                "{at} names `{column}`, which the schema does not define on {}",
                                decl.table
                            ));
                            continue;
                        };
                        if !bears(kind.clone(), ty) {
                            wrong.push(format!(
                                "{at} calls `{}` a {kind:?}, but the schema defines {ty}",
                                field.name
                            ));
                            continue;
                        }
                    }
                    if field.sum && !kind.numeric() {
                        wrong.push(format!(
                            "{at} lets `{}` be summed, and it is {}",
                            field.name,
                            kind.as_str()
                        ));
                    }
                    // Read from another column, it is as personal and as
                    // hidden as that column is.
                    let read_from = field.path.as_ref().filter(|path| !path.contains('.'));
                    let is_personal = personal.iter().any(|known| {
                        [Some(&field.name), read_from]
                            .into_iter()
                            .flatten()
                            .any(|name| {
                                crate::registry::folded(known) == crate::registry::folded(name)
                            })
                    });
                    let mut hidden_from_roles = hidden_from(&field.name);
                    if let Some(column) = read_from {
                        hidden_from_roles.extend(hidden_from(column));
                    }
                    fields.push(Field {
                        name: field.name.clone(),
                        kind,
                        path: field.path.clone(),
                        filter: field.filter,
                        group: field.group,
                        sum: field.sum,
                        count: field.count,
                        sort: field.sort,
                        show: field.show,
                        personal: is_personal,
                        hidden_from: hidden_from_roles,
                    });
                }
                let date_kind = decl.date.as_ref().and_then(|name| {
                    let found = fields.iter().find(|field| field.name == *name);
                    match found.map(|field| field.kind.clone()) {
                        Some(Kind::Date) => Some(Kind::Date),
                        Some(Kind::DateTime) => Some(Kind::DateTime),
                        Some(other) => {
                            wrong.push(format!(
                                "{at} applies a period to `{name}`, which is {}",
                                other.as_str()
                            ));
                            None
                        }
                        None => {
                            wrong.push(format!(
                                "{at} applies a period to `{name}`, which is not a declared field"
                            ));
                            None
                        }
                    }
                });
                if decl.date.is_none() {
                    wrong.push(format!(
                        "{at} declares no date field; a period has nothing to apply to"
                    ));
                }
                catalog.sources.insert(
                    decl.name.clone(),
                    Source {
                        name: decl.name.clone(),
                        module: module.clone(),
                        table: decl.table.clone(),
                        action: format!("{module}.read"),
                        date: decl.date.clone(),
                        date_kind,
                        fields,
                    },
                );
            }
        }
        if wrong.is_empty() {
            Ok(catalog)
        } else {
            Err(wrong)
        }
    }

    pub fn source(&self, name: &str) -> Option<&Source> {
        self.sources.get(name)
    }

    pub fn sources(&self) -> impl Iterator<Item = &Source> {
        self.sources.values()
    }

    pub fn len(&self) -> usize {
        self.sources.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }
}

/// Whether the schema's type is the kind a module declared. A date is a string
/// the schema makes look like `YYYY-MM-DD`; the catalog cannot read an ASSERT,
/// so it checks the storage type and leaves the value to the query.
fn bears(kind: Kind, ty: &str) -> bool {
    let inner = ty
        .strip_prefix("option<")
        .and_then(|rest| rest.strip_suffix('>'))
        .unwrap_or(ty);
    match kind {
        Kind::Text | Kind::Date | Kind::Enum => inner == "string",
        Kind::Number => matches!(inner, "int" | "float" | "decimal"),
        Kind::Money => inner == "decimal",
        Kind::DateTime => inner == "datetime",
        Kind::Bool => inner == "bool",
        Kind::Ref(table) => inner
            .strip_prefix("record<")
            .and_then(|rest| rest.strip_suffix('>'))
            .is_some_and(|found| found == table),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(text: &str) -> ModuleManifest {
        ModuleManifest::parse(text).expect("a manifest")
    }

    fn schema() -> &'static str {
        r#"
DEFINE TABLE OVERWRITE partner SCHEMAFULL;
DEFINE FIELD OVERWRITE code ON partner TYPE string;
DEFINE FIELD OVERWRITE name ON partner TYPE string;
DEFINE FIELD OVERWRITE tax_number ON partner TYPE option<string>;
DEFINE FIELD OVERWRITE city ON partner TYPE string;
DEFINE FIELD OVERWRITE kind ON partner TYPE string DEFAULT 'customer';
DEFINE FIELD OVERWRITE created_at ON partner TYPE datetime DEFAULT time::now();
"#
    }

    fn declared(extra: &str) -> ModuleManifest {
        manifest(&format!(
            r#"
key = "partners"
name = "Partners"
group = "master_data"
edition = "community"
schema_version = 1

[[personal]]
table = "partner"
fields = ["name", "tax_number"]

[[reportable]]
name = "partners"
table = "partner"
date = "created_at"

[[reportable.fields]]
name = "code"
kind = "text"
filter = true
sort = true
show = true

[[reportable.fields]]
name = "name"
kind = "text"
filter = true
group = true
sort = true
show = true

[[reportable.fields]]
name = "tax_number"
kind = "text"
filter = true
sort = true
show = true

[[reportable.fields]]
name = "city"
kind = "text"
filter = true
group = true
show = true

[[reportable.fields]]
name = "kind"
kind = "enum"
filter = true
group = true
show = true

[[reportable.fields]]
name = "created_at"
kind = "datetime"
filter = true
sort = true
{extra}
"#
        ))
    }

    #[test]
    fn a_source_is_read_and_personal_is_what_erasure_says() {
        let one = declared("show = true");
        let catalog = Catalog::read(&[SourceSchema {
            manifest: &one,
            schema: vec![schema()],
        }])
        .expect("the declarations hold");
        let source = catalog.source("partners").expect("a source");
        assert_eq!(source.table, "partner");
        assert_eq!(source.module, "partners");
        assert_eq!(source.date.as_deref(), Some("created_at"));
        assert!(source.field("name").expect("name").personal);
        assert!(!source.field("code").expect("code").personal);
        assert_eq!(source.field("tax_number").expect("tax").kind, Kind::Text);
    }

    #[test]
    fn an_unknown_table_or_field_is_refused_by_name() {
        let mut one = declared("show = true");
        one.reportable[0].table = "nobody".into();
        let wrong = Catalog::read(&[SourceSchema {
            manifest: &one,
            schema: vec![schema()],
        }])
        .expect_err("an unknown table");
        assert!(
            wrong.iter().any(|line| line.contains("nobody")),
            "{wrong:?}"
        );

        let mut one = declared("show = true");
        one.reportable[0]
            .fields
            .push(crate::manifest::ReportFieldDecl {
                name: "colour".into(),
                kind: "text".into(),
                path: None,
                filter: true,
                group: false,
                sum: false,
                count: false,
                sort: false,
                show: true,
            });
        let wrong = Catalog::read(&[SourceSchema {
            manifest: &one,
            schema: vec![schema()],
        }])
        .expect_err("an unknown field");
        assert!(
            wrong.iter().any(|line| line.contains("colour")),
            "{wrong:?}"
        );
    }

    /// A field read from another column of its own table is held to that
    /// column: it has to be there, to bear the kind, and it is as personal.
    #[test]
    fn a_field_read_from_another_column_is_that_column_s() {
        let read = |column: &str| {
            let mut one = declared("show = true");
            one.reportable[0].fields[3].path = Some(column.into());
            Catalog::read(&[SourceSchema {
                manifest: &one,
                schema: vec![schema()],
            }])
        };
        let mut one = declared("show = true");
        let name = one.reportable[0].fields[3].name.clone();
        let catalog = read("name").expect("a column of the table");
        let field = catalog
            .source("partners")
            .expect("a source")
            .field(&name)
            .expect("the field");
        assert_eq!(field.sql(), "name");
        assert!(field.personal, "as the column is");
        for column in ["colour", "na me"] {
            let wrong = read(column).expect_err("no such column");
            assert!(wrong.iter().any(|line| line.contains(column)), "{wrong:?}");
        }
        one.reportable[0].fields[3].path = Some("created_at".into());
        let wrong = Catalog::read(&[SourceSchema {
            manifest: &one,
            schema: vec![schema()],
        }])
        .expect_err("an instant is no text");
        assert!(wrong.iter().any(|line| line.contains(&name)), "{wrong:?}");
    }

    #[test]
    fn a_sum_of_words_and_a_kind_the_schema_does_not_bear_are_refused() {
        let mut one = declared("show = true");
        one.reportable[0].fields[0].sum = true;
        let wrong = Catalog::read(&[SourceSchema {
            manifest: &one,
            schema: vec![schema()],
        }])
        .expect_err("a sum of words");
        assert!(
            wrong.iter().any(|line| line.contains("summed")),
            "{wrong:?}"
        );

        let mut one = declared("show = true");
        one.reportable[0].fields[0].kind = "number".into();
        let wrong = Catalog::read(&[SourceSchema {
            manifest: &one,
            schema: vec![schema()],
        }])
        .expect_err("a wrong kind");
        assert!(
            wrong.iter().any(|line| line.contains("Number")),
            "{wrong:?}"
        );
    }
}
