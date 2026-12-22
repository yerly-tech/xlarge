use std::collections::{BTreeMap, BTreeSet};

use crate::manifest::ModuleManifest;

use super::schema::{defined, plain};

/// What a personal field becomes when it is erased.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Becomes {
    /// A field that must hold text: `Erased #n`, the number of the erasure, so
    /// a list still has something to show and two erased rows are told apart.
    Label,
    /// An optional field: nothing.
    Nothing,
}

/// A field a retention period counts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Day {
    pub field: String,
    /// A `datetime` rather than a calendar day written as text.
    pub instant: bool,
}

/// A field of one table that links each row to a row of another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub field: String,
    /// The table it links to.
    pub table: String,
}

/// One table that holds a person, read against the schema.
#[derive(Debug, Clone)]
pub struct Personal {
    /// The module that declared it.
    pub module: String,
    pub table: String,
    /// Earliest applied schema that must contain this table.
    pub since_schema: u32,
    /// Each personal field, and what it becomes.
    pub fields: Vec<(String, Becomes)>,
    /// Whether the row carries an optimistic `version`, which an erasure moves
    /// by one like every other write.
    pub versioned: bool,
    /// The person these fields go with, when they are not a person of their
    /// own: a sample request's contact goes when its customer is erased.
    pub of: Option<Link>,
    pub kept_from: Option<Day>,
    /// The action that erases this table instead (an account, spec 014).
    pub erased_by: Option<String>,
    /// The years the law keeps these rows: erasing their person leaves them,
    /// and a request naming one waits for its years (`PersonalDecl`).
    pub legal_years: Option<i64>,
}

/// Rows that keep another table's person for as long as they are kept.
#[derive(Debug, Clone)]
pub struct Keeps {
    pub module: String,
    pub since_schema: u32,
    pub table: String,
    pub link: Link,
    pub day: Day,
}

/// Every personal declaration in a build, read against its schema.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub personal: Vec<Personal>,
    pub keeps: Vec<Keeps>,
}

/// One module as the catalog reads it: its manifest, and every schema text it
/// applies — its own tables and what it adds to other modules'.
pub struct Source<'a> {
    pub manifest: &'a ModuleManifest,
    pub schema: Vec<&'a str>,
}

fn first_version(declared: Option<u32>, at: &str, current: u32, wrong: &mut Vec<String>) -> u32 {
    let version = declared.unwrap_or(1);
    if !(1..=current).contains(&version) {
        wrong.push(format!(
            "{at} has since_schema {version} outside 1..={current}"
        ));
    }
    version
}

