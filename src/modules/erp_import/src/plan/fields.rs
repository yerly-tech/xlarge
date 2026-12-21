use std::collections::BTreeSet;

use xlarge_platform::error::{AppError, Result};

use super::{Row, Unmapped};

pub(super) fn flag_of(cell: &str) -> std::result::Result<Option<bool>, ()> {
    if cell.is_empty() {
        return Ok(None);
    }
    match fold(cell).as_str() {
        "yes" | "true" | "1" | "evet" | "x" => Ok(Some(true)),
        "no" | "false" | "0" | "hayir" | "yok" => Ok(Some(false)),
        _ => Err(()),
    }
}

pub(super) fn truthy(cell: &str) -> bool {
    matches!(fold(cell).as_str(), "yes" | "true" | "1" | "evet")
}

pub(crate) struct Headers {
    raw: Vec<String>,
    folded: Vec<String>,
}

impl Headers {
    pub(crate) fn new(headers: &[String]) -> Self {
        Self {
            folded: headers.iter().map(|header| fold(header)).collect(),
            raw: headers.to_vec(),
        }
    }

    pub(crate) fn find(&self, names: &[&str]) -> Option<usize> {
        self.folded
            .iter()
            .position(|header| names.contains(&header.as_str()))
    }

    pub(crate) fn require(&self, names: &[&str], field: &str) -> Result<usize> {
        self.find(names)
            .ok_or_else(|| AppError::new("erp_import.missing_header").on_field(field))
    }

    pub(crate) fn unmapped(&self, role: &str, file: &str, known: &[&str]) -> Vec<Unmapped> {
        let mut listed = Vec::new();
        let mut once = BTreeSet::new();
        for (header, raw) in self.folded.iter().zip(self.raw.iter()) {
            if known.contains(&header.as_str()) || !once.insert(header.clone()) {
                continue;
            }
            listed.push(Unmapped {
                role: role.to_string(),
                file: file.to_string(),
                header: raw.clone(),
            });
        }
        listed
    }
}

pub(crate) fn cell(row: &[String], index: impl Into<Option<usize>>) -> &str {
    index
        .into()
        .and_then(|index| row.get(index))
        .map(String::as_str)
        .unwrap_or("")
        .trim()
}

pub(crate) fn fold(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && *c != '_')
        .flat_map(|c| c.to_lowercase())
        .collect()
}

pub(crate) fn fold_letters(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

pub(crate) fn done(
    role: &str,
    file: &str,
    row: u32,
    external_id: &str,
    outcome: &str,
    why: Option<(&str, &str)>,
    detail: Option<String>,
) -> Row {
    Row {
        role: role.to_string(),
        file: file.to_string(),
        row,
        external_id: external_id.to_string(),
        outcome: outcome.to_string(),
        // An empty field means the code stands alone (a skip names no column).
        field: why.and_then(|(field, _)| (!field.is_empty()).then(|| field.to_string())),
        code: why.map(|(_, code)| code.to_string()),
        detail,
        open: None,
        rate: None,
    }
}

pub(super) fn blank(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}
