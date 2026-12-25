//! What a request leaves behind, so that a slow one can be found and a broken
//! one can be talked about.
//!
//! Every request gets an identifier, and it goes three places: into the log
//! lines the request produces, into the response header, and into the body of
//! an internal error. A person can then say "it said 01M2J7..." and an operator
//! can find every line that request wrote, including the ones from inside the
//! database layer.
//!
//! The previous system logged with `println!` in 89 places and had no way to
//! connect two lines to one request.

use std::time::Instant;

use axum::extract::{MatchedPath, Request};
use axum::http::HeaderValue;
use axum::middleware::Next;
use axum::response::Response;
use tracing::Instrument;

/// The header a request id travels in, both ways. A caller that sets it keeps
/// its own id, which is what lets a queue, a job and a request share one.
pub const HEADER: &str = "x-request-id";

/// How long a request may take before it is worth saying so. Not an error: a
/// report over a year of rows is allowed to be slow, but somebody should be
/// able to find out which ones are.
pub const SLOW_MILLISECONDS: u128 = 500;

/// The path as the log writes it. A link a mail carries is the key to a
/// report (spec 076): the route template is written, and the link never is.
/// Neither is a query, which a link also carries.
fn as_logged(matched: Option<&MatchedPath>, path: &str) -> String {
    if let Some(matched) = matched {
        return matched.as_str().to_string();
    }
    redacted(path)
}

/// A path no route template named: keep its first segment when it reads
/// like a word, and hide the rest. A key is a later segment, never written.
fn redacted(path: &str) -> String {
    const ELLIPSIS: &str = "\u{2026}";
    let mut segments = path.trim_start_matches("/").split("/");
    let first = segments.next().unwrap_or("");
    let more = segments.next().is_some();
    let word = !first.is_empty()
        && first.len() <= 24
        && first.chars().any(|ch| ch.is_ascii_alphabetic())
        && first
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_');
    if !word {
        return format!("/{ELLIPSIS}");
    }
    if more {
        format!("/{first}/{ELLIPSIS}")
    } else {
        format!("/{first}")
    }
}

/// Wrap every request in a span that names it.
pub async fn thread(mut request: Request, next: Next) -> Response {
    let id = request
        .headers()
        .get(HEADER)
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty() && value.len() <= 64)
        .map(str::to_string)
        .unwrap_or_else(xlarge_platform::ids::new_id);

    let method = request.method().clone();
    let matched = request.extensions().get::<MatchedPath>().cloned();
    let path = as_logged(matched.as_ref(), request.uri().path());

    // The span travels with the request, so anything logged anywhere inside it
    // carries the id without being handed it. It is attached to the request's
    // future and entered each time that future runs, on whichever thread runs
    // it. Entered once and held, it stayed on the first thread while the
    // request moved on at its first wait, and 1271 of 1280 lines in the test
    // below were filed under some other request.
    // `tenant` and `actor` are empty until the door fills them in: they are not
    // known until the token has been read, and a span that waits for them is
    // better than a second span that has to be tied back to this one.
    let span = tracing::info_span!(
        "request",
        request_id = %id,
        %method,
        path = %path,
        tenant = tracing::field::Empty,
        actor = tracing::field::Empty,
    );

    if let Ok(value) = HeaderValue::from_str(&id) {
        request.headers_mut().insert(HEADER, value);
    }

    let started = Instant::now();
    let mut response = next.run(request).instrument(span).await;
    let took = started.elapsed().as_millis();
    let status = response.status().as_u16();

    if let Ok(value) = HeaderValue::from_str(&id) {
        response.headers_mut().insert(HEADER, value);
    }

    if took >= SLOW_MILLISECONDS {
        tracing::warn!(
            request_id = %id,
            %method,
            path = %path,
            status,
            milliseconds = took,
            "slow"
        );
    } else if status >= 500 {
        tracing::error!(request_id = %id, %method, path = %path, status, milliseconds = took, "failed");
    } else {
        tracing::debug!(request_id = %id, status, milliseconds = took, "served");
    }

    response
}

#[cfg(test)]
mod tests {
    /// A report link is a key to it, and the log names the route only:
    /// a path no template named keeps its first word and hides the rest.
    #[test]
    fn a_shared_link_is_never_written_to_the_log() {
        assert_eq!(
            super::as_logged(None, "/api/v1/shared/eyJ3IjoiYWNtZSJ9.c2lnbmVk?x=1"),
            "/api/\u{2026}"
        );
        assert_eq!(
            super::as_logged(None, "/api/v1/export/x?shape=pdf"),
            "/api/\u{2026}"
        );
        assert_eq!(super::as_logged(None, "/stray"), "/stray");
        assert_eq!(
            super::as_logged(None, "/eyJ3IjoiYWNtZSJ9.c2lnbmVk"),
            "/\u{2026}"
        );
    }

    use super::*;
    use axum::Router;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use axum::routing::get;
    use tower::ServiceExt;

    fn app() -> Router {
        Router::new()
            .route("/health", get(|| async { "ok" }))
            .layer(axum::middleware::from_fn(thread))
    }

