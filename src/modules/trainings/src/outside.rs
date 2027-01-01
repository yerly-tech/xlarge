//! A published course on the public site (spec 179).
//!
//! An outside learner signs up with an e-mail. They are not a staff card and
//! they are not enrolled. A free course opens at once. A priced course opens
//! when its pay-link payment is done, or when a bank transfer is chosen. The
//! price is whole minor units of the workspace's currency. Progress is one row
//! per lesson, kept.

use serde::Serialize;
use surrealdb::types::SurrealValue;
use xlarge_module_payment::published::Payer;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::i18n::say_from;

mod learners;
mod page;
mod quiz;
mod render;
mod seats;

pub use learners::{
    CODE_WINDOW, CODES_PER_ADDRESS, issue_session, learner_id, prove, request_code, sign_up,
    sign_up_named,
};
pub use page::{by_code, page};
pub use quiz::{certificate_by_code, certificate_for, certificate_pdf, quiz_of, rename, take_quiz};
pub use render::{html, verify_html};
pub use seats::{admit_paid, join, mark, noted, pay, settle};

/// What an administrator sends to open a published course on the site.
/// An omitted price is free. A price is whole minor units of the workspace's
/// currency, as `payment` counts it.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutsideOffer {
    pub course: String,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub price_kurus: Option<i64>,
}

/// The offer as it was written.
#[derive(Debug, Clone, Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub id: String,
    pub course: String,
    pub price_kurus: Option<i64>,
    pub open: bool,
    pub version: i64,
}

/// An outside learner. The e-mail is theirs.
#[derive(Debug, Clone, Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Learner {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
}

/// A course the site lists.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicCourse {
    pub id: String,
    pub code: String,
    pub title: String,
    pub summary: String,
    pub price_kurus: Option<i64>,
}

/// Whether this learner may read the course.
#[derive(Debug, Clone)]
pub struct Seat {
    pub course: String,
    pub admitted: bool,
    pub payment: Option<String>,
}

/// What the site asks the pay link.
pub struct PayAsk {
    pub provider: String,
    pub payer: Option<Payer>,
    pub callback: Option<String>,
}

/// The pay link's answer. `page` is set when iyzico has a page to show.
#[derive(Debug, Clone)]
pub struct Paid {
    pub payment: String,
    pub link: String,
    pub state: String,
    pub provider: String,
    pub admitted: bool,
    pub page: Option<String>,
}

/// One lesson marked done. A second mark is this same row.
#[derive(Debug, Clone)]
pub struct Progress {
    pub id: String,
    pub lesson: String,
}

/// One lesson on the course page.
#[derive(Debug, Clone)]
pub struct LessonShown {
    pub id: String,
    pub title: String,
    pub body: Option<String>,
    pub done: bool,
}

/// One question of the course's quiz, as a learner sees it: the choices and
/// never which one is correct.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuizQuestion {
    pub id: String,
    pub position: i64,
    pub prompt: String,
    pub choices: Vec<String>,
}

/// The quiz of a published course, and this learner's last result on it.
#[derive(Debug, Clone)]
pub struct Quiz {
    pub revision: String,
    pub pass_mark: i64,
    pub questions: Vec<QuizQuestion>,
    /// The score of the sitting already handed in for this revision.
    pub score: Option<i64>,
    pub passed: bool,
    /// The verification code of the certificate a pass issued.
    pub certificate: Option<String>,
    /// False until the learner gives the name the certificate prints.
    pub named: bool,
}

/// What handing the quiz in answered.
#[derive(Debug, Clone)]
pub struct QuizOutcome {
    pub score: i64,
    pub passed: bool,
    pub certificate: Option<String>,
}

/// A certificate as a stranger may see it: only the name, the course and the
/// day. The code is the address it was found at, and the file's link.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CertificateShown {
    pub name: String,
    pub course: String,
    pub date: String,
    pub code: String,
}

