use super::*;

impl Plan {
    /// The answer, from the rows the database gave. The person's screen draws
    /// it; the model is told only its reference and its count.
    pub fn answer(&self, rows: Vec<Value>) -> Answer {
        let count = rows.len();
        let columns = self.shown_columns();
        let value = match self.view {
            View::Number => self.number(&rows, &columns),
            _ => None,
        };
        Answer {
            surface: "report",
            source: self.source.name.clone(),
            title: format!("report.title.{}", self.source.name),
            view: self.view,
            columns,
            rows,
            count,
            value,
            chips: self.chips(),
            input: self.input.clone(),
        }
    }

    fn shown_columns(&self) -> Vec<ShownColumn> {
        let mut columns = Vec::new();
        for field in &self.group {
            if columns
                .iter()
                .any(|column: &ShownColumn| column.field == field.name)
            {
                continue;
            }
            columns.push(ShownColumn {
                field: field.name.clone(),
                label: field_label(&self.source, field),
                numeric: false,
                kind: field.kind.as_str().to_string(),
                of: None,
            });
        }
        if !self.measures.is_empty() {
            for measure in &self.measures {
                let field = measure
                    .field
                    .as_ref()
                    .map(|field| field_label(&self.source, field));
                columns.push(ShownColumn {
                    field: measure.alias.clone(),
                    label: format!("report.measure.{}", measure.function.as_str()),
                    numeric: true,
                    kind: match (&measure.field, measure.function) {
                        (None, _) | (_, Fn::Count) => "number".into(),
                        (Some(field), _) => field.kind.as_str().to_string(),
                    },
                    of: field,
                });
            }
            return columns;
        }
        for field in &self.columns {
            if columns
                .iter()
                .any(|column: &ShownColumn| column.field == field.name)
            {
                continue;
            }
            columns.push(ShownColumn {
                field: field.name.clone(),
                label: field_label(&self.source, field),
                numeric: field.numeric(),
                kind: field.kind.as_str().to_string(),
                of: None,
            });
        }
        columns
    }

    fn number(&self, rows: &[Value], columns: &[ShownColumn]) -> Option<Value> {
        let row = rows.first()?;
        if let Some(measure) = self.measures.first() {
            return row.get(&measure.alias).cloned();
        }
        let field = self
            .columns
            .iter()
            .find(|field| field.numeric())
            .or_else(|| self.columns.first())?;
        let _ = columns;
        row.get(&field.name).cloned()
    }

    fn chips(&self) -> Vec<Chip> {
        let mut chips = Vec::new();
        for condition in &self.filters {
            chips.push(Chip {
                kind: "filter",
                field: Some(condition.field.name.clone()),
                label: field_label(&self.source, &condition.field),
                op: Some(condition.op.as_str().into()),
                value: (!condition.value.is_null()).then(|| condition.value.clone()),
                from: None,
                to: None,
                function: None,
                desc: None,
            });
        }
        if let Some(period) = &self.period {
            chips.push(Chip {
                kind: "period",
                field: self.source.date.clone(),
                label: "report.period".into(),
                op: None,
                value: None,
                from: Some(period.from.to_string()),
                to: Some(period.to.to_string()),
                function: None,
                desc: None,
            });
        }
        for field in &self.group {
            chips.push(Chip {
                kind: "group",
                field: Some(field.name.clone()),
                label: field_label(&self.source, field),
                op: None,
                value: None,
                from: None,
                to: None,
                function: None,
                desc: None,
            });
        }
        for measure in &self.measures {
            chips.push(Chip {
                kind: "measure",
                field: measure.field.as_ref().map(|field| field.name.clone()),
                label: measure
                    .field
                    .as_ref()
                    .map(|field| field_label(&self.source, field))
                    .unwrap_or_else(|| "report.measure.count".into()),
                op: None,
                value: None,
                from: None,
                to: None,
                function: Some(measure.function.as_str().into()),
                desc: None,
            });
        }
        if let Some((field, desc)) = &self.sort {
            let label = self
                .source
                .field(field)
                .map(|field| field_label(&self.source, field))
                .unwrap_or_else(|| field.clone());
            chips.push(Chip {
                kind: "sort",
                field: Some(field.clone()),
                label,
                op: None,
                value: None,
                from: None,
                to: None,
                function: None,
                desc: Some(*desc),
            });
        }
        chips
    }
}

fn field_label(source: &Source, field: &Field) -> String {
    format!("{}.field.{}", source.module, field.name)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    /// The surface the person's screen draws.
    pub surface: &'static str,
    pub source: String,
    /// A dictionary code for the title.
    pub title: String,
    pub view: View,
    pub columns: Vec<ShownColumn>,
    pub rows: Vec<Value>,
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    pub chips: Vec<Chip>,
    /// What a chip sends again: the report as it ran, with declared names.
    pub input: Value,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownColumn {
    pub field: String,
    /// A dictionary code.
    pub label: String,
    pub numeric: bool,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Chip {
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(rename = "fn", skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desc: Option<bool>,
}
