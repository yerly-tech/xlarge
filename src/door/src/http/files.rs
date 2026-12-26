//! Files: upload, download and play.

use super::*;

/// The largest file one upload may carry, unless the product says otherwise
/// (`Product::largest_upload`). Large enough for a scanned certificate or a
/// spreadsheet, small enough that a server is not one upload away from running
/// out of memory.
pub const MOST_BYTES: usize = 25 * 1024 * 1024;

/// An upload above the product's largest, refused in the product's words with
/// the limit in them: in MB, whole when it is whole, to one place otherwise.
fn too_large(most: usize) -> AppError {
    const MB: usize = 1024 * 1024;
    let limit = if most.is_multiple_of(MB) {
        (most / MB).to_string()
    } else {
        // Tenths, counted whole: a limit is never a float.
        let tenths = (most * 10 + MB / 2) / MB;
        format!("{}.{}", tenths / 10, tenths % 10)
    };
    let mut err = AppError::new("files.too_large").with("most", limit);
    err.status = axum::http::StatusCode::PAYLOAD_TOO_LARGE.as_u16();
    err
}

/// The maintenance flag, as a refusal. `None` when the server is taking writes.
///
/// The code is `updating` and the words live in the three dictionaries
/// (ADR 0049). Reads do not call this.
pub(super) fn refuse_updating(files: &xlarge_platform::files::Store) -> Option<ApiError> {
    files
        .maintenance()
        .then(|| AppError::busy("updating").into())
}

/// Bytes on their way in.
///
/// The one endpoint that carries something other than JSON, because a file is
/// bytes and base64 in a request body is a third of a file wasted. It is not a
/// second door: the caller is asked whether it may attach a file before a byte
/// is kept, the bytes are put down under this tenant's own prefix, and then
/// `files.attach` is called through the registry like anything else, so the
/// permission check and the audit entry happen exactly where they always do.
///
/// The body is the file. Headers say the rest: `content-type`, `x-file-name`
/// (percent-encoded UTF-8), `x-file-about` (the record it belongs to) and
/// `x-file-retention`.
pub async fn upload(
    State(api): State<Api>,
    headers: HeaderMap,
    body: std::result::Result<axum::body::Bytes, axum::extract::rejection::BytesRejection>,
) -> Response {
    if let Some(err) = refuse_updating(&api.files) {
        return err.into_response();
    }
    let body = match body {
        Ok(body) => body,
        Err(rejection) => {
            // Too large, said as a code with the limit in it, rather than the
            // framework's sentence.
            tracing::debug!(
                status = rejection.status().as_u16(),
                "an upload was not taken"
            );
            return ApiError(too_large(product().largest_upload())).into_response();
        }
    };
    match receive(api, headers, body).await {
        Ok(response) => response,
        Err(err) => err.into_response(),
    }
}

/// A video, on its own limit (spec 168). A PDF stays on [`upload`]. Zero means
/// this server takes no video, said as `files.media_off` rather than a limit
/// of nothing.
pub async fn media_upload(
    State(api): State<Api>,
    headers: HeaderMap,
    body: std::result::Result<axum::body::Bytes, axum::extract::rejection::BytesRejection>,
) -> Response {
    if let Some(err) = refuse_updating(&api.files) {
        return err.into_response();
    }
    let most = product().largest_media();
    let body = match body {
        Ok(body) => body,
        Err(rejection) => {
            tracing::debug!(
                status = rejection.status().as_u16(),
                "a video was not taken"
            );
            if most == 0 {
                return ApiError(AppError::new("files.media_off")).into_response();
            }
            return ApiError(too_large(most)).into_response();
        }
    };
    match receive_as(api, headers, body, true).await {
        Ok(response) => response,
        Err(err) => err.into_response(),
    }
}