/// The course page, when the code is a public course.
#[derive(Debug, Clone)]
pub struct CourseShown {
    pub refund: Option<xlarge_module_payment::published::Refund>,
    pub id: String,
    pub code: String,
    pub title: String,
    pub summary: String,
    pub price_kurus: Option<i64>,
    pub currency: String,
    /// How many places the currency has.
    pub places: u32,
    pub admitted: bool,
    pub signed_in: bool,
    pub lessons: Vec<LessonShown>,
    pub quiz: Option<Quiz>,
}

/// Who was mailed a code: what they typed, sent back with the code.
#[derive(Debug, Clone)]
pub struct Asked {
    pub email: String,
    pub name: Option<String>,
}

/// The catalogue, and one course when the address named one. `asked` is set
/// while a code is awaited, and the page then asks for it.
#[derive(Debug, Clone)]
pub struct Shown {
    pub courses: Vec<PublicCourse>,
    pub course: Option<CourseShown>,
    pub currency: String,
    /// How many places the currency has.
    pub places: u32,
    pub asked: Option<Asked>,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct Listed {
    id: String,
    code: String,
    title: String,
    summary: String,
    price_kurus: Option<i64>,
    archived: bool,
    live: bool,
    published: Option<String>,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct CourseFace {
    id: String,
    archived: bool,
    published: Option<String>,
    pass_mark: i64,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct SeatRow {
    id: String,
    admitted: bool,
    payment: Option<String>,
    provider: Option<String>,
    amount_kurus: i64,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct LessonFace {
    id: String,
    revision: String,
    course: String,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct LessonRow {
    id: String,
    title: String,
    body: Option<String>,
}

const PAYER_FIELDS: &[(&str, &str)] = &[
    ("payer_name", "trainings.outside.payer_name"),
    ("payer_surname", "trainings.outside.payer_surname"),
    ("payer_email", "trainings.outside.payer_email"),
    ("identity_number", "trainings.outside.identity"),
    ("payer_address", "trainings.outside.address"),
    ("payer_city", "trainings.outside.city"),
    ("payer_country", "trainings.outside.country"),
    ("payer_zip", "trainings.outside.zip"),
];

fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "trainings.admin")
}

fn bare(id: &str) -> String {
    let id = id.trim();
    id.rsplit(':').next().unwrap_or(id).to_string()
}

fn email_of(raw: &str) -> Result<String> {
    let text = raw.trim().to_string();
    let Some(at) = text.find('@') else {
        return Err(AppError::new("trainings.outside.email").on_field("email"));
    };
    if at == 0 || at + 1 >= text.len() || text.len() > 254 || text.contains(char::is_whitespace) {
        return Err(AppError::new("trainings.outside.email").on_field("email"));
    }
    Ok(text)
}

/// A link secret is 64 hex characters (`identity::new_link_secret`). A record
/// id is shorter, and it is not a bearer.
fn secret_ok(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The session secret carried by an `xl_learn` cookie. A record id is refused:
/// the door resolves this value by its digest.
pub fn learner_from(cookie: &str) -> Option<String> {
    for part in cookie.split(';') {
        let Some(value) = part.trim().strip_prefix("xl_learn=") else {
            continue;
        };
        let value = value.trim();
        if secret_ok(value) {
            return Some(value.to_string());
        }
    }
    None
}

/// The cookie the public site sets. `Secure` and the same lifetime as a
/// signed-in session (`identity::SESSION_DAYS`). The value is the secret,
/// never the learner's id.
pub fn learn_cookie(secret: &str) -> String {
    if !secret_ok(secret) {
        return clear_learn_cookie().to_string();
    }
    let max_age = xlarge_platform::identity::SESSION_DAYS * 24 * 60 * 60;
    format!("xl_learn={secret}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={max_age}")
}

/// Drop a cookie that is not a live session, including one that still holds a
/// record id.
pub fn clear_learn_cookie() -> &'static str {
    "xl_learn=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0"
}

fn word(language: &str, code: &str) -> String {
    say_from(crate::dictionary, language, code, &[])
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Whole minor units of a currency that has `places`, as a visitor reads them.
fn money(minor: i64, currency: &str, places: u32) -> String {
    format!("{} {currency}", rust_decimal::Decimal::new(minor, places))
}

fn priced(price: Option<i64>) -> Result<(bool, i64)> {
    match price {
        Some(price) if price <= 0 => {
            Err(AppError::new("trainings.outside.price").on_field("priceKurus"))
        }
        Some(price) => Ok((true, price)),
        None => Ok((false, 0)),
    }
}

async fn currency_of(ctx: &Ctx) -> Result<String> {
    let tenant = xlarge_platform::tenant::get_by_handle(ctx).await?;
    let currency = tenant.base_currency.trim().to_ascii_uppercase();
    if currency.is_empty() {
        Ok("TRY".to_string())
    } else {
        Ok(currency)
    }
}

async fn course_face(handle: &Handle, course: &str) -> Result<CourseFace> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, archived, pass_mark,
                    IF published = NONE THEN NONE ELSE record::id(published) END AS published
             FROM ONLY type::record('course', $id)",
        )
        .bind(("id", bare(course)))
        .await
        .map_err(AppError::from)?;
    let found: Option<CourseFace> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("trainings.no_such_course").on_field("course"))
}

async fn load_offer(handle: &Handle, course: &str) -> Result<Option<Offer>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(course) AS course, price_kurus, open, version
             FROM course_offer WHERE course = type::record('course', $course)",
        )
        .bind(("course", bare(course)))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Offer> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

