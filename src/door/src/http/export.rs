//! A screen as a file: export, shared links, mailed and scheduled reports.

use super::*;

/// What a screen's slots say, as a printed page says it: every `Text` that
/// hangs, however deep, from a component that names a slot, in the reader's
/// language (ADR 0025).
pub fn marks_of(def: &SurfaceDef, say: impl Fn(&str) -> String) -> Vec<String> {
    let slots: Vec<&str> = def
        .components
        .iter()
        .filter(|component| component.properties.contains_key("slot"))
        .map(|component| component.id.as_str())
        .collect();
    let under_a_slot = |component: &xlarge_catalog::ComponentDef| {
        let mut parent = component.parent.as_deref();
        for _ in 0..def.components.len() {
            let Some(id) = parent else { return false };
            if slots.contains(&id) {
                return true;
            }
            parent = def
                .components
                .iter()
                .find(|candidate| candidate.id == id)
                .and_then(|found| found.parent.as_deref());
        }
        false
    };
    def.components
        .iter()
        .filter(|component| component.component_type == "Text" && under_a_slot(component))
        .filter_map(|component| {
            component
                .properties
                .get("code")
                .and_then(|code| code.as_str())
        })
        .map(say)
        .collect()
}

/// A screen, taken away as a file.
///
/// The same screen a person is looking at, the same action behind it, the same
/// permission in front of it. What changes is only the shape it arrives in, so
/// there is no export-shaped copy of a list to drift from the list itself. The
/// previous system wrote its exports four times, each with its own idea of
/// which columns mattered.
pub async fn export(
    State(api): State<Api>,
    headers: HeaderMap,
    Path(surface): Path<String>,
    axum::extract::Query(asked): axum::extract::Query<ExportQuery>,
) -> Result<Response, ApiError> {
    exported(&api, &headers, &surface, asked, None).await
}

