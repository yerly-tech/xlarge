//! Link tracking, open and click recording, and bounce notes for campaign mail.

use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::mailing;

use super::{row, today};

/// The mail-safe body with every http link pointed at this server's click
/// route and the invisible pixel that records an open (gap B43). The recipient
/// secret is the one the withdrawal link already carries; a link is named by
/// the digest of its address, so the click route can only move to a link this
/// campaign really holds.
pub async fn tracked_body(
    handle: &Handle,
    campaign: &str,
    body: &str,
    base: &str,
    token: &str,
) -> Result<String> {
    let source = row(handle, campaign).await?;
    company::write_company(handle, Some(&source.company))?;
    let mut out = String::with_capacity(body.len() + 256);
    let mut rest = body;
    while let Some(at) = rest.find("href=\"") {
        let (before, after) = rest.split_at(at);
        out.push_str(before);
        let start = "href=\"".len();
        let Some(end) = after[start..].find('"') else {
            out.push_str(after);
            rest = "";
            break;
        };
        let url = &after[start..start + end];
        out.push_str("href=\"");
        match tracked_link(handle, campaign, &source.company, url, base, token).await? {
            Some(tracked) => out.push_str(&tracked),
            None => out.push_str(url),
        }
        out.push('"');
        rest = &after[start + end + 1..];
    }
    out.push_str(rest);
    out.push_str(&format!(
        "<img src=\"{base}/mail/open?t={token}\" width=\"1\" height=\"1\" alt=\"\" \
         style=\"display:none\" />"
    ));
    Ok(out)
}

async fn tracked_link(
    handle: &Handle,
    campaign: &str,
    company_id: &str,
    url: &str,
    base: &str,
    token: &str,
) -> Result<Option<String>> {
    company::write_company(handle, Some(company_id))?;
    let url = url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://"))
        || url.len() > 2000
        || url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '<' || c == '>')
    {
        return Ok(None);
    }
    let digest = xlarge_platform::identity::digest_of(url);
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM campaign_link
                    WHERE campaign = type::record('campaign', $campaign)
                      AND company = type::record('company', $company)
                      AND digest = $digest) = 0 {
                 CREATE campaign_link SET company = type::record('company', $company),
                     campaign = type::record('campaign', $campaign),
                     digest = $digest, url = $url;
             };",
        )
        .bind("campaign", campaign.to_string())
        .bind("company", company_id)
        .bind("digest", digest.clone())
        .bind("url", url.to_string())
        .run()
        .await?;
    Ok(Some(format!("{base}/mail/click?t={token}&l={digest}")))
}

/// An open recorded once a recipient. Answers whether this call counted one.
pub async fn opened(handle: &Handle, token: &str) -> Result<bool> {
    let digest = xlarge_platform::identity::digest_of(token.trim());
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "UPDATE campaign_recipient SET opened_at = time::now()
             WHERE token_hash = $digest AND opened_at IS NONE {READ_AND}
             RETURN VALUE record::id(id)"
        ))
        .bind(("digest", digest))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let counted: Vec<String> = found.take(0).map_err(AppError::from)?;
    let Some(id) = counted.into_iter().next() else {
        return Ok(false);
    };
    // The rate is `opened_at`. The trial counts `opened` and `opens_a` /
    // `opens_b`. One pixel has to move both, or the subject people opened
    // cannot win.
    crate::trial::count_open(handle, &id).await?;
    Ok(true)
}

/// A click recorded once a recipient, and the address it moves to. A link the
/// campaign does not hold answers nothing.
pub async fn clicked(handle: &Handle, token: &str, link: &str) -> Result<Option<String>> {
    let digest = xlarge_platform::identity::digest_of(token.trim());
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT record::id(campaign) AS campaign,
                    record::id(company ?? type::record('company', 'the')) AS company
             FROM campaign_recipient WHERE token_hash = $digest {READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("digest", digest.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let Some(campaign) = row["campaign"].as_str() else {
        return Ok(None);
    };
    let company_id = row["company"].as_str().unwrap_or("the");
    company::write_company(handle, Some(company_id))?;
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE url FROM campaign_link
             WHERE campaign = type::record('campaign', $id)
               AND company = type::record('company', $company)
               AND digest = $link {READ_AND} LIMIT 1"
        ))
        .bind(("id", campaign.to_string()))
        .bind(("company", company_id.to_string()))
        .bind(("link", link.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let urls: Vec<String> = found.take(0).map_err(AppError::from)?;
    let Some(url) = urls.into_iter().next() else {
        return Ok(None);
    };
    let counted = handle
        .guarded(format!(
            "UPDATE campaign_recipient
                 SET opened_at = IF opened_at IS NONE THEN time::now() ELSE opened_at END,
                     clicked_at = time::now()
             WHERE token_hash = $digest AND company = type::record('company', $company)
               AND clicked_at IS NONE {READ_AND};"
        ))
        .bind("digest", digest)
        .bind("company", company_id)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await;
    match counted {
        // Not counted while campaigns are read-only; the link still leads on.
        Err(err) if !err.is_read_only() => Err(err),
        _ => Ok(Some(url)),
    }
}

/// A bounce: a hard one marks the address, a soft one is counted. Answers
/// whether it was new to the campaign.
pub async fn note_bounce(
    ctx: &Ctx,
    campaign: Option<&str>,
    address: &str,
    hard: bool,
    why: Option<&str>,
) -> Result<bool> {
    mailing::record_bounce(ctx.handle(), campaign, address, hard, why, &today(ctx)).await
}
