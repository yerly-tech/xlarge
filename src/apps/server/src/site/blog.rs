//! The blog: its index, posts, feeds and comments.

use super::*;

const RSS: &str = "application/rss+xml; charset=utf-8";

const ATOM: &str = "application/atom+xml; charset=utf-8";

pub(super) async fn blog_index(
    State(api): State<Api>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some((handle, theme, language)) = opened(&api, tenant.as_ref(), &headers).await else {
        return missing_page(&headers);
    };
    let Ok(blogs) = xlarge_module_website::blog::blogs(&handle).await else {
        return missing_page(&headers);
    };
    document(
        StatusCode::OK,
        HTML,
        xlarge_module_website::draw::blog_list(&theme, language, &blogs),
    )
}

pub(super) async fn blog_posts(
    State(api): State<Api>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some((handle, theme, language)) = opened(&api, tenant.as_ref(), &headers).await else {
        return missing_page(&headers);
    };
    let Ok(Some((blog, posts))) = xlarge_module_website::blog::column(&handle, &slug).await else {
        return missing_page(&headers);
    };
    document(
        StatusCode::OK,
        HTML,
        xlarge_module_website::draw::blog_column(&theme, language, &blog, &posts),
    )
}

pub(super) async fn blog_post(
    State(api): State<Api>,
    Path((blog, post)): Path<(String, String)>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    painted(
        &api,
        tenant.as_ref(),
        &headers,
        &blog,
        &post,
        None,
        StatusCode::OK,
    )
    .await
}

pub(super) async fn post_card(
    State(api): State<Api>,
    Path((blog, post)): Path<(String, String)>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    let Some((handle, _, language)) = opened(&api, tenant.as_ref(), &headers).await else {
        return missing_page(&headers);
    };
    match xlarge_module_website::card::for_post(&handle, &blog, &post, language).await {
        Ok(body) => document(StatusCode::OK, SVG, body),
        Err(_) => missing_page(&headers),
    }
}

pub(super) async fn blog_feed(
    State(api): State<Api>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    feed(&api, tenant.as_ref(), &headers, &slug, true).await
}

pub(super) async fn blog_atom(
    State(api): State<Api>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
) -> Response {
    feed(&api, tenant.as_ref(), &headers, &slug, false).await
}

pub(super) async fn blog_comment(
    State(api): State<Api>,
    Path((blog, post)): Path<(String, String)>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    Form(sent): Form<HashMap<String, String>>,
) -> Response {
    let Some((handle, _, language)) = opened(&api, tenant.as_ref(), &headers).await else {
        return missing_page(&headers);
    };
    if xlarge_module_website::blog::article(&handle, &blog, &post)
        .await
        .ok()
        .flatten()
        .is_none()
    {
        return missing_page(&headers);
    }
    if sent
        .get("website")
        .is_some_and(|value| !value.trim().is_empty())
    {
        return painted(
            &api,
            tenant.as_ref(),
            &headers,
            &blog,
            &post,
            None,
            StatusCode::OK,
        )
        .await;
    }
    if !xlarge_module_website::captcha::accepts(
        sent.get("captcha_token").map(String::as_str).unwrap_or(""),
        sent.get("captcha").map(String::as_str).unwrap_or(""),
    ) {
        let sentence = xlarge_module_website::draw::word(language, "website.captcha.wrong");
        return painted(
            &api,
            tenant.as_ref(),
            &headers,
            &blog,
            &post,
            Some(sentence),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    let author = sent.get("author").map(String::as_str).unwrap_or("");
    let body = sent.get("body").map(String::as_str).unwrap_or("");
    match xlarge_module_website::blog::leave_comment(&handle, &blog, &post, author, body).await {
        Ok(_) => {
            let sentence = xlarge_module_website::draw::word(language, "website.comment.received");
            painted(
                &api,
                tenant.as_ref(),
                &headers,
                &blog,
                &post,
                Some(sentence),
                StatusCode::OK,
            )
            .await
        }
        Err(err) => {
            let code = if err.is_read_only() {
                "website.comment.closed"
            } else {
                err.code.as_str()
            };
            let sentence = xlarge_module_website::draw::word(language, code);
            painted(
                &api,
                tenant.as_ref(),
                &headers,
                &blog,
                &post,
                Some(sentence),
                StatusCode::BAD_REQUEST,
            )
            .await
        }
    }
}

async fn painted(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    headers: &HeaderMap,
    blog: &str,
    post: &str,
    notice: Option<String>,
    status: StatusCode,
) -> Response {
    let Some((handle, theme, language)) = opened(api, tenant, headers).await else {
        return missing_page(headers);
    };
    let Ok(Some(article)) = xlarge_module_website::blog::article(&handle, blog, post).await else {
        return missing_page(headers);
    };
    let puzzle = xlarge_module_website::captcha::issue();
    document(
        status,
        HTML,
        xlarge_module_website::draw::blog_post(
            &theme,
            language,
            &article,
            notice.as_deref(),
            Some(&puzzle),
        ),
    )
}

pub(super) async fn feed(
    api: &Api,
    tenant: Option<&Extension<TenantId>>,
    headers: &HeaderMap,
    slug: &str,
    rss: bool,
) -> Response {
    let Some((handle, _, _)) = opened(api, tenant, headers).await else {
        return missing_page(headers);
    };
    let Ok(Some((blog, posts))) = xlarge_module_website::blog::column(&handle, slug).await else {
        return missing_page(headers);
    };
    if rss {
        document(
            StatusCode::OK,
            RSS,
            xlarge_module_website::blog::rss(&blog, &posts),
        )
    } else {
        document(
            StatusCode::OK,
            ATOM,
            xlarge_module_website::blog::atom(&blog, &posts),
        )
    }
}
