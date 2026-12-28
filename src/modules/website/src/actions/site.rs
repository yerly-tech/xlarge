use xlarge_platform::site_host::Held;

use super::*;

/// The site, when somebody has saved one.
pub async fn site(hosts: &Hosts, handle: &Handle) -> Result<Option<Site>> {
    match stored(handle).await? {
        Some(row) => told(hosts, handle, row).await.map(Some),
        None => Ok(None),
    }
}

async fn stored(handle: &Handle) -> Result<Option<Site>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {SITE_FIELDS} FROM type::record('site', 'site')"
        ))
        .await
        .map_err(AppError::from)?;
    let row: Option<Site> = response.take(0).map_err(AppError::from)?;
    Ok(row)
}

/// What the platform knows of the row's domain. The row's own
/// `domain_verified` was once a caller's word, so it is not read.
async fn told(hosts: &Hosts, handle: &Handle, mut row: Site) -> Result<Site> {
    row.domain_verified = false;
    if let Some(host) = &row.domain {
        row.domain_verified = hosts.held(host).await? == Held::Here;
        if !row.domain_verified {
            row.domain_record = Some(record_of(handle, hosts.tenant(), host));
        }
    }
    Ok(row)
}

/// The record that proves a host is this workspace's. Its value is this
/// server's own for that workspace and host, so no other record proves it.
fn record_of(handle: &Handle, tenant: &TenantId, host: &str) -> DomainRecord {
    let digest = handle.keyed_digest("website.domain", &format!("{}\0{host}", tenant.as_str()));
    DomainRecord {
        name: format!("_xlarge-site.{host}"),
        value: format!("xlarge-site={digest}"),
    }
}

/// How a save finds its domain.
#[derive(PartialEq)]
enum Proof {
    Missing,
    Held,
    /// Seen and claimed by this save.
    New,
}

/// Whether the host is this workspace's: held already, or its record is in
/// DNS now. A host another workspace holds is refused.
async fn prove(hosts: &Hosts, handle: &Handle, host: &str) -> Result<Proof> {
    match hosts.held(host).await? {
        Held::Here => return Ok(Proof::Held),
        Held::Elsewhere => return Err(AppError::new("site_host.taken").on_field("domain")),
        Held::Free => {}
    }
    let record = record_of(handle, hosts.tenant(), host);
    if !xlarge_platform::dns_txt::carries(&record.name, &record.value).await {
        return Ok(Proof::Missing);
    }
    hosts.claim(host).await?;
    Ok(Proof::New)
}

/// Save the site. Naming a domain looks for its proof; until it is there the
/// domain is kept and is not a site host.
///
/// The host index is the platform's (`site_host`). This module does not
/// write that table itself.
pub async fn save_site(hosts: &Hosts, handle: &Handle, change: SiteChange) -> Result<Site> {
    if let Some(theme) = change.theme.as_deref()
        && !matches!(theme, "default" | "paper" | "night")
    {
        return Err(AppError::new("website.bad_theme").on_field("theme"));
    }
    let theme = change
        .theme
        .clone()
        .unwrap_or_else(|| "default".to_string());
    let set_domain = change.domain.is_some();
    let domain = match change.domain.clone() {
        Some(Some(raw)) => Some(host_of(&raw)?),
        _ => None,
    };
    if let Some(Some(icon)) = change.favicon.as_ref() {
        crate::parity::favicon_path(icon)?;
    }
    if let Some(Some(code)) = change.head_code.as_ref() {
        crate::parity::safe_snippet(code)?;
    }
    if let Some(Some(code)) = change.footer_code.as_ref() {
        crate::parity::safe_snippet(code)?;
    }
    let before = stored(handle).await?;
    if let Some(row) = &before
        && change.version.unwrap_or(0) != row.version
    {
        return Err(stale_or_gone(&row.id));
    }
    let proof = match &domain {
        Some(host) => prove(hosts, handle, host).await?,
        None => Proof::Missing,
    };
    let verified = proof != Proof::Missing;
    let written = match &before {
        None => create_site(handle, &change, domain.clone(), verified, &theme).await,
        Some(row) => {
            update_site(
                handle,
                &change,
                domain.clone(),
                set_domain,
                verified,
                &theme,
                row.version,
            )
            .await
        }
    };
    let saved = match written {
        Ok(saved) => saved,
        Err(err) => {
            // A save that lost keeps no host, unless the one that won names it.
            if proof == Proof::New
                && let Some(host) = &domain
                && stored(handle).await?.and_then(|row| row.domain).as_ref() != Some(host)
            {
                hosts.forget(host).await?;
            }
            return Err(err);
        }
    };
    let old = before.and_then(|row| row.domain);
    if old.as_deref() != saved.domain.as_deref()
        && let Some(old) = old
    {
        hosts.forget(&old).await?;
    }
    told(hosts, handle, saved).await
}

