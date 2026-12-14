//! Job openings, applications with a CV, and open surveys.

use super::*;

pub(super) async fn jobs_index(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some((handle, theme, language)) = opened(&api, tenant.as_ref(), &headers).await else {
        return missing_page(&headers);
    };
    let Ok(rows) = xlarge_module_website::jobs::postings(&handle).await else {
        return missing_page(&headers);
    };
    document(
        StatusCode::OK,
        HTML,
        xlarge_module_website::draw::job_list(&theme, language, &rows),
    )
}

pub(super) async fn jobs_one(
    State(api): State<Api>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some(page) = job_html(&api, tenant.as_ref(), &headers, &slug, None, None).await else {
        return missing_page(&headers);
    };
    document(StatusCode::OK, HTML, page)
}

pub(super) async fn jobs_apply(
    State(api): State<Api>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    let Some(page) = job_html(&api, tenant.as_ref(), &headers, &slug, Some(&fields), None).await
    else {
        return missing_page(&headers);
    };
    document(StatusCode::OK, HTML, page)
}

/// The same application with a CV (gap B28): a PDF or DOCX, within the
/// limit, kept as an attachment about the applicant. The body is read once
/// here and the file is never held longer than this request needs it.
pub(super) async fn jobs_apply_file(
    State(api): State<Api>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    request: Request,
) -> Response {
    let Some(content_type) = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    else {
        return missing_page(&headers);
    };
    let Ok(body) = axum::body::to_bytes(request.into_body(), MOST_APPLICATION_BYTES).await else {
        return missing_page(&headers);
    };
    let Some(parts) = crate::site_form::parse(content_type, &body) else {
        return missing_page(&headers);
    };
    let fields = crate::site_form::fields(&parts);
    let file = crate::site_form::file(&parts, "cv");
    let Some(page) = job_html(&api, tenant.as_ref(), &headers, &slug, Some(&fields), file).await
    else {
        return missing_page(&headers);
    };
    document(StatusCode::OK, HTML, page)
}

/// A CV is a document, not a picture or a video: at most this many bytes,
/// and the whole form a little over it.
const MOST_CV_BYTES: usize = 2 * 1024 * 1024;

const MOST_APPLICATION_BYTES: usize = MOST_CV_BYTES + 64 * 1024;

/// The file's own name and type, when it is a PDF or a DOCX the first bytes
/// agree with. A name is kept as one plain file name, never a path.
fn cv_of(part: &crate::site_form::Part) -> Option<(String, &'static str)> {
    let raw = part.filename.as_deref()?;
    let name = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw)
        .trim()
        .to_string();
    let lower = name.to_ascii_lowercase();
    if name.is_empty() || name.chars().count() > 200 {
        return None;
    }
    if part.bytes.len() > MOST_CV_BYTES {
        return None;
    }
    if lower.ends_with(".pdf") && part.bytes.starts_with(b"%PDF-") {
        return Some((name, "application/pdf"));
    }
    if lower.ends_with(".docx") && part.bytes.starts_with(b"PK\x03\x04") {
        return Some((
            name,
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ));
    }
    None
}

/// An open survey. Anybody with the link answers; no account is asked.
pub(super) async fn survey_one(
    State(api): State<Api>,
    Path(token): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    survey_html(&api, tenant.as_ref(), &headers, &token, None).await
}

pub(super) async fn survey_send(
    State(api): State<Api>,
    Path(token): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    survey_html(&api, tenant.as_ref(), &headers, &token, Some(&fields)).await
}

async fn survey_html(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    headers: &HeaderMap,
    token: &str,
    fields: Option<&HashMap<String, String>>,
) -> Response {
    let Some(tenant) = tenant else {
        return missing_page(headers);
    };
    let Ok(ctx) =
        xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.0.as_str()).await
    else {
        return missing_page(headers);
    };
    match xlarge_module_feedback::open::show(&ctx, token, language_of(headers), fields).await {
        Ok(shown) => {
            let status = match shown.status {
                400 => StatusCode::BAD_REQUEST,
                429 => StatusCode::TOO_MANY_REQUESTS,
                _ => StatusCode::OK,
            };
            document(status, HTML, shown.html)
        }
        Err(_) => missing_page(headers),
    }
}

/// The posting, after an optional application. A closed opening and a bad
/// address are the same 404 as a missing page. A CV is a PDF or DOCX, within
/// the limit, kept as an attachment about the applicant (gap B28).
async fn job_html(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    headers: &HeaderMap,
    slug: &str,
    fields: Option<&HashMap<String, String>>,
    file: Option<&crate::site_form::Part>,
) -> Option<String> {
    let (handle, theme, language) = opened(api, tenant, headers).await?;
    let posting = xlarge_module_website::jobs::one(&handle, slug)
        .await
        .ok()??;
    let mut sent = false;
    if let Some(fields) = fields {
        if fields.get("intent").map(String::as_str) != Some("apply") {
            return None;
        }
        let tenant = tenant?;
        let ctx = xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.0.as_str())
            .await
            .ok()?;
        let mut cv = None;
        if let Some(file) = file {
            let (name, content_type) = cv_of(file)?;
            let kept = xlarge_platform::files::attach(
                &handle,
                &api.files,
                &tenant.0,
                "site",
                xlarge_platform::files::NewAttachment {
                    name: &name,
                    content_type,
                    bytes: file.bytes.clone(),
                    about: None,
                    retention: xlarge_platform::files::Retention::Ordinary,
                },
            )
            .await
            .ok()?;
            cv = Some(kept.id);
        }
        let name = fields
            .get("name")
            .map(|text| text.trim().to_string())
            .unwrap_or_default();
        // The public form is a caller like any other: the registry refuses a
        // module the workspace does not have or may not write, and keeps the
        // chain's entry for the applicant it makes.
        let written = api
            .registry
            .call(
                &ctx,
                "recruitment.add_applicant",
                serde_json::json!({
                    "opening": posting.opening.clone(),
                    "name": name,
                    "email": filled(fields, "email"),
                    "phone": filled(fields, "phone"),
                    "notes": filled(fields, "notes"),
                    "cv": cv.clone(),
                }),
            )
            .await;
        if written.is_err() {
            if let Some(id) = cv {
                let _ = xlarge_platform::files::remove(&handle, &api.files, &id).await;
            }
            return None;
        }
        sent = true;
    }
    Some(xlarge_module_website::draw::job_page(
        &theme, language, &posting, sent,
    ))
}
