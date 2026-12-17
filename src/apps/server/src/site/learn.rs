//! Courses: the learning index, one course, and certificate verification.

use super::*;

use std::net::SocketAddr;

use axum::extract::ConnectInfo;

use xlarge_module_trainings::outside;

use xlarge_platform::error::{AppError, Result};

pub(super) fn quiz_notice(code: &str) -> String {
    match code {
        "company_events.bad_email" => "website.event.bad_email",
        "company_events.attendance_name" => "website.event.name_needed",
        "company_events.quiz_after" => "website.event.quiz_after",
        "company_events.quiz_missing"
        | "company_events.no_quiz"
        | "company_events.no_such_session" => "website.event.quiz_closed",
        other => other,
    }
    .to_string()
}

fn notice_of(err: &AppError) -> String {
    match err.code.as_str() {
        "entitlement.read_only" => match err.params.get("module").map(String::as_str) {
            Some("payment") => "trainings.outside.payment_not_now",
            _ => "trainings.outside.not_now",
        },
        other => other,
    }
    .to_string()
}

/// The public courses. An `xl_learn` cookie carries the learner's session
/// secret, never their record id.
pub(super) async fn learn_index(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    learn_at(&api, headers, tenant, None, None, None).await
}

pub(super) async fn learn_index_send(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    learn_at(&api, headers, tenant, peer, Some(fields), None).await
}

pub(super) async fn learn_course(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Path(code): Path<String>,
) -> Response {
    learn_at(&api, headers, tenant, None, None, Some(code)).await
}

pub(super) async fn learn_course_send(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    Path(code): Path<String>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    learn_at(&api, headers, tenant, peer, Some(fields), Some(code)).await
}

/// Sign in with an address. Without a code, one is mailed to it and nobody is
/// signed in; with the right one, the learner and their session's secret.
///
/// Both are counted before they are checked, as on the workspace's own door,
/// and the right code is taken back. The count is the courses' own, so a
/// stranger here does not shut the workspace's people out.
async fn sign_in(
    api: &Api,
    ctx: &xlarge_platform::context::Ctx,
    client: &str,
    asked: &outside::Asked,
    code: Option<&str>,
) -> Result<Option<(String, String)>> {
    let client = format!("learn {client}");
    let now = api.db.clock().now();
    if xlarge_platform::door::attempt(ctx.handle(), &client, now).await? {
        return Err(AppError::too_many("trainings.outside.too_many"));
    }
    let name = asked.name.as_deref();
    let Some(code) = code else {
        // No sooner than this, so the clock does not say who is a learner.
        let floor = tokio::time::Instant::now() + crate::auth::CODE_ANSWER_FLOOR;
        if let Some(code) = outside::request_code(ctx, &asked.email, name).await? {
            crate::auth::deliver(ctx.handle(), &code).await;
        }
        tokio::time::sleep_until(floor).await;
        return Ok(None);
    };
    let (learner, secret) = outside::prove(ctx, &asked.email, code, name).await?;
    if let Err(err) = xlarge_platform::door::came_in(ctx.handle(), &client, now).await {
        tracing::warn!(code = err.code, "a right code was left counted at the door");
    }
    Ok(Some((learner.id, secret)))
}