pub async fn receive(
    api: Api,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, ApiError> {
    receive_as(api, headers, body, false).await
}

async fn receive_as(
    api: Api,
    headers: HeaderMap,
    body: axum::body::Bytes,
    media: bool,
) -> Result<Response, ApiError> {
    let ctx = context_of(&api, &headers).await?;
    // Asked before a byte is kept. Keeping them first left the bytes of every
    // refused upload in the store, under no row, where nothing would ever
    // sweep them up.
    api.registry.authorize(&ctx, "files.attach")?;
    if body.is_empty() {
        return Err(AppError::new("files.empty").into());
    }
    if media && product().largest_media() == 0 {
        return Err(AppError::new("files.media_off").into());
    }
    let most = if media {
        product().largest_media()
    } else {
        product().largest_upload()
    };
    if body.len() > most {
        return Err(too_large(most).into());
    }

    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    };
    // A header cannot carry a name with Turkish letters from a browser, so the name
    // arrives percent-encoded as UTF-8, the way a form would send it.
    let name = header("x-file-name")
        .map(|raw| percent_decoded(&raw).unwrap_or(raw))
        .unwrap_or_else(|| "file".into());
    let content_type = header("content-type").unwrap_or_else(|| "application/octet-stream".into());
    let about = header("x-file-about");
    // Asked before a byte is kept, like the permission: what the product
    // records this as — the type it is rather than the type it claims, the
    // record it is about or none yet — or its refusal (spec 012).
    let recorded = product()
        .attach_rule(
            &ctx,
            crate::Arrived {
                name: &name,
                content_type: &content_type,
                head: &body[..body.len().min(crate::files::HEAD_BYTES)],
                size: body.len(),
                about: about.as_deref(),
            },
        )
        .await?;
    // A PDF is played in place and still arrives through the ordinary door,
    // so the media door keeps only a video. Refused before a byte is put down.
    if media && !product().is_media_upload(&recorded.content_type) {
        return Err(AppError::new("files.type_not_allowed").into());
    }

    let key = format!(
        "{}/{}",
        xlarge_platform::files::prefix_of(ctx.tenant()),
        xlarge_platform::ids::new_id()
    );
    api.files.put_bytes(&key, body).await?;

    let input = serde_json::json!({
        "key": key,
        "name": name,
        "contentType": recorded.content_type,
        "about": recorded.about,
        "retention": header("x-file-retention"),
    });
    match api.registry.dispatch(&ctx, "files.attach", input).await {
        // An upload that waits for an approval keeps its bytes: the approved
        // write attaches them.
        Ok(did) => {
            let mut response = Json(did.answer).into_response();
            if let Some(request) = &did.approval {
                super::dispatch::says_it_waits(response.headers_mut(), request);
            }
            Ok(response)
        }
        Err(err) => {
            // A retention nobody recognises, a record that is not there: the
            // bytes that came in for it go back out.
            if let Err(cleanup) = api.files.delete(&key).await {
                tracing::error!(key, error = %cleanup.code, "bytes of a refused upload were left behind");
            }
            Err(err.into())
        }
    }
}

