//! The Central Bank's daily rates, from the address the workspace gives
//! (spec 023).
//!
//! Off until a workspace sets the address of the bank's daily XML; the
//! suggested one is shown and never called until it is set, and it is the
//! workspace's, not the server's — a destination the customer names is not a
//! phone home (ADR 0016). A daily job reads it through the egress guard and
//! records each currency the workspace offers at its forex buying rate, with
//! its selling rate beside it, for the bulletin's day, `source = 'tcmb'`.
//! A rate a person typed for that day is written over: the bank's is the one
//! an invoice must carry (docs/invariants.md 403).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::egress::Egress;
use xlarge_platform::error::{AppError, Result};

/// What the bank publishes every working day, shown as a suggestion.
pub const SUGGESTED: &str = "https://www.tcmb.gov.tr/kurlar/today.xml";

/// One currency of a bulletin: per one unit, as the bank lists some per a
/// hundred (the yen).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quoted {
    pub code: String,
    pub buying: Decimal,
    pub selling: Option<Decimal>,
}

/// A bulletin: its day and its rates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bulletin {
    pub day: String,
    pub rates: Vec<Quoted>,
}

/// The text between `<tag>` and `</tag>` in `xml`, from the start.
fn inside<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim())
}

/// The value of `name="…"` inside an opening tag.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let start = tag.find(&key)? + key.len();
    let end = tag[start..].find('"')? + start;
    Some(&tag[start..end])
}

/// The bank's XML read: the bulletin's day from `Tarih="03.10.2026"`, and
/// every currency with a forex buying rate. A currency with none (the bank
/// lists a few it does not trade) is left out; anything else that does not
/// read is refused whole rather than half kept.
pub fn read(xml: &str) -> Result<Bulletin> {
    let refused = || AppError::new("currency.central_bank_unreadable");
    let head_start = xml.find("<Tarih_Date").ok_or_else(refused)?;
    let head_end = xml[head_start..].find('>').ok_or_else(refused)? + head_start;
    let tarih = attribute(&xml[head_start..head_end], "Tarih").ok_or_else(refused)?;
    let day = chrono::NaiveDate::parse_from_str(tarih, "%d.%m.%Y")
        .map_err(|_| refused())?
        .to_string();
    let mut rates = Vec::new();
    let mut rest = &xml[head_end..];
    while let Some(at) = rest.find("<Currency ") {
        let block = &rest[at..];
        let tag_end = block.find('>').ok_or_else(refused)?;
        let end = block.find("</Currency>").ok_or_else(refused)?;
        let code = attribute(&block[..tag_end], "CurrencyCode")
            .ok_or_else(refused)?
            .trim()
            .to_ascii_uppercase();
        let body = &block[tag_end..end];
        let unit: Decimal = inside(body, "Unit")
            .unwrap_or("1")
            .parse()
            .map_err(|_| refused())?;
        let number = |tag: &str| -> Result<Option<Decimal>> {
            match inside(body, tag).filter(|text| !text.is_empty()) {
                None => Ok(None),
                Some(text) => text
                    .parse::<Decimal>()
                    .map(|value| Some(value / unit))
                    .map_err(|_| refused()),
            }
        };
        if unit > Decimal::ZERO
            && let Some(buying) = number("ForexBuying")?
        {
            rates.push(Quoted {
                code,
                buying: xlarge_platform::money::Rounding::HalfUp.apply(buying, 6),
                selling: number("ForexSelling")?
                    .map(|selling| xlarge_platform::money::Rounding::HalfUp.apply(selling, 6)),
            });
        }
        rest = &block[end..];
    }
    if rates.is_empty() {
        return Err(refused());
    }
    Ok(Bulletin { day, rates })
}

/// Where the bank's rates are read from, when the workspace has said.
#[derive(Debug, Clone, Default, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// The address set; none while reading is off.
    pub url: Option<String>,
    /// The bulletin last read, and when; what went wrong the last time:
    /// `unreachable` or `unreadable`.
    pub last_day: Option<String>,
    pub read_at: Option<String>,
    pub last_error: Option<String>,
    /// The bank's own address, shown, never called until it is set.
    #[serde(default)]
    pub suggested: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingSource {
    /// The address; empty turns reading off.
    #[serde(default)]
    pub url: Option<String>,
}