impl Catalog {
    /// Read every declaration of a build against its schema.
    ///
    /// Answers every way a declaration is wrong at once, so the build check
    /// that calls this says all of them in one run rather than one per run.
    pub fn read(sources: &[Source<'_>]) -> std::result::Result<Self, Vec<String>> {
        let mut owner: BTreeMap<String, String> = BTreeMap::new();
        let mut types: BTreeMap<(String, String), String> = BTreeMap::new();
        for source in sources {
            for text in &source.schema {
                let (tables, fields) = defined(text);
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
        let mut seen: BTreeSet<String> = BTreeSet::new();
        // Every name a declaration gives is written into a query body, so each
        // is a plain word before anything else is asked of it: small letters,
        // digits and underscores, as every table and field in this product is.
        // The schema is read with the same tokenizer that unquotes a name in
        // backticks, and a name that needed them would carry anything.
        for source in sources {
            let module = &source.manifest.key;
            let named = source
                .manifest
                .personal
                .iter()
                .flat_map(|decl| {
                    [Some(&decl.table), decl.of.as_ref(), decl.kept_from.as_ref()]
                        .into_iter()
                        .flatten()
                        .chain(decl.fields.iter())
                })
                .chain(
                    source
                        .manifest
                        .keeps
                        .iter()
                        .flat_map(|decl| [&decl.table, &decl.link, &decl.day]),
                );
            for name in named {
                if !plain(name) {
                    wrong.push(format!(
                        "{module}: `{name}` is not a plain name: small letters, digits and \
                         underscores"
                    ));
                }
            }
        }
        if !wrong.is_empty() {
            return Err(wrong);
        }
        for source in sources {
            let module = &source.manifest.key;
            for decl in &source.manifest.personal {
                let at = format!("{module}: [[personal]] {}", decl.table);
                let since_schema = first_version(
                    decl.since_schema,
                    &at,
                    source.manifest.schema_version,
                    &mut wrong,
                );
                if !seen.insert(decl.table.clone()) {
                    wrong.push(format!(
                        "{at} is declared twice; one table, one declaration"
                    ));
                    continue;
                }
                if owner.get(&decl.table) != Some(module) {
                    wrong.push(format!(
                        "{at} names a table {module} does not define; a module declares only \
                         its own tables"
                    ));
                    continue;
                }
                if decl.fields.is_empty() {
                    wrong.push(format!("{at} names no field"));
                }
                let mut fields = Vec::new();
                for field in &decl.fields {
                    match type_of(&decl.table, field).map(String::as_str) {
                        None => wrong.push(format!(
                            "{at} names `{field}`, which the schema does not define on it"
                        )),
                        Some("string") => fields.push((field.clone(), Becomes::Label)),
                        Some(ty) if ty.starts_with("option<") => {
                            fields.push((field.clone(), Becomes::Nothing))
                        }
                        Some(ty) if decl.erased_by.is_some() => {
                            // Erased by its own action, which knows what to
                            // put there; nothing here writes it.
                            let _ = ty;
                            fields.push((field.clone(), Becomes::Nothing))
                        }
                        Some(ty) => wrong.push(format!(
                            "{at} names `{field}` of type {ty}; a personal field is text or \
                             optional, so that erasing it leaves a row the schema accepts"
                        )),
                    }
                }
                let of = decl.of.as_ref().and_then(|field| {
                    match type_of(&decl.table, field).and_then(|ty| linked_table(ty)) {
                        Some(table) => Some(Link {
                            field: field.clone(),
                            table,
                        }),
                        None => {
                            wrong.push(format!(
                                "{at} says its fields go with `{field}`, which is not a link \
                                 to another table"
                            ));
                            None
                        }
                    }
                });
                let kept_from = decl.kept_from.as_ref().and_then(|field| {
                    let day = type_of(&decl.table, field).and_then(|ty| day(field, ty));
                    if day.is_none() {
                        wrong.push(format!(
                            "{at} counts its years from `{field}`, which is not a day or an \
                             instant on it"
                        ));
                    }
                    day
                });
                catalog.personal.push(Personal {
                    module: module.clone(),
                    table: decl.table.clone(),
                    since_schema,
                    fields,
                    versioned: type_of(&decl.table, "version").is_some(),
                    of,
                    kept_from,
                    erased_by: decl.erased_by.clone(),
                    legal_years: decl.legal_years,
                });
                if decl
                    .legal_years
                    .is_some_and(|years| !(1..=50).contains(&years))
                {
                    wrong.push(format!(
                        "{at} is kept by law for {:?} years; one to fifty",
                        decl.legal_years
                    ));
                }
            }
            for decl in &source.manifest.keeps {
                let at = format!("{module}: [[keeps]] {}", decl.table);
                let since_schema = first_version(
                    decl.since_schema,
                    &at,
                    source.manifest.schema_version,
                    &mut wrong,
                );
                if owner.get(&decl.table) != Some(module) {
                    wrong.push(format!(
                        "{at} names a table {module} does not define; a module declares only \
                         its own tables"
                    ));
                    continue;
                }
                let link = type_of(&decl.table, &decl.link)
                    .and_then(|ty| linked_table(ty))
                    .map(|table| Link {
                        field: decl.link.clone(),
                        table,
                    });
                let day = type_of(&decl.table, &decl.day).and_then(|ty| day(&decl.day, ty));
                match (link, day) {
                    (Some(link), Some(day)) => catalog.keeps.push(Keeps {
                        since_schema,
                        module: module.clone(),
                        table: decl.table.clone(),
                        link,
                        day,
                    }),
                    (None, _) => wrong.push(format!(
                        "{at} keeps whoever `{}` names, which is not a link to another table",
                        decl.link
                    )),
                    (_, None) => wrong.push(format!(
                        "{at} counts from `{}`, which is not a day or an instant on it",
                        decl.day
                    )),
                }
            }
        }

        // What a link points at has to be a person erasure knows, or the
        // fields that go with it would never go.
        for personal in &catalog.personal {
            if let Some(of) = &personal.of
                && !catalog.erasable().any(|other| other.table == of.table)
            {
                wrong.push(format!(
                    "{}: [[personal]] {} goes with `{}`, which links to {}, and no module \
                     declares {} a person erasure can erase",
                    personal.module, personal.table, of.field, of.table, of.table
                ));
            }
        }
        for keeps in &catalog.keeps {
            if !catalog
                .erasable()
                .any(|other| other.table == keeps.link.table && other.kept_from.is_some())
            {
                wrong.push(format!(
                    "{}: [[keeps]] {} keeps {}, which no module declares with a day its years \
                     count from",
                    keeps.module, keeps.table, keeps.link.table
                ));
            }
        }

        if wrong.is_empty() {
            Ok(catalog)
        } else {
            Err(wrong)
        }
    }

    /// The tables a request may name: declared, and not erased another way.
    pub fn erasable(&self) -> impl Iterator<Item = &Personal> {
        self.personal.iter().filter(|p| p.erased_by.is_none())
    }

    /// One table's declaration.
    pub fn table(&self, table: &str) -> Option<&Personal> {
        self.personal.iter().find(|p| p.table == table)
    }

    /// The tables whose fields go with a row of this one.
    pub fn going_with<'a>(&'a self, table: &'a str) -> impl Iterator<Item = &'a Personal> {
        self.personal
            .iter()
            .filter(move |p| p.of.as_ref().is_some_and(|of| of.table == table))
    }
}
/// The table a link's type points at: `record<partner>`, optional or not.
fn linked_table(ty: &str) -> Option<String> {
    let inner = ty
        .strip_prefix("option<")
        .and_then(|rest| rest.strip_suffix('>'))
        .unwrap_or(ty);
    inner
        .strip_prefix("record<")
        .and_then(|rest| rest.strip_suffix('>'))
        .filter(|table| !table.is_empty() && !table.contains(['|', '<']))
        .map(str::to_string)
}

/// A field a retention period can count from: a day written as text, or an
/// instant.
fn day(field: &str, ty: &str) -> Option<Day> {
    let inner = ty
        .strip_prefix("option<")
        .and_then(|rest| rest.strip_suffix('>'))
        .unwrap_or(ty);
    match inner {
        "string" => Some(Day {
            field: field.to_string(),
            instant: false,
        }),
        "datetime" => Some(Day {
            field: field.to_string(),
            instant: true,
        }),
        _ => None,
    }
}
impl Catalog {
    /// The fields an erasure of one table clears, for the log: its own, and
    /// `<table>.<field>` for each table whose fields go with it.
    pub fn fields_erased(&self, personal: &Personal) -> Vec<String> {
        let mut fields: Vec<String> = personal.fields.iter().map(|(f, _)| f.clone()).collect();
        for with in self.going_with(&personal.table) {
            fields.extend(
                with.fields
                    .iter()
                    .map(|(f, _)| format!("{}.{f}", with.table)),
            );
        }
        fields
    }
}