async fn ready_offer(handle: &Handle, course: &str) -> Result<Offer> {
    let face = course_face(handle, course).await?;
    if face.archived {
        return Err(AppError::new("trainings.course_archived").on_field("course"));
    }
    if face.published.is_none() {
        return Err(AppError::new("trainings.course_not_published").on_field("course"));
    }
    let offer = load_offer(handle, &face.id)
        .await?
        .ok_or_else(|| AppError::new("trainings.outside.closed").on_field("course"))?;
    if !offer.open {
        return Err(AppError::new("trainings.outside.closed").on_field("course"));
    }
    Ok(offer)
}

/// Open a published course on the site. None is free. A price is whole kurus.
pub async fn offer(ctx: &Ctx, input: OutsideOffer) -> Result<Offer> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("trainings.admin_only"));
    }
    let face = course_face(ctx.handle(), &input.course).await?;
    if face.archived {
        return Err(AppError::new("trainings.course_archived").on_field("course"));
    }
    if face.published.is_none() {
        return Err(AppError::new("trainings.course_not_published").on_field("course"));
    }
    let (has_price, price) = priced(input.price_kurus)?;
    if let Some(existing) = load_offer(ctx.handle(), &face.id).await? {
        ctx.handle()
            .conn()
            .query(
                "LET $row = (UPDATE type::record('course_offer', $id) SET
                     open = true,
                     price_kurus = IF $priced THEN $price ELSE NONE END,
                     version = version + 1
                 WHERE version = $version RETURN VALUE id);
                 IF array::len($row) = 0 { THROW '{\"code\":\"trainings.stale\",\"field\":\"version\"}' };",
            )
            .bind(("id", existing.id))
            .bind(("priced", has_price))
            .bind(("price", price))
            .bind(("version", existing.version))
            .await
            .map_err(AppError::from)
            .and_then(|response| response.check().map_err(AppError::from))?;
        return load_offer(ctx.handle(), &face.id)
            .await?
            .ok_or_else(|| AppError::not_found("trainings.no_such_course").on_field("course"));
    }
    let id = xlarge_platform::ids::new_id();
    let created = ctx
        .handle()
        .conn()
        .query(
            "CREATE type::record('course_offer', $id) SET
                 course = type::record('course', $course), open = true,
                 price_kurus = IF $priced THEN $price ELSE NONE END",
        )
        .bind(("id", id))
        .bind(("course", face.id.clone()))
        .bind(("priced", has_price))
        .bind(("price", price))
        .await
        .map_err(AppError::from)
        .and_then(|response| response.check().map_err(AppError::from));
    if let Err(err) = created
        && err.code != "db.duplicate"
    {
        return Err(err);
    }
    load_offer(ctx.handle(), &face.id)
        .await?
        .ok_or_else(|| AppError::not_found("trainings.no_such_course").on_field("course"))
}