/// A screen taken away as a file, drawn from what a person has not saved yet
/// (spec 038): a layout's live preview. The same route, the same action, the
/// same permission; the body carries what a query string cannot hold, and the
/// action is handed it as its `draft`, with the reader's language, so that an
/// example it makes up is in their words. A draft may be drawn about nothing
/// in particular, so a screen about one record does not insist on one — the
/// action decides what a draft about nothing shows.
pub async fn export_a_draft(
    State(api): State<Api>,
    headers: HeaderMap,
    Path(surface): Path<String>,
    body: std::result::Result<Json<DraftExport>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, ApiError> {
    let asked = match body {
        Ok(Json(asked)) => asked,
        Err(rejection) => {
            tracing::debug!(reason = %rejection.body_text(), "a draft to draw was not one");
            return Err(AppError::new("action.bad_input").into());
        }
    };
    if !asked.draft.is_object() {
        return Err(AppError::new("action.bad_input").on_field("draft").into());
    }
    let query = ExportQuery {
        shape: asked.shape,
        language: asked.language,
        about: asked.about,
        period: None,
        from: None,
        to: None,
        table: None,
        paper: None,
        extra: Default::default(),
    };
    exported(&api, &headers, &surface, query, Some(asked.draft)).await
}

/// An owner's takeout handed over (spec 082): counted, written in the
/// workspace's chain before a byte leaves, and sent as the store reads it, so
/// a workspace of any size passes through a server that never holds it whole.
/// One that is gone or past its seven days is refused.
pub(super) async fn takeout_download(ctx: &Ctx, id: &str) -> Result<Response, ApiError> {
    use xlarge_platform::takeout;
    let tenant = ctx.tenant().as_str();
    let platform = ctx.platform().await?;
    let found = takeout::opened(&platform, tenant, id, ctx.now()).await?;
    let (size, bytes) = ctx.files().stream(&takeout::key_of(tenant, id)).await?;
    xlarge_platform::audit::write(
        ctx.handle(),
        xlarge_platform::audit::Record {
            tenant,
            action: "takeout.downloaded",
            principal: ctx.principal(),
            input: Some(serde_json::json!({ "id": id })),
            before: None,
            after: Some(serde_json::json!({ "day": found.day, "bytes": size })),
            subject: None,
        },
    )
    .await?;
    let name = format!("{tenant}-{}.xlarge", found.day);
    Ok((
        [
            (
                axum::http::header::CONTENT_TYPE,
                "application/octet-stream".to_string(),
            ),
            (axum::http::header::CONTENT_DISPOSITION, disposition(&name)),
            (axum::http::header::CONTENT_LENGTH, size.to_string()),
            (
                axum::http::header::X_CONTENT_TYPE_OPTIONS,
                "nosniff".to_string(),
            ),
            (axum::http::header::CACHE_CONTROL, "no-store".to_string()),
        ],
        axum::body::Body::from_stream(bytes),
    )
        .into_response())
}

/// Both ways a screen leaves as a file: as it is, and as a draft of it.
async fn exported(
    api: &Api,
    headers: &HeaderMap,
    surface: &str,
    asked: ExportQuery,
    draft: Option<serde_json::Value>,
) -> Result<Response, ApiError> {
    let ctx = context_of(api, headers).await?;
    exported_as(api, ctx, surface, asked, draft).await
}

/// A screen's file opened by a link this server signed (spec 076): a test
/// report a laboratory mailed its customer, for 30 days, without signing in.
/// The link names the screen, the record and the language, and its tag says
/// this server wrote them; it opens that one file, a printed page, as the
/// workspace itself would print it, and nothing else, while the workspace
/// still keeps its digest. Every refusal is the same one, counted against the
/// caller as a refused sign-in is, and a caller refused too often this quarter
/// of an hour is answered before anything is read (`door.rs`). The answer is
/// kept by no cache and indexed by nobody, and the page it opens sends no
/// referrer onward. The request's log line never carries the link
/// (`trace.rs` names the route, not the path).
pub async fn shared(
    State(api): State<Api>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let client = caller(
        api.client_header.as_ref(),
        &headers,
        peer.map(|axum::Extension(ConnectInfo(at))| at),
    )
    .await;
    let tenant = api.served.workspace_of(&headers)?;
    let handle = api.db.tenant(&tenant).await?;
    let now = api.db.clock().now();
    // Counted before the link is looked up, and taken back when it opens
    // (spec 080).
    if xlarge_platform::door::attempt(&handle, &client, now).await? {
        return Err(AppError::too_many("shared.too_many")
            .with("minutes", xlarge_platform::door::WINDOW_MINUTES)
            .into());
    }
    let opened = xlarge_platform::shared::open(&handle, &tenant, &token, now)
        .await
        .ok();
    let drawn = match &opened {
        // A file a scheduled report kept (spec 133), itself.
        Some(opened) if opened.surface == xlarge_platform::report_schedules::FILE_SURFACE => {
            a_kept_file(&api, &handle, &opened.about).await.ok()
        }
        Some(opened) => {
            let ctx = Ctx::system(&api.db, &api.files, tenant.as_str()).await?;
            exported_as(&api, ctx, &opened.surface, opened_as_a_page(opened), None)
                .await
                .ok()
                .map(|response| {
                    (
                        response,
                        format!("{}.pdf", opened.surface.replace('.', "-")),
                    )
                })
        }
        None => None,
    };
    let Some((mut response, name)) = drawn else {
        return Err(AppError::not_found("shared.not_found").into());
    };
    if let Err(err) = xlarge_platform::door::came_in(&handle, &client, now).await {
        tracing::error!(code = err.code, "an opened link was not taken back");
    }
    // Opened where it was clicked, rather than saved somewhere first, under
    // its name written as a download's is.
    let said = response.headers_mut();
    for (header, value) in [
        (
            axum::http::header::CONTENT_DISPOSITION,
            disposition(&name).replacen("attachment", "inline", 1),
        ),
        (axum::http::header::CACHE_CONTROL, "no-store".to_string()),
        (
            axum::http::header::REFERRER_POLICY,
            "no-referrer".to_string(),
        ),
        (
            HeaderName::from_static("x-robots-tag"),
            "noindex, nofollow".to_string(),
        ),
    ] {
        if let Ok(value) = value.parse() {
            said.insert(header, value);
        }
    }
    Ok(response)
}

/// What a link opens, asked of the export: a printed page about its record,
/// in its language.
fn opened_as_a_page(opened: &xlarge_platform::shared::Shared) -> ExportQuery {
    ExportQuery {
        shape: Some("pdf".into()),
        language: Some(opened.language.clone()),
        about: Some(opened.about.clone()),
        period: None,
        from: None,
        to: None,
        table: None,
        paper: None,
        extra: Default::default(),
    }
}

/// Make the files a mail carries when it goes (spec 076): a screen's printed
/// page about one record, drawn by the export as a person's download is, for
/// the workspace the mail is from. Said once per process; what it draws reads
/// the workspace from the context it is handed, and only the registry, which
/// is the build's, from the server it was said by.
pub fn make_mail_files(api: &Api) {
    let api = api.clone();
    xlarge_platform::outgoing::make_files_with(std::sync::Arc::new(move |ctx, what| {
        let api = api.clone();
        Box::pin(async move {
            let response = exported_as(&api, ctx, &what.surface, opened_as_a_page(&what), None)
                .await
                .map_err(|_| AppError::internal("mail.file_not_made"))?;
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .map_err(|_| AppError::internal("mail.file_not_made"))?;
            Ok(xlarge_platform::mail::Enclosed {
                name: format!("{}.pdf", what.about),
                content_type: "application/pdf".into(),
                bytes: bytes.to_vec(),
            })
        })
    }));
}

/// Draw the screens reports are sent of on a schedule (spec 133): asked
/// whether a person may have a screen sent, and its title, when a schedule
/// is written; drawn by the export, as a download is, as that person is
/// when it runs. A screen about one record, with no query or with no table
/// is no report to send.
pub fn draw_scheduled_reports(api: &Api) {
    use xlarge_platform::report_schedules::{Rendered, Shape};
    let api = api.clone();
    xlarge_platform::report_schedules::render_with(std::sync::Arc::new(move |ctx, asked| {
        let api = api.clone();
        Box::pin(async move {
            let not_a_report =
                || AppError::new("reports.not_a_report_screen").with("surface", &asked.surface);
            let text = product()
                .surface(&asked.surface)
                .map_err(|_| not_a_report())?;
            let def = SurfaceDef::parse(text).map_err(|_| not_a_report())?;
            let Some(query) = def
                .query
                .as_ref()
                .filter(|_| crate::schedules::is_a_report(&def))
            else {
                return Err(not_a_report());
            };
            if !crate::shell::may_open(&ctx, &api.registry, &asked.surface) {
                return Err(AppError::forbidden("reports.not_yours_to_send"));
            }
            api.registry.authorize(&ctx, &query.action)?;
            let (shape, content_type) = match asked.shape {
                Shape::Check => {
                    return Ok(Rendered {
                        title: def.title.clone(),
                        ..Rendered::default()
                    });
                }
                Shape::Pdf => ("pdf", "application/pdf"),
                Shape::Csv => ("csv", "text/csv; charset=utf-8"),
            };
            let words = product().dictionary(&asked.language)?;
            let title = words
                .get(&def.title)
                .and_then(|value| value.as_str())
                .unwrap_or(&def.title)
                .to_string();
            let name = format!("{title} {}.{shape}", ctx.today().date);
            let query = ExportQuery {
                shape: Some(shape.into()),
                language: Some(asked.language.clone()),
                about: None,
                period: asked.period.clone(),
                from: None,
                to: None,
                table: None,
                paper: None,
                extra: Default::default(),
            };
            let response = exported_as(&api, ctx, &asked.surface, query, None)
                .await
                .map_err(|ApiError(err)| err)?;
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .map_err(|_| AppError::internal("reports.not_drawn"))?;
            Ok(Rendered {
                title: def.title.clone(),
                name,
                content_type: content_type.into(),
                bytes: bytes.to_vec(),
            })
        })
    }));
}

/// A file a scheduled report kept, opened by its link (spec 133): that one
/// file, while a run still keeps it.
async fn a_kept_file(
    api: &Api,
    handle: &xlarge_platform::db::Handle,
    id: &str,
) -> Result<(Response, String), AppError> {
    if !xlarge_platform::report_schedules::is_a_run_s_file(handle, id).await? {
        return Err(AppError::not_found("shared.not_found"));
    }
    let (attachment, bytes) = xlarge_platform::files::read(handle, &api.files, id).await?;
    let response = (
        [(
            axum::http::header::CONTENT_TYPE,
            attachment.content_type.clone(),
        )],
        bytes,
    )
        .into_response();
    Ok((response, attachment.name))
}

#[derive(serde::Deserialize)]
pub struct ExportQuery {
    pub(super) shape: Option<String>,
    pub(super) language: Option<String>,
    /// The record this screen is **about**, when it is about one. A list is
    /// exported about nothing; a report is a screen about one sample, and
    /// without this it could only ever be asked a question with no subject —
    /// which is to say it could not be exported at all.
    pub(super) about: Option<String>,
    /// The period a screen read for one is taken away for (spec 038): a
    /// preset, and two days for `between`.
    #[serde(default)]
    pub(super) period: Option<String>,
    #[serde(default)]
    pub(super) from: Option<String>,
    #[serde(default)]
    pub(super) to: Option<String>,
    /// Which of a screen's several tables a comma-separated file or a page
    /// takes (spec 038); a spreadsheet takes them all.
    #[serde(default)]
    pub(super) table: Option<String>,
    /// `a4` (the default) or `roll`, an 80 mm till receipt (spec 088).
    #[serde(default)]
    pub(super) paper: Option<String>,
    /// A portal download refuses extra selectors, including file ids and paths.
    #[serde(flatten)]
    pub(super) extra: std::collections::BTreeMap<String, String>,
}

/// What a draft to draw carries (spec 038): the query string's three, and
/// the draft itself, which is the action's to read.
#[derive(serde::Deserialize)]
pub struct DraftExport {
    #[serde(default)]
    shape: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    about: Option<String>,
    draft: serde_json::Value,
}
