//! How a screen is laid out as a file: its parts, its period, its columns.

use super::*;

/// A screen as a file, for a context already opened: a person's own, or the
/// workspace's when a signed link or a mail asks.
pub(super) async fn exported_as(
    api: &Api,
    ctx: Ctx,
    surface: &str,
    asked: ExportQuery,
    draft: Option<serde_json::Value>,
) -> Result<Response, ApiError> {
    use xlarge_platform::report::{Shape, Table};

    let portal = ctx.principal().portal.is_some();
    if portal && !asked.extra.is_empty() {
        return Err(AppError::new("action.bad_input").into());
    }
    let api = api.clone();
    let surface = surface.to_string();
    let shape: Shape = asked.shape.as_deref().unwrap_or("csv").parse()?;
    // A4 unless the download names the till's roll (spec 088). A spreadsheet
    // keeps the field and ignores it.
    let paper = match asked
        .paper
        .as_deref()
        .map(str::trim)
        .filter(|paper| !paper.is_empty())
    {
        None => xlarge_platform::report::Paper::A4,
        Some(raw) => raw.parse()?,
    };
    let language = asked.language.as_deref().unwrap_or("en");
    let words = product().dictionary(language)?;
    let say = |code: &str| -> String {
        words
            .get(code)
            .and_then(|value| value.as_str())
            .unwrap_or(code)
            .to_string()
    };

    let text = product().surface(&surface)?;
    let def = SurfaceDef::parse(text).map_err(|err| {
        tracing::error!(surface = %surface, error = %err, "surface definition is invalid");
        AppError::internal("surface.invalid")
    })?;
    // The same screen a person sees, fills included: what a module put in its
    // slots is on the printed page too (ADR 0025).
    let def = product().filled(def, Some(&ctx))?;
    let mut marks = marks_of(&def, say);
    // A module's mark is worked out for this sample. The screen shows it
    // through a fill; a printed page does not run that read (spec 097).
    if shape == Shape::Pdf
        && let Some(about) = asked
            .about
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
    {
        marks.extend(product().report_marks(&ctx, about, language).await?);
    }
    let query = def
        .query
        .as_ref()
        .ok_or_else(|| AppError::new("report.nothing_to_export").with("surface", &surface))?;

    let columns = columns_of(&def, say);
    // A file a person uploaded or a document the action wrote is handed over
    // as it is, and needs no columns: a request answered with a file is a
    // screen with no table (spec 038).
    if columns.is_empty() && !matches!(shape, Shape::File | Shape::Xml) {
        return Err(AppError::new("report.nothing_to_export")
            .with("surface", &surface)
            .into());
    }

    // Every page, not the first one. A file that stops at the first two hundred
    // rows is worse than no file, because nobody notices.
    // What the screen is about, under the name it says it reads — the same
    // rename the screen itself does, so a report printed and a report on the
    // display are the same question asked twice.
    let mut subject = serde_json::Map::new();
    if let Some(field) = &def.about {
        match asked.about.as_deref() {
            Some(about) => {
                subject.insert(field.clone(), serde_json::Value::String(about.to_string()));
            }
            // A draft about nothing in particular is the action's to draw.
            None if draft.is_some() => {}
            None => {
                return Err(AppError::new("surface.needs_a_subject")
                    .with("surface", &surface)
                    .on_field(field)
                    .into());
            }
        }
    }
    // A screen read for a period is taken away for the period the person was
    // looking at, worked out the same way (spec 038).
    if let Some(opens_on) = &def.period {
        let asked_for = serde_json::json!({
            "period": asked.period, "from": asked.from, "to": asked.to,
        });
        subject.insert("period".into(), period_asked(&asked_for, opens_on, &ctx)?);
    }
    if let Some(draft) = &draft {
        subject.insert("draft".into(), draft.clone());
    }
    // A draft is drawn in the reader's words; a document the workspace keeps
    // words or a layout of its own for, in the language it is printed in
    // (spec 133).
    if draft.is_some() || query.language {
        subject.insert(
            "language".into(),
            serde_json::Value::String(language.to_string()),
        );
    }

    let mut rows = Vec::new();
    let mut cursor: Option<String> = None;
    // What a document says about itself above and under its lines, from the
    // first page of the answer: a quote's number and customer, what it comes
    // to (spec 013). A list has none.
    let mut printed: Option<serde_json::Value> = None;
    // The first page whole, for a screen of several tables each reading a
    // part of it (spec 038).
    let mut first: Option<serde_json::Value> = None;
    // And when even every page is more than one file may hold, the file says
    // so rather than ending quietly on a page boundary. The same sentence
    // applies at fifty thousand rows as at two hundred: nobody notices.
    let mut cut_short = false;
    loop {
        let mut input = serde_json::json!({ "limit": 200 });
        for (name, value) in &subject {
            input[name] = value.clone();
        }
        if let Some(cursor) = &cursor {
            input["cursor"] = serde_json::Value::String(cursor.clone());
        }
        let page = api.registry.call(&ctx, &query.action, input).await?;
        if printed.is_none() {
            printed = page.get("printed").cloned();
        }
        if first.is_none() {
            first = Some(page.clone());
        }
        if let Some(found) = page.get("rows").and_then(|rows| rows.as_array()) {
            rows.extend(found.iter().cloned());
        }
        match page.get("nextCursor").and_then(|value| value.as_str()) {
            Some(next) if rows.len() < api.limits.most_rows => cursor = Some(next.to_string()),
            Some(_) => {
                tracing::warn!(
                    surface = %surface,
                    most = api.limits.most_rows,
                    actor = ctx.principal().user,
                    "an export stopped at the ceiling; the file says so and is not the whole list"
                );
                cut_short = true;
                break;
            }
            None => break,
        }
    }

    // A file that carries a field a read policy guards is one read of it in
    // the chain (spec 023), however many pages it took — and only when its
    // columns showed the field to somebody allowed to see it.
    if api.registry.has_policies(&query.action) {
        let shown: Vec<serde_json::Value> = rows
            .iter()
            .map(|row| {
                serde_json::Value::Object(
                    columns
                        .iter()
                        .filter_map(|column| {
                            row.get(&column.field)
                                .map(|value| (column.field.clone(), value.clone()))
                        })
                        .collect(),
                )
            })
            .collect();
        api.registry
            .record_export(&ctx, &query.action, &serde_json::Value::Array(shown))
            .await;
    }

    if let Some(code) = printed.as_ref().and_then(|p| p["unavailable"].as_str()) {
        return Err(AppError::not_found(code).into());
    }

    // An issued report (spec 156): the PDF that left is the file handed over.
    // A portal can only take the issued document. It has no draft to draw.
    let issued = printed
        .as_ref()
        .and_then(|printed| printed.get("issuedFile"))
        .and_then(|id| id.as_str())
        .filter(|id| !id.is_empty());
    let final_pdf = shape == Shape::Pdf && draft.is_none();
    if portal && issued.is_some() && !final_pdf {
        return Err(AppError::new("report.nothing_to_export")
            .with("surface", &surface)
            .into());
    }
    if final_pdf && let Some(id) = issued {
        let (row, bytes) = xlarge_platform::files::read(ctx.handle(), ctx.files(), id)
            .await
            .map_err(|err| {
                if portal && err.code == "files.not_found" {
                    AppError::not_found("files.not_found").with("id", id)
                } else {
                    err
                }
            })?;
        // The portal's authority is the action's checked lookup. Record this
        // one read without granting the session general files.read access.
        if portal {
            xlarge_platform::audit::write(
                ctx.handle(),
                xlarge_platform::audit::Record {
                    tenant: ctx.tenant().as_str(),
                    principal: ctx.principal(),
                    action: "files.get",
                    input: Some(serde_json::json!({"id": id})),
                    before: None,
                    after: Some(serde_json::json!({"read": true, "records": 1})),
                    subject: Some(xlarge_platform::audit::Subject {
                        kind: "attachment".into(),
                        id: id.into(),
                    }),
                },
            )
            .await?;
        }
        let name = printed
            .as_ref()
            .and_then(|p| p["issuedFilename"].as_str())
            .unwrap_or(&row.name);
        return Ok((
            [
                (axum::http::header::CONTENT_TYPE, row.content_type),
                (axum::http::header::CONTENT_DISPOSITION, disposition(name)),
                (
                    axum::http::header::X_CONTENT_TYPE_OPTIONS,
                    "nosniff".to_string(),
                ),
            ],
            bytes,
        )
            .into_response());
    }

    // A column whose values are dictionary codes is printed in the reader's
    // words, the way the screen shows it. The screen translated them and the
    // file did not: a Turkish report printed its verdict as `in_spec`, a code
    // nobody reading it had ever been shown.
    for (field, prefix) in coded_columns(&def) {
        for row in &mut rows {
            let code = row.get(&field).and_then(|value| value.as_str());
            if let Some(code) = code.map(str::to_string) {
                row[field.as_str()] = serde_json::Value::String(say(&format!("{prefix}{code}")));
            }
        }
    }

    // An owner's own takeout (spec 082): the action that named it is the one
    // that says who may have it; the platform keeps it outside the workspace's
    // files, and it is handed over as it is read.
    if shape == Shape::File
        && let Some(id) = printed
            .as_ref()
            .and_then(|printed| printed.get("takeout"))
            .and_then(|id| id.as_str())
    {
        return takeout_download(&ctx, id).await;
    }

    // A file a person uploaded (spec 021): the attachment the action names,
    // read as the download route reads one — asked of `files.get`, so who may
    // read it is the product's answer — and always handed over as a download.
    if shape == Shape::File {
        let id = printed
            .as_ref()
            .and_then(|printed| printed.get("file"))
            .and_then(|file| file.as_str())
            .ok_or_else(|| AppError::new("report.nothing_to_export").with("surface", &surface))?
            .to_string();
        api.registry
            .call(&ctx, "files.get", serde_json::json!({ "id": id }))
            .await?;
        let (row, bytes) = xlarge_platform::files::read(ctx.handle(), ctx.files(), &id).await?;
        return Ok((
            [
                (axum::http::header::CONTENT_TYPE, row.content_type),
                (
                    axum::http::header::CONTENT_DISPOSITION,
                    disposition(&row.name),
                ),
                (
                    axum::http::header::X_CONTENT_TYPE_OPTIONS,
                    "nosniff".to_string(),
                ),
            ],
            bytes,
        )
            .into_response());
    }

    // A document the action wrote itself (spec 020): handed over as it is,
    // under the name it gave, with nothing drawn around it.
    if shape == Shape::Xml {
        let document = printed
            .as_ref()
            .and_then(|printed| printed.get("xml"))
            .and_then(|xml| xml.as_str())
            .ok_or_else(|| AppError::new("report.nothing_to_export").with("surface", &surface))?
            .to_string();
        let filename = printed
            .as_ref()
            .and_then(|printed| printed.get("filename"))
            .and_then(|name| name.as_str())
            .filter(|name| {
                name.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
            })
            .map_or_else(
                || format!("{}.xml", surface.replace('.', "-")),
                str::to_string,
            );
        return Ok((
            [
                (
                    axum::http::header::CONTENT_TYPE,
                    shape.content_type().to_string(),
                ),
                (
                    axum::http::header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{filename}\""),
                ),
                (
                    axum::http::header::X_CONTENT_TYPE_OPTIONS,
                    "nosniff".to_string(),
                ),
            ],
            document.into_bytes(),
        )
            .into_response());
    }

    // Whose paper it is (spec 010): a report a customer downloads from the
    // portal named no laboratory unless a logo had been set. A workspace whose
    // name cannot be read now still prints; it prints without the name.
    let workspace = xlarge_platform::tenant::get_by_handle(&ctx)
        .await
        .ok()
        .map(|tenant| tenant.name);
    let printed_by = if ctx.principal().kind == "system" {
        ""
    } else {
        ctx.principal().email.as_str()
    };
    let stamp = footer(
        workspace.as_deref(),
        &say(&def.title),
        printed_by,
        &xlarge_platform::clock::stamp(ctx.now(), ctx.timezone()),
    );

    // A screen of several tables, each reading a part of its answer — the
    // laboratory's performance (spec 038): a spreadsheet takes a sheet for
    // each, and a comma-separated file or a printed page the one asked for
    // by `table`, or the first.
    let parts = parts_of(&def, query.key(), say);
    if !parts.is_empty() {
        let answer = first.unwrap_or_default();
        let mut sheets: Vec<Table> = parts
            .into_iter()
            .filter(|part| {
                shape == Shape::Xlsx || asked.table.as_deref().is_none_or(|id| id == part.id)
            })
            .map(|part| {
                let mut rows: Vec<serde_json::Value> = answer
                    .pointer(&part.pointer)
                    .and_then(|rows| rows.as_array())
                    .cloned()
                    .unwrap_or_default();
                for (field, prefix) in &part.coded {
                    for row in &mut rows {
                        if let Some(code) =
                            row.get(field).and_then(|v| v.as_str()).map(str::to_string)
                        {
                            row[field.as_str()] =
                                serde_json::Value::String(say(&format!("{prefix}{code}")));
                        }
                    }
                }
                Table::new(part.title, part.columns, rows)
                    .with_footer(stamp.clone())
                    .with_paper(paper)
            })
            .collect();
        if sheets.is_empty() {
            return Err(AppError::new("report.no_such_table")
                .with("table", asked.table.as_deref().unwrap_or_default())
                .on_field("table")
                .into());
        }
        let bytes = if shape == Shape::Xlsx {
            xlarge_platform::report::workbook_off_worker(sheets).await?
        } else {
            let mut one = sheets.remove(0);
            if shape == Shape::Pdf {
                one = one
                    .with_logo(
                        xlarge_platform::branding::logo_bytes(ctx.handle(), ctx.files()).await,
                    )
                    .with_marks(marks)
                    .with_extra_pdfs(extra_pdfs(&ctx, &printed).await?);
            }
            xlarge_platform::report::render_off_worker(one, shape).await?
        };
        return Ok(a_file(bytes, shape, &surface));
    }

    let mut table = Table::new(say(&def.title), columns, rows)
        .with_paper(paper)
        .with_footer(footer(
            workspace.as_deref(),
            &say(&def.title),
            printed_by,
            // When, where the workspace is, with the zone named.
            &xlarge_platform::clock::stamp(ctx.now(), ctx.timezone()),
        ));
    if cut_short {
        let held = table.rows.len();
        table = table.cut_short_at(held);
    }
    // Its labels are dictionary codes, printed in the reader's words; its
    // values are what the action wrote.
    let lines = |key: &str| -> Vec<xlarge_platform::report::Line> {
        printed
            .as_ref()
            .and_then(|printed| printed.get(key))
            .and_then(|lines| lines.as_array())
            .map(|lines| {
                lines
                    .iter()
                    .filter_map(|line| {
                        Some(xlarge_platform::report::Line {
                            label: say(line.get("label")?.as_str()?),
                            value: line.get("value")?.as_str()?.to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    table = table
        .with_heading(lines("heading"))
        .with_closing(lines("closing"));
    // The workspace's own paper. Only the printed page carries it: a
    // spreadsheet is a thing somebody sorts, not a thing they send.
    if shape == Shape::Pdf {
        table = table
            .with_logo(xlarge_platform::branding::logo_bytes(ctx.handle(), ctx.files()).await)
            .with_marks(marks)
            .with_extra_pdfs(extra_pdfs(&ctx, &printed).await?);
        // A document that arranges its own page (spec 038): which of the
        // screen's columns it prints, in what order, and its parts in theirs.
        // A spreadsheet keeps every column: it is the data, not the page.
        if let Some(printed) = &printed {
            table = laid_out_as(table, printed, say);
        }
    }
    let bytes = xlarge_platform::report::render_off_worker(table, shape).await?;
    Ok(a_file(bytes, shape, &surface))
}

/// A file the export drew, handed over as a download named after its screen.
fn a_file(bytes: Vec<u8>, shape: xlarge_platform::report::Shape, surface: &str) -> Response {
    let filename = format!("{}.{}", surface.replace('.', "-"), shape.extension());
    (
        [
            (
                axum::http::header::CONTENT_TYPE,
                shape.content_type().to_string(),
            ),
            (
                axum::http::header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
            (
                axum::http::header::X_CONTENT_TYPE_OPTIONS,
                "nosniff".to_string(),
            ),
        ],
        bytes,
    )
        .into_response()
}

/// One table of a screen of several (spec 038), as a file takes it: the
/// component's id, where in the answer its rows are (a JSON pointer), what
/// it is called — its card's title — its columns, and the columns whose
/// values are dictionary codes.
pub struct Part {
    pub id: String,
    pub pointer: String,
    pub title: String,
    pub columns: Vec<xlarge_platform::report::Column>,
    pub coded: Vec<(String, String)>,
}

/// The tables of a screen that read a part of its query's answer —
/// `rows = "/performance/analysts"` under a query keyed `performance` —
/// rather than the answer's rows. A screen with none is a list, taken away
/// as one table.
pub fn parts_of(def: &SurfaceDef, key: &str, say: impl Fn(&str) -> String) -> Vec<Part> {
    def.components
        .iter()
        .filter(|component| component.component_type == "Table")
        .filter_map(|component| {
            let rows = component.properties.get("rows")?.as_str()?;
            let inside = rows
                .strip_prefix('/')?
                .strip_prefix(key)?
                .strip_prefix('/')?;
            let title = component
                .properties
                .get("title")
                .or_else(|| {
                    let parent = component.parent.as_deref()?;
                    def.components
                        .iter()
                        .find(|other| other.id == parent)?
                        .properties
                        .get("title")
                })
                .and_then(|title| title.as_str())
                .unwrap_or(&def.title);
            let alone = SurfaceDef {
                components: vec![component.clone()],
                ..def.clone()
            };
            Some(Part {
                id: component.id.clone(),
                pointer: format!("/{inside}"),
                title: say(title),
                columns: columns_of(&alone, &say),
                coded: coded_columns(&alone),
            })
        })
        .collect()
}

/// The period a screen read for one was asked for (spec 038): the preset it
/// was opened with — `period`, and `from` and `to` for two chosen days — or
/// the one it opens on, worked out on the workspace's own today.
pub fn period_asked(
    asked: &serde_json::Value,
    opens_on: &str,
    ctx: &Ctx,
) -> Result<serde_json::Value, AppError> {
    let said = |key: &str| {
        asked
            .get(key)
            .and_then(|value| value.as_str())
            .filter(|value| !value.trim().is_empty())
    };
    let period = xlarge_platform::clock::Period::asked(
        said("period").unwrap_or(opens_on),
        said("from"),
        said("to"),
        ctx.today().date,
    )?;
    serde_json::to_value(period).map_err(|_| AppError::internal("surface.bad_period"))
}

/// The columns of a screen, as a file understands them.
///
/// The screen's own, so a file and a screen cannot disagree about what a person
/// is looking at — and that includes what kind of value each one holds. The
/// declaration used to be dropped here, so every quantity and every amount left
/// as text: left aligned on the printed page, "number stored as text" in a
/// spreadsheet, and no use to anybody's `SUM`.
pub fn columns_of(
    def: &SurfaceDef,
    say: impl Fn(&str) -> String,
) -> Vec<xlarge_platform::report::Column> {
    use xlarge_platform::report::Column;

    def.components
        .iter()
        .filter(|component| component.component_type == "Table")
        .filter_map(|component| component.properties.get("columns"))
        .filter_map(|value| value.as_array())
        .flatten()
        .filter_map(|column| {
            let column = column.as_table()?;
            let field = column.get("field")?.as_str()?;
            let label = column
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or(field);
            let made = Column::new(field, say(label));
            Some(match column.get("format").and_then(|v| v.as_str()) {
                Some(
                    xlarge_catalog::format::NUMBER
                    | xlarge_catalog::format::DECIMAL
                    | xlarge_catalog::format::MONEY,
                ) => made.numeric(),
                _ => made,
            })
        })
        .collect()
}

/// The columns of a screen whose values are dictionary codes, and the prefix
/// that makes each one a code: `enum_prefix`, which the renderer reads too.
/// An empty prefix is a column whose values are whole codes already.
pub fn coded_columns(def: &SurfaceDef) -> Vec<(String, String)> {
    def.components
        .iter()
        .filter(|component| component.component_type == "Table")
        .filter_map(|component| component.properties.get("columns"))
        .filter_map(|value| value.as_array())
        .flatten()
        .filter_map(|column| {
            let column = column.as_table()?;
            let field = column.get("field")?.as_str()?;
            let prefix = column.get("enum_prefix")?.as_str()?;
            Some((field.to_string(), prefix.to_string()))
        })
        .collect()
}

/// PDF files a document asked to append, in order (`printed.extraPages`).
/// Empty, and the page is unchanged. Read here, once, so the typesetter is
/// handed bytes and does not go back to the file store.
async fn extra_pdfs(
    ctx: &Ctx,
    printed: &Option<serde_json::Value>,
) -> Result<Vec<Vec<u8>>, AppError> {
    let Some(ids) = printed
        .as_ref()
        .and_then(|printed| printed.get("extraPages"))
        .and_then(|ids| ids.as_array())
    else {
        return Ok(Vec::new());
    };
    let mut files = Vec::new();
    for id in ids.iter().filter_map(|id| id.as_str()) {
        let id = id.trim();
        if id.is_empty() {
            continue;
        }
        let (_, bytes) = xlarge_platform::files::read(ctx.handle(), ctx.files(), id).await?;
        files.push(bytes);
    }
    Ok(files)
}

/// A printed page as the document arranges it (spec 038): its answer's
/// `printed.columns` — the screen's columns it prints, in order — its
/// `printed.blocks`, the page's parts in theirs, and `printed.watermark`, a
/// word across a page that is not the document itself. Labels and words
/// arrive as dictionary codes and leave in the reader's words; what a person
/// typed leaves as typed.
pub fn laid_out_as(
    mut table: xlarge_platform::report::Table,
    printed: &serde_json::Value,
    say: impl Fn(&str) -> String,
) -> xlarge_platform::report::Table {
    use xlarge_platform::report::{Block, Line};

    if let Some(fields) = printed.get("columns").and_then(|fields| fields.as_array()) {
        let mut kept = Vec::new();
        for field in fields.iter().filter_map(|field| field.as_str()) {
            if let Some(at) = table
                .columns
                .iter()
                .position(|column| column.field == field)
            {
                kept.push(table.columns.remove(at));
            }
        }
        // A list that named none of the screen's columns is not a page
        // with no table: it is a list somebody wrote wrong.
        if !kept.is_empty() {
            table.columns = kept;
        }
    }
    // Headings the report already wrote in more than one language (spec 156).
    // A code is still said in the language asked for; words already composed
    // are not a code, so they stay.
    if let Some(headings) = printed.get("headings").and_then(|value| value.as_object()) {
        for column in &mut table.columns {
            if let Some(heading) = headings.get(&column.field).and_then(|value| value.as_str()) {
                column.label = say(heading);
            }
        }
    }
    let lines = |part: &serde_json::Value| -> Vec<Line> {
        part.get("lines")
            .and_then(|lines| lines.as_array())
            .map(|lines| {
                lines
                    .iter()
                    .filter_map(|line| {
                        Some(Line {
                            label: say(line.get("label")?.as_str()?),
                            value: line.get("value")?.as_str()?.to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let parts: Vec<Block> = printed
        .get("blocks")
        .and_then(|blocks| blocks.as_array())
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|part| {
                    let kind = part.get("kind")?.as_str()?;
                    let said = |key: &str| part.get(key).and_then(|word| word.as_str());
                    Some(match kind {
                        "lines" => Block::Lines { lines: lines(part) },
                        "table" => Block::Table,
                        "totals" => Block::Totals { lines: lines(part) },
                        "signatures" => Block::Signatures { lines: lines(part) },
                        "text" => Block::Text {
                            label: said("label").map(&say),
                            text: said("code")
                                .map(&say)
                                .or_else(|| said("text").map(str::to_string))?,
                        },
                        other => {
                            tracing::warn!(kind = other, "a printed part of a kind no page draws");
                            return None;
                        }
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut table = table.with_blocks(parts).with_watermark(
        printed
            .get("watermark")
            .and_then(|word| word.as_str())
            .map(&say),
    );
    if let Some(title) = printed.get("title").and_then(|word| word.as_str()) {
        table.title = say(title);
    }
    // The EPC text the invoice wrote, drawn as a QR. Absent, and the page
    // has no code. The label is a dictionary code, said in the reader's words.
    if let Some(payload) = printed
        .get("qr")
        .and_then(|value| value.as_str())
        .filter(|payload| !payload.is_empty())
    {
        let label = printed
            .get("qrLabel")
            .and_then(|value| value.as_str())
            .map(&say);
        table = table.with_qr(payload, label);
    }
    table
}
