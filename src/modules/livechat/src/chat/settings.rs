use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{Settings, SettingsChange};

use super::bot::parse_bot;

pub fn settings_default() -> Settings {
    Settings {
        online: false,
        welcome: String::new(),
        offline_text: String::new(),
        bot: String::new(),
        version: 0,
    }
}

pub(super) fn company_row_id(company_id: &str) -> &str {
    company_id
}

pub async fn settings(handle: &Handle) -> Result<Settings> {
    let company_id = company::write_company(handle, None)?;
    settings_in(handle, &company_id).await
}

pub(super) async fn settings_in(handle: &Handle, company_id: &str) -> Result<Settings> {
    company::write_company(handle, Some(company_id))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT online, welcome, offline_text, bot, version
             FROM type::record('livechat_setting', $id)
             WHERE company = type::record('company', $company) {READ_AND}"
        ))
        .bind(("id", company_row_id(company_id)))
        .bind(("company", company_id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Settings> = found.take(0).map_err(AppError::from)?;
    Ok(row.unwrap_or_else(settings_default))
}

pub async fn set_settings(ctx: &Ctx, change: SettingsChange) -> Result<Settings> {
    let company_id = company::write_company(ctx.handle(), None)?;
    let id = company_row_id(&company_id);
    let current = settings_in(ctx.handle(), &company_id).await?;
    // A box that did not send a field keeps the stored words. An empty string
    // is a clear: the caller sent the field.
    let online = change.online.unwrap_or(current.online);
    let welcome = match change.welcome {
        Some(text) => words(Some(text), 500, "welcome")?,
        None => current.welcome,
    };
    let offline = match change.offline_text {
        Some(text) => words(Some(text), 1000, "offlineText")?,
        None => current.offline_text,
    };
    let bot = match change.bot {
        Some(text) => {
            let text = words(Some(text), 4000, "bot")?;
            parse_bot(&text)?;
            text
        }
        None => current.bot,
    };
    if change.version == 0 {
        ctx.handle()
            .guarded(
                "IF record::exists(type::record('livechat_setting', $id)) {
                     THROW '{\"code\":\"livechat.stale\",\"field\":\"version\"}'
                 };
                 CREATE type::record('livechat_setting', $id) SET
                     company = type::record('company', $company),
                     online = $online, welcome = $welcome, offline_text = $offline,
                     bot = $bot;",
            )
            .bind("id", id)
            .bind("company", &company_id)
            .bind("online", online)
            .bind("welcome", welcome)
            .bind("offline", offline)
            .bind("bot", bot)
            .run()
            .await?;
    } else {
        ctx.handle()
            .guarded(
                "LET $done = (UPDATE type::record('livechat_setting', $id)
                     SET online = $online, welcome = $welcome, offline_text = $offline,
                         bot = $bot, version = version + 1
                     WHERE version = $version AND company = type::record('company', $company)
                     RETURN VALUE record::id(id));
                 IF array::len($done) = 0 {
                     THROW '{\"code\":\"livechat.stale\",\"field\":\"version\"}'
                 };",
            )
            .bind("id", id)
            .bind("company", &company_id)
            .bind("online", online)
            .bind("welcome", welcome)
            .bind("offline", offline)
            .bind("bot", bot)
            .bind("version", change.version)
            .run()
            .await?;
    }
    settings_in(ctx.handle(), &company_id).await
}

fn words(text: Option<String>, most: usize, field: &str) -> Result<String> {
    let text = tidy(text).unwrap_or_default();
    if text.chars().count() > most {
        return Err(AppError::new("livechat.too_long").on_field(field));
    }
    Ok(text)
}

pub(super) fn an_address(text: &str) -> bool {
    let text = text.trim();
    text.len() <= 254
        && text.split_once('@').is_some_and(|(name, host)| {
            !name.is_empty() && host.contains('.') && !host.starts_with('.') && !host.ends_with('.')
        })
        && !text.contains(char::is_whitespace)
}

pub(super) fn checked_text(raw: &str, most: usize) -> Result<String> {
    let text = raw.trim();
    if text.is_empty() || text.chars().count() > most {
        return Err(AppError::new("livechat.say_something").on_field("text"));
    }
    Ok(text.to_string())
}