    #[tokio::test]
    async fn every_answer_says_which_request_it_was() {
        let response = app()
            .oneshot(
                HttpRequest::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("a response");
        let id = response
            .headers()
            .get(HEADER)
            .and_then(|value| value.to_str().ok())
            .expect("an id came back");
        assert_eq!(id.len(), 26, "a sortable identifier: {id}");
    }

    #[tokio::test]
    async fn an_id_a_caller_brought_is_the_one_that_comes_back() {
        // A job, a queue and a request can then share one thread through the
        // logs rather than three.
        let response = app()
            .oneshot(
                HttpRequest::builder()
                    .uri("/health")
                    .header(HEADER, "from-somewhere-else")
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("a response");
        assert_eq!(
            response
                .headers()
                .get(HEADER)
                .and_then(|value| value.to_str().ok()),
            Some("from-somewhere-else")
        );
    }

    /// A handler that waits several times, as one that talks to a database
    /// does, and writes a line after each wait saying which request it is.
    async fn wandering(request: Request) -> &'static str {
        let id = request
            .headers()
            .get(HEADER)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        for _ in 0..20 {
            tokio::task::yield_now().await;
            tracing::info!(expected = %id, "inside");
        }
        "ok"
    }

    /// Reads one field of a span or an event as text.
    struct Field(&'static str, Option<String>);

    impl tracing::field::Visit for Field {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == self.0 {
                self.1 = Some(format!("{value:?}"));
            }
        }
    }

    /// A link's key is in the route's last segment or in the query, and
    /// neither is written: the log names the route template, and a path with
    /// no template is redacted. The request span, the slow line and the failed
    /// line all carry it.
    #[test]
    fn a_link_and_its_query_are_never_written_to_the_log() {
        use std::sync::{Arc, Mutex};
        use std::time::Duration;
        use tracing_subscriber::layer::SubscriberExt;

        #[derive(Clone, Default)]
        struct Written(Arc<Mutex<Vec<(String, String)>>>);

        fn unquote(text: String) -> String {
            text.trim_matches('"').to_string()
        }

        impl<S> tracing_subscriber::Layer<S> for Written
        where
            S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
        {
            fn on_new_span(
                &self,
                attrs: &tracing::span::Attributes<'_>,
                _id: &tracing::span::Id,
                _ctx: tracing_subscriber::layer::Context<'_, S>,
            ) {
                if attrs.metadata().name() != "request" {
                    return;
                }
                let mut path = Field("path", None);
                attrs.record(&mut path);
                if let Some(path) = path.1
                    && let Ok(mut written) = self.0.lock()
                {
                    written.push(("span".to_string(), unquote(path)));
                }
            }

            fn on_event(
                &self,
                event: &tracing::Event<'_>,
                _ctx: tracing_subscriber::layer::Context<'_, S>,
            ) {
                let mut path = Field("path", None);
                event.record(&mut path);
                let Some(path) = path.1 else {
                    return;
                };
                let mut message = Field("message", None);
                event.record(&mut message);
                let Ok(mut written) = self.0.lock() else {
                    return;
                };
                written.push((message.1.unwrap_or_default(), unquote(path)));
            }
        }

        let written = Written::default();
        let subscriber = tracing_subscriber::registry()
            .with(Written(written.0.clone()))
            .with(tracing_subscriber::filter::LevelFilter::INFO);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("a runtime");

        let app = Router::new()
            .route("/rate/{token}/{score}", get(|| async { "ok" }))
            .route("/mail/open", get(|| async { "ok" }))
            .route("/mail/click", get(|| async { "ok" }))
            .route("/survey/{token}", get(|| async { "ok" }))
            .route("/menu/{token}", get(|| async { "ok" }))
            .route("/kiosk/{token}", get(|| async { "ok" }))
            .route("/api/v1/shared/{token}", get(|| async { "ok" }))
            .route(
                "/slow/{token}",
                get(|| async {
                    tokio::time::sleep(Duration::from_millis(550)).await;
                    "ok"
                }),
            )
            .route(
                "/fail/{token}",
                get(|| async { (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "no") }),
            )
            .fallback(|| async {
                tokio::time::sleep(Duration::from_millis(550)).await;
                "no"
            })
            .layer(axum::middleware::from_fn(thread));

        {
            let _listening = xlarge_platform::test_support::log::listen(subscriber);
            runtime.block_on(async {
                for uri in [
                    "/rate/SECRET-RATE/5?shape=pdf&x=SECRET-QUERY",
                    "/mail/open?t=SECRET-MAIL&l=SECRET-LINK",
                    "/mail/click?t=SECRET-MAIL&l=SECRET-LINK",
                    "/survey/SECRET-SURVEY?x=SECRET-QUERY",
                    "/menu/SECRET-MENU?x=SECRET-QUERY",
                    "/kiosk/SECRET-KIOSK?x=SECRET-QUERY",
                    "/api/v1/shared/SECRET-SHARED?x=SECRET-QUERY",
                    "/slow/SECRET-SLOW?x=SECRET-QUERY",
                    "/fail/SECRET-FAIL?x=SECRET-QUERY",
                    "/unmatched/SECRET-STRAY?x=SECRET-QUERY",
                ] {
                    app.clone()
                        .oneshot(
                            HttpRequest::builder()
                                .uri(uri)
                                .body(Body::empty())
                                .expect("a request"),
                        )
                        .await
                        .expect("a response");
                }
            });
        }

        let written = written.0.lock().expect("the lines");
        let paths: Vec<&str> = written.iter().map(|(_, path)| path.as_str()).collect();
        for path in &paths {
            assert!(
                !path.contains("SECRET"),
                "a link or a query was written: {path}"
            );
            assert!(!path.contains('?'), "a query was written: {path}");
        }
        for template in [
            "/rate/{token}/{score}",
            "/mail/open",
            "/mail/click",
            "/survey/{token}",
            "/menu/{token}",
            "/kiosk/{token}",
            "/api/v1/shared/{token}",
            "/slow/{token}",
            "/fail/{token}",
        ] {
            assert!(
                paths.contains(&template),
                "no line named {template}: {paths:?}"
            );
        }
        for message in ["slow", "failed"] {
            assert!(
                written.iter().any(|(said, _)| said.contains(message)),
                "no {message} line: {written:?}"
            );
        }
        assert!(
            paths.iter().any(|path| path.contains('\u{2026}')),
            "a path with no route template was not redacted: {paths:?}"
        );
        assert!(
            !paths.contains(&"/unmatched/SECRET-STRAY?x=SECRET-QUERY"),
            "the stray path was written whole"
        );
    }

    struct RequestId(String);

    /// Notes every line whose nearest request span is not the request it says
    /// it belongs to.
    struct Misfiled(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    impl<S> tracing_subscriber::Layer<S> for Misfiled
    where
        S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
    {
        fn on_new_span(
            &self,
            attrs: &tracing::span::Attributes<'_>,
            id: &tracing::span::Id,
            ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let mut field = Field("request_id", None);
            attrs.record(&mut field);
            if let (Some(value), Some(span)) = (field.1, ctx.span(id)) {
                span.extensions_mut().insert(RequestId(value));
            }
        }

        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let mut expected = Field("expected", None);
            event.record(&mut expected);
            let Some(expected) = expected.1 else {
                return;
            };
            let found = ctx.event_scope(event).and_then(|mut scope| {
                scope.find_map(|span| span.extensions().get::<RequestId>().map(|id| id.0.clone()))
            });
            if found.as_deref() != Some(expected.as_str())
                && let Ok(mut misfiled) = self.0.lock()
            {
                misfiled.push(format!("{expected} was logged under {found:?}"));
            }
        }
    }

    #[test]
    fn a_line_written_after_a_wait_still_says_which_request_wrote_it() {
        // The span used to be entered once and held across the request's
        // awaits. A guard like that belongs to a thread, and a request moves
        // between threads whenever it waits, so every line after the first
        // database call carried another request's id or none.
        use tracing_subscriber::layer::SubscriberExt;

        let misfiled = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        // For the whole test process: the requests move between the runtime's
        // threads. The layer only looks at lines that say which request they
        // expect, so the other tests' lines do not matter.
        xlarge_platform::test_support::log::listen_everywhere(
            tracing_subscriber::registry()
                .with(Misfiled(misfiled.clone()))
                // INFO and above only: a trace call site that SurrealDB owns
                // is enabled process-wide otherwise, and a later walk taking
                // the driver's trace path overflows a 2 MiB test stack.
                .with(tracing_subscriber::filter::LevelFilter::INFO),
        )
        .expect("no other test in this binary listens for the whole process");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("a runtime");

        let app = Router::new()
            .route("/wander", get(wandering))
            .layer(axum::middleware::from_fn(thread));
        runtime.block_on(async move {
            let calls: Vec<_> = (0..64)
                .map(|n| {
                    let app = app.clone();
                    tokio::spawn(async move {
                        app.oneshot(
                            HttpRequest::builder()
                                .uri("/wander")
                                .header(HEADER, format!("request-{n}"))
                                .body(Body::empty())
                                .expect("a request"),
                        )
                        .await
                        .expect("a response")
                    })
                })
                .collect();
            for call in calls {
                call.await.expect("the request finished");
            }
        });

        let misfiled = misfiled.lock().expect("the notes");
        assert!(
            misfiled.is_empty(),
            "{} of 1280 lines were filed under the wrong request, for example: {:?}",
            misfiled.len(),
            misfiled.iter().take(3).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn an_id_long_enough_to_be_mischief_is_replaced() {
        let response = app()
            .oneshot(
                HttpRequest::builder()
                    .uri("/health")
                    .header(HEADER, "x".repeat(500))
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("a response");
        let id = response
            .headers()
            .get(HEADER)
            .and_then(|value| value.to_str().ok())
            .expect("an id");
        assert_eq!(id.len(), 26, "ours, not theirs");
    }
}