async fn create_site(
    handle: &Handle,
    change: &SiteChange,
    domain: Option<String>,
    verified: bool,
    theme: &str,
) -> Result<Site> {
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('site', 'site')
             SET title = $title, description = $description, domain = $domain,
                 domain_verified = $verified, theme = $theme,
                 cookies_bar = $cookies, favicon = $favicon,
                 head_code = $head, footer_code = $footer
             RETURN {SITE_FIELDS}"
        ))
        .bind(("title", change.title.trim().to_string()))
        .bind(("description", change.description.clone().flatten()))
        .bind(("domain", domain))
        .bind(("verified", verified))
        .bind(("theme", theme.to_string()))
        .bind(("cookies", change.cookies_bar.unwrap_or(false)))
        .bind(("favicon", stored_favicon(change)))
        .bind(("head", stored_snippet(change.head_code.as_ref())))
        .bind(("footer", stored_snippet(change.footer_code.as_ref())))
        .await
        .map_err(AppError::from)?;
    // Two first saves can both see an empty site. The second editor is
    // stale just as if another editor had advanced an existing version.
    let row: Option<Site> = response
        .take(0)
        .map_err(|err| match err.already_exists_details() {
            Some(surrealdb::types::AlreadyExistsError::Record { id }) if id == "site:site" => {
                stale_or_gone("site")
            }
            _ => AppError::from(err),
        })?;
    row.ok_or_else(|| AppError::internal("website.not_created"))
}

async fn update_site(
    handle: &Handle,
    change: &SiteChange,
    domain: Option<String>,
    set_domain: bool,
    verified: bool,
    theme: &str,
    version: i64,
) -> Result<Site> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('site', 'site')
             SET title = $title,
                 description = IF $set_description THEN $description ELSE description END,
                 domain = IF $set_domain THEN $domain ELSE domain END,
                 domain_verified = IF $set_domain THEN $verified ELSE domain_verified END,
                 theme = IF $set_theme THEN $theme ELSE theme END,
                 cookies_bar = IF $set_cookies THEN $cookies ELSE cookies_bar END,
                 favicon = IF $set_favicon THEN $favicon ELSE favicon END,
                 head_code = IF $set_head THEN $head ELSE head_code END,
                 footer_code = IF $set_footer THEN $footer ELSE footer_code END,
                 version = version + 1
             WHERE version = $version
             RETURN {SITE_FIELDS}"
        ))
        .bind(("version", version))
        .bind(("title", change.title.trim().to_string()))
        .bind(("set_description", change.description.is_some()))
        .bind(("description", change.description.clone().flatten()))
        .bind(("set_domain", set_domain))
        .bind(("domain", domain))
        .bind(("verified", verified))
        .bind(("set_theme", change.theme.is_some()))
        .bind(("theme", theme.to_string()))
        .bind(("set_cookies", change.cookies_bar.is_some()))
        .bind(("cookies", change.cookies_bar.unwrap_or(false)))
        .bind(("set_favicon", change.favicon.is_some()))
        .bind(("favicon", stored_favicon(change)))
        .bind(("set_head", change.head_code.is_some()))
        .bind(("head", stored_snippet(change.head_code.as_ref())))
        .bind(("set_footer", change.footer_code.is_some()))
        .bind(("footer", stored_snippet(change.footer_code.as_ref())))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Site> = response.take(0).map_err(AppError::from)?;
    rows.into_iter().next().ok_or_else(|| stale_or_gone("site"))
}

fn stored_favicon(change: &SiteChange) -> Option<String> {
    match change.favicon.as_ref() {
        Some(Some(raw)) => crate::parity::favicon_path(raw).ok().flatten(),
        _ => None,
    }
}

fn stored_snippet(raw: Option<&Option<String>>) -> Option<String> {
    match raw {
        Some(Some(text)) => crate::parity::safe_snippet(text).ok().flatten(),
        _ => None,
    }
}

/// A custom domain: a hostname, nothing else.
fn host_of(raw: &str) -> Result<String> {
    let host = raw.trim().trim_matches('.').to_ascii_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    let ok = host.len() <= 253
        && labels.len() >= 2
        && !host.contains(':')
        && !host.contains('/')
        && !host.contains(' ')
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        });
    if ok {
        Ok(host)
    } else {
        Err(AppError::new("website.bad_domain").on_field("domain"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::clock::Clock;
    use xlarge_platform::db::{Db, TenantId};

    #[tokio::test]
    async fn two_first_saves_leave_the_winner_intact() -> Result<()> {
        let db = Db::in_memory()
            .await?
            .with_clock(Clock::fixed("2026-12-27T21:05:00Z").expect("an instant"));
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        xlarge_platform::identity::migrate(&handle).await?;
        crate::migrate(&handle).await?;

        // Both editors read an empty site. Run their inserts in a known order.
        let mut change = SiteChange {
            title: "First".into(),
            ..SiteChange::default()
        };
        create_site(&handle, &change, None, false, "default").await?;
        change.title = "Second".into();
        let lost = create_site(&handle, &change, None, false, "default")
            .await
            .expect_err("lost the race");
        assert_eq!(lost.code, "website.stale");
        assert_eq!(stored(&handle).await?.expect("site").title, "First");
        Ok(())
    }
}