/// What one reading did.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fetched {
    /// Off: no address set, so nothing was called.
    pub off: bool,
    pub day: Option<String>,
    /// How many of the workspace's currencies took the bank's rate.
    pub written: usize,
}

pub async fn source(handle: &Handle) -> Result<Source> {
    let mut response = handle
        .conn()
        .query(
            "SELECT url, last_day, '' AS suggested,
                    IF read_at = NONE THEN NONE ELSE <string> read_at END AS read_at,
                    last_error
             FROM rate_source:tcmb",
        )
        .await
        .map_err(AppError::from)?;
    let found: Option<Source> = response.take(0).map_err(AppError::from)?;
    Ok(Source {
        suggested: SUGGESTED.to_string(),
        ..found.unwrap_or_default()
    })
}

/// The address set, after the egress guard has said it is one this server
/// may call; empty, reading is off.
pub async fn set_source(ctx: &Ctx, egress: &Egress, input: SettingSource) -> Result<Source> {
    let handle = ctx.handle();
    let url = match input
        .url
        .map(|url| url.trim().to_string())
        .filter(|url| !url.is_empty())
    {
        Some(url) => Some(egress.check(&url).await?.0),
        None => None,
    };
    handle
        .guarded("UPSERT rate_source:tcmb SET url = $url ?? NONE, set_by = $by, last_error = NONE;")
        .bind("url", url)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    source(handle).await
}

pub(crate) async fn check_base(ctx: &Ctx) -> Result<()> {
    // The bank's rates are lira for one of a currency: a workspace that keeps
    // its books in another has no use for them.
    if crate::actions::base_of(ctx).await? != "TRY" {
        return Err(AppError::new("currency.central_bank_needs_lira"));
    }
    Ok(())
}