/// `%XX` sequences turned back into the UTF-8 they stand for. Nothing when the
/// text is not a valid encoding, so the caller can keep what it was sent.
pub fn percent_decoded(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// How a download names its file: a plain fallback for old clients, and the
/// real name in UTF-8 for everything else (RFC 6266). Every character that
/// could end the header or start another is encoded, so a name is only ever a
/// name.
pub fn disposition(name: &str) -> String {
    disposition_as(name, "attachment")
}

fn disposition_as(name: &str, token: &str) -> String {
    let fallback: String = name
        .chars()
        .map(|c| {
            if (c.is_ascii_graphic() && c != '"' && c != '\\') || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'!'
            | b'#'
            | b'$'
            | b'&'
            | b'+'
            | b'-'
            | b'.'
            | b'^'
            | b'_'
            | b'`'
            | b'|'
            | b'~' => (b as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect();
    format!("{token}; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

/// A file's name for somebody outside the workspace: its id, and the
/// extension its name had, when that is a short one of letters and digits.
fn under_its_id(id: &str, name: &str) -> String {
    match name.rsplit_once('.') {
        Some((_, extension))
            if (1..=5).contains(&extension.len())
                && extension.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            format!("{id}.{}", extension.to_ascii_lowercase())
        }
        _ => id.to_string(),
    }
}

/// A file of a record whose module this person was narrowed away from (spec
/// 037) is not theirs to read, whoever told them its id. A file names its
/// record as `<kind>:<id>` (`files::names_a_record`); the kinds are the
/// modules' own subjects, as the chain reads them. A file that names no
/// record yet is a narrowed person's only when they put it there, or when it
/// is the workspace's own picture on every page.
async fn closed_to_this_person(
    api: &Api,
    ctx: &Ctx,
    row: &xlarge_platform::files::Attachment,
) -> Result<(), AppError> {
    if ctx.principal().modules.is_none() {
        return Ok(());
    }
    let Some((kind, _)) = row.about.as_deref().and_then(|about| about.split_once(':')) else {
        let theirs = row.created_by == ctx.principal().user;
        let the_logo = xlarge_platform::branding::get(ctx.handle())
            .await?
            .logo
            .is_some_and(|logo| logo == row.id);
        if theirs || the_logo {
            return Ok(());
        }
        return Err(AppError::forbidden("entitlement.not_for_this_person").with("module", "files"));
    };
    let owners: Vec<&str> = api
        .registry
        .iter()
        .filter(|def| {
            api.registry
                .subject_of(def.name)
                .is_some_and(|subject| subject.kind == kind)
        })
        .map(|def| xlarge_platform::entitlement::module_of(def.name))
        .collect();
    // The platform is nobody's to be narrowed away from: a report request's
    // file (spec 038) is the platform's record's.
    if owners.is_empty()
        || owners.iter().any(|module| {
            ctx.entitled().contains(*module) || xlarge_platform::entitlement::is_platform(module)
        })
    {
        return Ok(());
    }
    Err(AppError::forbidden("entitlement.not_for_this_person").with("module", owners[0]))
}

struct Opened {
    row: xlarge_platform::files::Attachment,
    bytes: Vec<u8>,
    one_of_its_own: bool,
}

/// The file a download and a playback both start from: the same permission,
/// the same bytes, and the same rule for a stranger's name.
async fn open_file(api: &Api, headers: &HeaderMap, id: &str) -> Result<Opened, ApiError> {
    // A file the product calls public — a shop's picture on a consumer site —
    // is served to anybody, session or none; the product says which
    // (`Product::public_file`), and nothing is public unless it does. The row
    // is read under the workspace's own handle, as a public read is (ADR
    // 0012 of the product that asked, Yerly's 0004).
    // Who is reading: somebody of the workspace's own, or a stranger, a guest
    // or nobody, who is given the file under its id rather than the name its
    // uploader's device gave it (Yerly's P3 audit, 2026-10-08).
    let (row, bytes, one_of_its_own) = match context_of(api, headers).await {
        Ok(ctx) => {
            // A product whose registry has no `files.get` cannot read a file
            // to anybody signed in. Said as that, to the operator, rather than
            // as a 404 for every download (Yerly, 2026-09-30).
            if api.registry.get("files.get").is_err() {
                tracing::error!("the product serves no files.get, so no file is read to a session");
                return Err(AppError::internal("files.not_served").into());
            }
            // The read goes through the registry too, so a person who may not
            // read files is refused here exactly as they are everywhere else.
            // It asks for the one row: asking for the list read every file
            // row in the workspace on every download, only to throw the
            // answer away.
            api.registry
                .call(&ctx, "files.get", serde_json::json!({ "id": id }))
                .await?;
            let (row, bytes) = xlarge_platform::files::read(ctx.handle(), ctx.files(), id).await?;
            closed_to_this_person(api, &ctx, &row).await?;
            let principal = ctx.principal();
            (
                row,
                bytes,
                !principal.is_stranger() && principal.guest.is_none(),
            )
        }
        Err(refused) => {
            let tenant = api.served.workspace_of(headers)?;
            let handle = xlarge_platform::context::door(&api.db, tenant.as_str()).await?;
            let row = xlarge_platform::files::get(&handle, id).await?;
            // A product that cannot say is a product that did not say yes.
            let public = product()
                .public_file(&handle, &row)
                .await
                .unwrap_or_else(|err| {
                    tracing::warn!(code = %err.code, "the product could not say whether a file is public");
                    false
                });
            if !public {
                return Err(refused);
            }
            // To somebody with no session a file is there or it is not. What
            // went wrong with its bytes — where the store keeps them, a
            // checksum that no longer matches — is the operator's to read in
            // the log, never an answer to anybody who asks (Yerly's audit,
            // 2026-09-29: a missing file's 404 named its key in the store).
            let (row, bytes) = xlarge_platform::files::read(&handle, &api.files, id)
                .await
                .map_err(|err| {
                    tracing::warn!(code = %err.code, "a public file could not be served");
                    AppError::not_found("files.not_found")
                })?;
            (row, bytes, false)
        }
    };
    Ok(Opened {
        row,
        bytes,
        one_of_its_own,
    })
}

/// Bytes on their way out, for a link a browser can follow.
pub async fn download(
    State(api): State<Api>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let Opened {
        row,
        bytes,
        one_of_its_own,
    } = open_file(&api, &headers, &id).await?;
    // A picture kept before its place was removed on the way in (30255fa)
    // still holds it, so to anybody outside the workspace it is removed on the
    // way out as well: one walk of its segments, never decoded, and what is
    // kept is not written again (Yerly, 2026-10-08). One whose structure
    // cannot be followed is not given out, since what it holds cannot be told.
    let bytes = if one_of_its_own {
        bytes
    } else {
        match xlarge_platform::pictures::without_metadata(&bytes) {
            Ok(Some(kept)) => kept,
            Ok(None) => bytes,
            Err(err) => {
                tracing::warn!(id, code = %err.code, "a kept picture could not be followed, so it was not given out");
                return Err(AppError::not_found("files.not_found").into());
            }
        }
    };
    let name = if one_of_its_own {
        row.name.clone()
    } else {
        under_its_id(&id, &row.name)
    };
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, row.content_type),
            (axum::http::header::CONTENT_DISPOSITION, disposition(&name)),
            // The type the file was stored with is the type it is read as: a
            // browser that guessed would run a picture that is really a page.
            (
                axum::http::header::X_CONTENT_TYPE_OPTIONS,
                "nosniff".to_string(),
            ),
        ],
        bytes,
    )
        .into_response())
}

/// One byte range, or the whole file when the header is absent or not one
/// range (RFC 9110: a request that cannot be read is answered in full).
enum ByteRange {
    Whole,
    Part { start: usize, end: usize },
    Unsatisfiable,
}

fn byte_range(header: Option<&str>, len: usize) -> ByteRange {
    let Some(header) = header.map(str::trim).filter(|text| !text.is_empty()) else {
        return ByteRange::Whole;
    };
    let Some(spec) = header.strip_prefix("bytes=") else {
        return ByteRange::Whole;
    };
    if spec.contains(',') {
        return ByteRange::Whole;
    }
    if let Some(suffix) = spec.strip_prefix('-') {
        if suffix.is_empty() || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            return ByteRange::Whole;
        }
        let Ok(taken) = suffix.parse::<usize>() else {
            return ByteRange::Whole;
        };
        if taken == 0 || len == 0 {
            return ByteRange::Unsatisfiable;
        }
        return ByteRange::Part {
            start: len.saturating_sub(taken),
            end: len - 1,
        };
    }
    let Some((start_text, end_text)) = spec.split_once('-') else {
        return ByteRange::Whole;
    };
    if start_text.is_empty() || !start_text.bytes().all(|byte| byte.is_ascii_digit()) {
        return ByteRange::Whole;
    }
    let Ok(start) = start_text.parse::<usize>() else {
        return ByteRange::Whole;
    };
    if start >= len {
        return ByteRange::Unsatisfiable;
    }
    let end = if end_text.is_empty() {
        len - 1
    } else if !end_text.bytes().all(|byte| byte.is_ascii_digit()) {
        return ByteRange::Whole;
    } else {
        match end_text.parse::<usize>() {
            Ok(end) => end.min(len.saturating_sub(1)),
            Err(_) => return ByteRange::Whole,
        }
    };
    if end < start {
        ByteRange::Unsatisfiable
    } else {
        ByteRange::Part { start, end }
    }
}