async fn learn_at(
    api: &Api,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    fields: Option<HashMap<String, String>>,
    code: Option<String>,
) -> Response {
    let offered = fields.is_some();
    let fields = fields.unwrap_or_default();
    let Some(tenant) = tenant.as_ref() else {
        return missing_page(&headers);
    };
    // Without the trainings module there are no courses on the site, and a
    // post here mails nobody.
    let live = xlarge_platform::entitlement::live(&api.db, tenant.0.as_str()).await;
    if !live.is_ok_and(|live| live.contains("trainings")) {
        return missing_page(&headers);
    }
    let Ok(handle) = api.db.tenant(&tenant.0).await else {
        return missing_page(&headers);
    };
    let cookie = headers
        .get(axum::http::header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let presented = xlarge_module_trainings::outside::learner_from(cookie);
    let mut learner = None;
    let mut set_cookie = None;
    if let Some(secret) = &presented {
        match xlarge_module_trainings::outside::learner_id(&handle, secret).await {
            Ok(Some(id)) => {
                learner = Some(id);
                set_cookie = Some(xlarge_module_trainings::outside::learn_cookie(secret));
            }
            Ok(None) => {
                set_cookie =
                    Some(xlarge_module_trainings::outside::clear_learn_cookie().to_string());
            }
            Err(_) => {
                // A database miss is not a reason to drop a cookie that may still be good.
            }
        }
    }
    let mut notice = None;
    let mut page_url = None;
    let mut awaited = None;
    let ctx = xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.0.as_str())
        .await
        .ok();
    if let Some(ctx) = &ctx
        && let Some(email) = text_field(&fields, "email")
    {
        let client = xlarge_door::http::caller(
            api.client_header.as_ref(),
            &headers,
            peer.map(|Extension(ConnectInfo(at))| at),
        )
        .await;
        let asked = outside::Asked {
            email,
            name: text_field(&fields, "name"),
        };
        let code = text_field(&fields, "one_time_code");
        match sign_in(api, ctx, &client, &asked, code.as_deref()).await {
            Ok(Some((id, secret))) => {
                learner = Some(id);
                set_cookie = Some(outside::learn_cookie(&secret));
            }
            Ok(None) => {
                notice = Some("trainings.outside.code_sent".to_string());
                awaited = Some(asked);
            }
            Err(err) => {
                if err.code == "trainings.outside.wrong_code" {
                    awaited = Some(asked);
                }
                notice = Some(notice_of(&err));
            }
        }
    }
    let found = match code.as_deref() {
        Some(code) => xlarge_module_trainings::outside::by_code(&handle, code)
            .await
            .ok()
            .flatten(),
        None => None,
    };
    if code.is_some() && found.is_none() {
        return missing_page(&headers);
    }
    if let (Some(ctx), Some(learner_id), Some(course)) = (&ctx, learner.as_deref(), found.as_ref())
    {
        if let Some(provider) = text_field(&fields, "provider")
            && course.price_kurus.is_some()
        {
            let ask = xlarge_module_trainings::outside::PayAsk {
                provider,
                payer: iyzico_payer(&fields),
                callback: Some(format!(
                    "https://{}/learn/{}",
                    headers
                        .get(axum::http::header::HOST)
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or("localhost"),
                    course.code
                )),
            };
            match xlarge_module_trainings::outside::pay(ctx, learner_id, &course.id, ask).await {
                Ok(paid) => page_url = paid.page,
                Err(err) => notice = Some(notice_of(&err)),
            }
        } else if offered
            && course.price_kurus.is_none()
            && let Err(err) =
                xlarge_module_trainings::outside::join(ctx, learner_id, &course.id).await
        {
            notice = Some(notice_of(&err));
        }
        if let Some(lesson) = text_field(&fields, "lesson")
            && let Err(err) = xlarge_module_trainings::outside::mark(ctx, learner_id, &lesson).await
        {
            notice = Some(notice_of(&err));
        }
        if fields.contains_key("quiz") {
            let mut answers = Vec::new();
            let mut index = 0;
            while let Some(answer) = fields.get(&format!("q{index}")) {
                match answer.trim().parse::<i64>() {
                    Ok(choice) => answers.push(choice),
                    Err(_) => {
                        notice = Some("trainings.bad_answer".to_string());
                        break;
                    }
                }
                index += 1;
            }
            if notice.is_none()
                && let Err(err) = xlarge_module_trainings::outside::take_quiz(
                    ctx,
                    learner_id,
                    &course.id,
                    answers,
                    text_field(&fields, "name").as_deref(),
                )
                .await
            {
                notice = Some(notice_of(&err));
            }
        }
    }
    let currency = match &ctx {
        Some(ctx) => xlarge_platform::tenant::get_by_handle(ctx)
            .await
            .map(|tenant| tenant.base_currency)
            .unwrap_or_else(|_| "TRY".to_string()),
        None => "TRY".to_string(),
    };
    let Ok(mut shown) = xlarge_module_trainings::outside::page(
        &handle,
        code.as_deref(),
        learner.as_deref(),
        &currency,
    )
    .await
    else {
        return missing_page(&headers);
    };
    shown.asked = awaited;
    let html = xlarge_module_trainings::outside::html(
        language_of(&headers),
        &shown,
        notice.as_deref(),
        page_url.as_deref(),
    );
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8");
    if let Some(set) = set_cookie {
        builder = builder.header(axum::http::header::SET_COOKIE, set);
    }
    match builder.body(Body::from(html)) {
        Ok(response) => response,
        Err(_) => missing_page(&headers),
    }
}

/// The public page a verification code opens: the name, the course and the
/// day, and a link to the file. Nothing else about the learner is shown.
pub(super) async fn verify_page(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Path(code): Path<String>,
) -> Response {
    let Some(tenant) = tenant.as_ref() else {
        return missing_page(&headers);
    };
    let Ok(handle) = api.db.tenant(&tenant.0).await else {
        return missing_page(&headers);
    };
    let view = xlarge_module_trainings::outside::certificate_by_code(&handle, &code)
        .await
        .ok()
        .flatten();
    let html = xlarge_module_trainings::outside::verify_html(language_of(&headers), view.as_ref());
    let status = if view.is_some() {
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    };
    document(status, "text/html; charset=utf-8", html)
}

/// The certificate itself, printed by the platform as a PDF. The code is the
/// address, so the file and the page say the same thing.
pub(super) async fn verify_pdf(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Path(code): Path<String>,
) -> Response {
    let Some(tenant) = tenant.as_ref() else {
        return missing_page(&headers);
    };
    let Ok(handle) = api.db.tenant(&tenant.0).await else {
        return missing_page(&headers);
    };
    let code = code.trim();
    let Some(view) = xlarge_module_trainings::outside::certificate_by_code(&handle, code)
        .await
        .ok()
        .flatten()
    else {
        return missing_page(&headers);
    };
    let Ok(pdf) = xlarge_module_trainings::outside::certificate_pdf(language_of(&headers), &view)
    else {
        return missing_page(&headers);
    };
    match Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/pdf")
        .header(
            axum::http::header::CONTENT_DISPOSITION,
            format!("inline; filename=\"certificate-{code}.pdf\""),
        )
        .body(Body::from(pdf))
    {
        Ok(response) => response,
        Err(_) => missing_page(&headers),
    }
}