/// Today's bulletin read, and each currency the workspace offers given the
/// bank's rate for its day. Nothing is called while no address is set; an
/// answer that does not read changes no rate and is kept as the last error.
pub async fn fetch(ctx: &Ctx, egress: &Egress) -> Result<Fetched> {
    let handle = ctx.handle();
    let Some(url) = source(handle).await?.url else {
        return Ok(Fetched {
            off: true,
            ..Fetched::default()
        });
    };
    check_base(ctx).await?;
    let read = match egress.call("GET", &url, Vec::new(), Vec::new()).await {
        Ok(answer) if answer.status == 200 => String::from_utf8(answer.body)
            .map_err(|_| AppError::new("currency.central_bank_unreadable"))
            .and_then(|text| read(&text)),
        Ok(answer) => {
            Err(AppError::new("currency.central_bank_unreachable").with("status", answer.status))
        }
        Err(err) => Err(err),
    };
    let bulletin = match read {
        Ok(bulletin) => bulletin,
        Err(err) => {
            let said = if err.code == "currency.central_bank_unreadable" {
                "unreadable"
            } else {
                "unreachable"
            };
            handle
                .guarded("UPDATE rate_source:tcmb SET last_error = $error, read_at = time::now();")
                .bind("error", said.to_string())
                .run()
                .await?;
            return Err(err);
        }
    };
    #[derive(Deserialize, SurrealValue)]
    struct Offered {
        id: String,
        code: String,
    }
    let codes: Vec<String> = bulletin
        .rates
        .iter()
        .map(|rate| rate.code.clone())
        .collect();
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, code FROM currency WHERE in_use = true AND code IN $codes AND code != 'TRY'")
        .bind(("codes", codes))
        .await
        .map_err(AppError::from)?;
    let offered: Vec<Offered> = response.take(0).map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = offered
        .iter()
        .filter_map(|currency| {
            bulletin
                .rates
                .iter()
                .find(|rate| rate.code == currency.code)
                .map(|rate| {
                    serde_json::json!({
                        "key": format!("{}_{}", currency.code, bulletin.day),
                        "currency": currency.id,
                        "rate": rate.buying.to_string(),
                        "selling": rate.selling.map(|selling| selling.to_string()),
                    })
                })
        })
        .collect();
    let written = rows.len();
    handle
        .guarded(
            "FOR $row IN $rows {
                 UPSERT type::record('exchange_rate', $row.key)
                     SET currency = type::record('currency', $row.currency), day = $day,
                         rate = <decimal> $row.rate,
                         selling = IF $row.selling = NONE OR $row.selling = NULL THEN NONE
                                   ELSE <decimal> $row.selling END,
                         source = 'tcmb', entered_by = 'tcmb';
             };
             UPDATE rate_source:tcmb SET last_day = $day, read_at = time::now(), last_error = NONE;",
        )
        .bind("rows", rows)
        .bind("day", bulletin.day.clone())
        .run()
        .await?;
    Ok(Fetched {
        off: false,
        day: Some(bulletin.day),
        written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<?xml-stylesheet type="text/xsl" href="isokur.xsl"?>
<Tarih_Date Tarih="02.10.2026" Date="10/02/2026"  Bulten_No="2026/188" >
	<Currency CrossOrder="0" Kod="USD" CurrencyCode="USD">
			<Unit>1</Unit>
			<Isim>ABD DOLARI</Isim>
			<CurrencyName>US DOLLAR</CurrencyName>
			<ForexBuying>41.6210</ForexBuying>
			<ForexSelling>41.6960</ForexSelling>
			<BanknoteBuying>41.5919</BanknoteBuying>
			<BanknoteSelling>41.7585</BanknoteSelling>
			<CrossRateUSD/>
			<CrossRateOther/>
		</Currency>
	<Currency CrossOrder="10" Kod="JPY" CurrencyCode="JPY">
			<Unit>100</Unit>
			<Isim>JAPON YENI</Isim>
			<CurrencyName>JAPENESE YEN</CurrencyName>
			<ForexBuying>28.1534</ForexBuying>
			<ForexSelling>28.3398</ForexSelling>
		</Currency>
	<Currency CrossOrder="20" Kod="XDR" CurrencyCode="XDR">
			<Unit>1</Unit>
			<Isim>OZEL CEKME HAKKI (SDR)                            </Isim>
			<CurrencyName>SPECIAL DRAWING RIGHT (SDR)                       </CurrencyName>
			<ForexBuying>56.8412</ForexBuying>
			<ForexSelling></ForexSelling>
		</Currency>
	<Currency CrossOrder="21" Kod="IRR" CurrencyCode="IRR">
			<Unit>1</Unit>
			<ForexBuying></ForexBuying>
			<ForexSelling></ForexSelling>
		</Currency>
</Tarih_Date>"#;

    #[test]
    fn a_bulletin_is_read_per_one_unit_at_six_places() {
        let read = read(SAMPLE).expect("a bulletin");
        assert_eq!(read.day, "2026-10-02");
        let codes: Vec<&str> = read.rates.iter().map(|rate| rate.code.as_str()).collect();
        assert_eq!(
            codes,
            ["USD", "JPY", "XDR"],
            "a currency with no forex rate is left out"
        );
        assert_eq!(read.rates[0].buying, "41.6210".parse::<Decimal>().unwrap());
        assert_eq!(read.rates[0].selling, Some("41.6960".parse().unwrap()));
        // The yen is listed per a hundred.
        assert_eq!(read.rates[1].buying, "0.281534".parse::<Decimal>().unwrap());
        assert_eq!(read.rates[2].selling, None);
    }

    #[test]
    fn what_does_not_read_is_refused_whole() {
        for broken in [
            "",
            "<html>not the bank</html>",
            r#"<Tarih_Date Tarih="2026-10-02"><Currency CurrencyCode="USD"><ForexBuying>1</ForexBuying></Currency></Tarih_Date>"#,
            r#"<Tarih_Date Tarih="02.10.2026"><Currency CurrencyCode="USD"><ForexBuying>a lot</ForexBuying></Currency></Tarih_Date>"#,
            r#"<Tarih_Date Tarih="02.10.2026"></Tarih_Date>"#,
        ] {
            let err = read(broken).expect_err(broken);
            assert_eq!(err.code, "currency.central_bank_unreadable", "{broken}");
        }
    }
}