fn played(content_type: &str, name: &str, bytes: Vec<u8>, range: Option<&str>) -> Response {
    let len = bytes.len();
    let (status, content_range, body) = match byte_range(range, len) {
        ByteRange::Whole => (StatusCode::OK, None, bytes),
        ByteRange::Unsatisfiable => (
            StatusCode::RANGE_NOT_SATISFIABLE,
            Some(format!("bytes */{len}")),
            Vec::new(),
        ),
        ByteRange::Part { start, end } => {
            let body = bytes
                .get(start..=end)
                .map(<[u8]>::to_vec)
                .unwrap_or_default();
            (
                StatusCode::PARTIAL_CONTENT,
                Some(format!("bytes {start}-{end}/{len}")),
                body,
            )
        }
    };
    let mut headers = HeaderMap::new();
    let mut put = |name: HeaderName, value: String| {
        if let Ok(value) = axum::http::HeaderValue::from_str(&value) {
            headers.insert(name, value);
        }
    };
    put(axum::http::header::CONTENT_TYPE, content_type.to_string());
    put(
        axum::http::header::CONTENT_DISPOSITION,
        disposition_as(name, "inline"),
    );
    put(
        axum::http::header::X_CONTENT_TYPE_OPTIONS,
        "nosniff".to_string(),
    );
    put(axum::http::header::ACCEPT_RANGES, "bytes".to_string());
    if let Some(range) = content_range {
        put(axum::http::header::CONTENT_RANGE, range);
    }
    (status, headers, body).into_response()
}

/// A PDF or a video, in place, with one byte range (spec 168). Anything else
/// is not played; the ordinary download still hands it over as a file.
pub async fn play(
    State(api): State<Api>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let Opened {
        row,
        bytes,
        one_of_its_own,
    } = open_file(&api, &headers, &id).await?;
    if !product().plays_in_place(&row.content_type) {
        return Err(AppError::not_found("files.not_played").into());
    }
    let name = if one_of_its_own {
        row.name
    } else {
        under_its_id(&id, &row.name)
    };
    let range = headers
        .get(axum::http::header::RANGE)
        .and_then(|value| value.to_str().ok());
    Ok(played(&row.content_type, &name, bytes, range))
}

#[cfg(test)]
#[path = "byte_range_tests.rs"]
mod byte_range_tests;
