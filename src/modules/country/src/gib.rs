//! GIB's UBL-TR code list V1.43, as the Turkish package carries it (spec 186).
//!
//! The file is the list: codes, names and tevkifat fractions, with the
//! version and the two dates. Nothing here is typed from memory. A later
//! list replaces the file whole, and `parse` still refuses any version or
//! dates other than `1.43`, dated `2026-07-27`, in force `2026-09-14`.
//! Accepting a new dated list is a separate decision.

use std::sync::OnceLock;
#[cfg(test)]
use std::sync::atomic::{AtomicU32, Ordering};

use rust_decimal::Decimal;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::ids;

const DATA: &str = include_str!("../data/gib-ubltr-1.43.txt");

/// One exemption code from a list the document titles as istisna.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exemption {
    /// `kismi`, `tam`, `otv`, `konaklama`, or `diger` for 555, which is no
    /// exemption: it goes on a line that has VAT.
    pub list: String,
    pub code: String,
    pub name: String,
}

/// One withholding code, and the fraction of VAT it withholds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Withholding {
    pub code: String,
    pub name: String,
    /// The list's own fraction, such as 4 and 10 for `4/10`.
    pub numerator: u32,
    pub denominator: u32,
    pub fraction: Decimal,
}

/// The dated list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GibList {
    pub version: String,
    /// The file's own date, `2026-07-27`.
    pub dated: String,
    /// The day the list took effect, `2026-09-14`.
    pub in_force: String,
    pub exemptions: Vec<Exemption>,
    pub withholdings: Vec<Withholding>,
}

/// The compiled list. A file that does not parse is a build error the test
/// names; reaching it here means that test was not run.
pub fn list() -> &'static GibList {
    static PARSED: OnceLock<GibList> = OnceLock::new();
    PARSED.get_or_init(|| {
        parse(DATA)
            .unwrap_or_else(|error| panic!("the GIB list compiled into the package: {error}"))
    })
}

/// The list's own words for a code, for the file of an issued invoice. The
/// host wires it into invoice's question (ADR 0050).
pub struct Names;

/// The one instance the host wires.
pub static NAMES: Names = Names;

impl xlarge_module_invoice::published::ExemptionList for Names {
    fn name_of(&self, code: &str) -> Option<String> {
        list()
            .exemptions
            .iter()
            .find(|row| row.code == code)
            .map(|row| row.name.clone())
    }
}

/// Read the file. A bad line names its number.
pub fn parse(data: &str) -> std::result::Result<GibList, String> {
    let mut version = None;
    let mut dated = None;
    let mut in_force = None;
    let mut exemptions = Vec::new();
    let mut withholdings = Vec::new();
    for (index, raw) in data.lines().enumerate() {
        let line_no = index + 1;
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('#') {
            let rest = rest.trim();
            if let Some(value) = rest.strip_prefix("version:") {
                version = Some(value.trim().to_string());
            } else if let Some(value) = rest.strip_prefix("dated:") {
                dated = Some(value.trim().to_string());
            } else if let Some(value) = rest.strip_prefix("in_force:") {
                in_force = Some(value.trim().to_string());
            }
            continue;
        }
        let mut parts = line.splitn(4, '|');
        let kind = parts.next().unwrap_or("");
        let second = parts.next().unwrap_or("");
        let code = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("");
        if code.is_empty() || name.is_empty() {
            return Err(format!("line {line_no}: a code and a name"));
        }
        match kind {
            "istisna" => {
                if !matches!(second, "kismi" | "tam" | "otv" | "konaklama" | "diger") {
                    return Err(format!("line {line_no}: unknown istisna list"));
                }
                if exemptions
                    .iter()
                    .any(|row: &Exemption| row.list == second && row.code == code)
                {
                    return Err(format!("line {line_no}: {code} is already in {second}"));
                }
                exemptions.push(Exemption {
                    list: second.to_string(),
                    code: code.to_string(),
                    name: name.to_string(),
                });
            }
            "tevkifat" => {
                let fraction = fraction_of(second)
                    .ok_or_else(|| format!("line {line_no}: fraction {second}"))?;
                if withholdings
                    .iter()
                    .any(|row: &Withholding| row.code == code)
                {
                    return Err(format!("line {line_no}: {code} is already a tevkifat code"));
                }
                withholdings.push(Withholding {
                    code: code.to_string(),
                    name: name.to_string(),
                    numerator: fraction.0,
                    denominator: fraction.1,
                    fraction: fraction.2,
                });
            }
            _ => return Err(format!("line {line_no}: unknown kind")),
        }
    }
    let version = version.ok_or("the list has no version")?;
    let dated = dated.ok_or("the list has no date")?;
    let in_force = in_force.ok_or("the list has no in-force day")?;
    if version != "1.43" || dated != "2026-07-27" || in_force != "2026-09-14" {
        return Err(format!(
            "unexpected list identity {version} {dated} {in_force}"
        ));
    }
    Ok(GibList {
        version,
        dated,
        in_force,
        exemptions,
        withholdings,
    })
}

/// `4/10` as a whole fraction, and the decimal the withholding table stores.
fn fraction_of(text: &str) -> Option<(u32, u32, Decimal)> {
    let (num, den) = text.split_once('/')?;
    let numerator: u32 = num.parse().ok()?;
    let denominator: u32 = den.parse().ok()?;
    if denominator == 0 || numerator == 0 || numerator > denominator {
        return None;
    }
    let fraction = Decimal::from(numerator) / Decimal::from(denominator);
    Some((numerator, denominator, fraction))
}

/// How many following inserts skip the "already stored" read, so a test can
/// make the unique index the thing that refuses the row. Production loads
/// never set it.
#[cfg(test)]
static BLIND_INSERTS: AtomicU32 = AtomicU32::new(0);

#[cfg(test)]
pub(crate) fn insert_blindly(times: u32) {
    BLIND_INSERTS.store(times, Ordering::SeqCst);
}

#[cfg(test)]
fn take_blind() -> bool {
    let left = BLIND_INSERTS.load(Ordering::SeqCst);
    if left == 0 {
        return false;
    }
    BLIND_INSERTS.fetch_sub(1, Ordering::SeqCst);
    true
}

/// Copy the istisna rows into `country_exemption`. A code already there is
/// left as it is, so a second load adds nothing.
///
/// The read and the insert are one statement. Two loads at once can still
/// both pass that read; the unique index then refuses the loser, and that
/// refusal does not stop the rest of the list.
pub async fn load_exemptions(handle: &Handle) -> Result<usize> {
    let result = load_exemptions_once(handle).await;
    #[cfg(test)]
    BLIND_INSERTS.store(0, Ordering::SeqCst);
    result
}

async fn load_exemptions_once(handle: &Handle) -> Result<usize> {
    let list = list();
    let mut added = 0;
    for row in &list.exemptions {
        if insert_exemption(handle, list, row).await? {
            added += 1;
        }
    }
    Ok(added)
}

/// `true` when this call stored the code. A code the other load stored
/// between the read and the insert is `false`, not an error.
async fn insert_exemption(handle: &Handle, list: &GibList, row: &Exemption) -> Result<bool> {
    let blind = {
        #[cfg(test)]
        {
            take_blind()
        }
        #[cfg(not(test))]
        {
            false
        }
    };
    // The statement is a literal at the door. A local holding the same words
    // is invisible to the tenant-boundary scan, which only trusts a literal
    // or a name it has been told about.
    let pending = if blind {
        handle.guarded(
            "CREATE type::record('country_exemption', $id) SET
                 code = $code, name = $name, list = $list,
                 source_version = $version, source_dated = $dated,
                 source_in_force = $in_force;
             RETURN true;",
        )
    } else {
        handle.guarded(
            "LET $existing = (SELECT code FROM country_exemption
                 WHERE list = $list AND code = $code LIMIT 1);
             IF array::len($existing) = 0 {
                 CREATE type::record('country_exemption', $id) SET
                     code = $code, name = $name, list = $list,
                     source_version = $version, source_dated = $dated,
                     source_in_force = $in_force;
             };
             RETURN array::len($existing) = 0;",
        )
    };
    let committed = pending
        .bind("id", ids::new_id())
        .bind("code", row.code.clone())
        .bind("name", row.name.clone())
        .bind("list", row.list.clone())
        .bind("version", list.version.clone())
        .bind("dated", list.dated.clone())
        .bind("in_force", list.in_force.clone())
        .run()
        .await;
    match committed {
        Ok(mut committed) => committed
            .answer::<Option<bool>>()
            .map(|wrote| wrote.unwrap_or(false)),
        Err(err) if err.code == "db.duplicate" => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::error::AppError;

    #[test]
    fn the_file_is_v1_43_and_keeps_the_rows_the_list_prints() {
        let list = parse(DATA).expect("list");
        assert_eq!(list.version, "1.43");
        assert_eq!(list.dated, "2026-07-27");
        assert_eq!(list.in_force, "2026-09-14");
        assert_eq!(list.exemptions.len(), 96);
        assert_eq!(list.withholdings.len(), 52);

        let exemption = |which: &str, code: &str| {
            list.exemptions
                .iter()
                .find(|row| row.list == which && row.code == code)
                .map(|row| row.name.as_str())
        };
        // turkish-on-purpose: the rows are compared with the list's own words.
        assert_eq!(exemption("tam", "301"), Some("11/1-a Mal İhracatı"));
        assert_eq!(
            exemption("kismi", "233"),
            Some(
                "2942 Sayılı Kamulaştırma Kanunu Kapsamında Taşınmazların Kamulaştırmayı Yapan Devlet ve Kamu Tüzel Kişilerine Devri"
            )
        );
        // Page 11/22 of V1.43 still prints 339. A secondary note said the code
        // had left the list; this file follows the PDF, so the row is here.
        assert_eq!(
            exemption("tam", "339"),
            Some(
                "İmalat Sanayii ile Turizme Yönelik Yatırım Teşvik Belgesi Kapsamındaki İnşaat İşlerine İlişkin Teslim ve Hizmetler"
            )
        );
        // The list beside the exemptions, and the name an invoice's file takes.
        assert_eq!(
            exemption("diger", "555"),
            Some("KDV Oran Kontrolüne Tabi Olmayan Satışlar")
        );
        use xlarge_module_invoice::published::ExemptionList;
        assert_eq!(NAMES.name_of("301").as_deref(), Some("11/1-a Mal İhracatı"));
        assert_eq!(NAMES.name_of("999"), None);

        // turkish-on-purpose: the row is compared with the list's own words.
        let held = list
            .withholdings
            .iter()
            .find(|row| row.code == "601")
            .expect("601");
        assert_eq!(held.numerator, 4);
        assert_eq!(held.denominator, 10);
        assert_eq!(held.fraction, Decimal::new(4, 1));
        assert_eq!(
            held.name,
            "Yapim İşleri İle Bu İşlerle Birlikte İfa Edilen Mühendislik-Mimarlik Ve Etüt-Proje Hizmetleri"
        );
    }

    /// Replacing the file is not enough. `parse` accepts this one identity
    /// and refuses any other version or either date.
    #[test]
    fn parse_refuses_any_other_version_or_dates() {
        let other_version = DATA.replacen("# version: 1.43", "# version: 1.44", 1);
        let err = parse(&other_version).expect_err("another version");
        assert!(err.contains("unexpected list identity"), "{err}");

        let other_dated = DATA.replacen("# dated: 2026-07-27", "# dated: 2026-08-01", 1);
        let err = parse(&other_dated).expect_err("another file date");
        assert!(err.contains("unexpected list identity"), "{err}");

        let other_force = DATA.replacen("# in_force: 2026-09-14", "# in_force: 2026-10-01", 1);
        let err = parse(&other_force).expect_err("another in-force day");
        assert!(err.contains("unexpected list identity"), "{err}");
    }

    /// The read said the code was missing and the insert then lost to the
    /// unique index. That loss is not an error, and the codes after it are
    /// still stored. The name already stored stays.
    #[tokio::test]
    async fn a_blind_second_load_keeps_every_code_and_its_name() -> Result<()> {
        let db = xlarge_platform::db::Db::in_memory().await?;
        let handle = db
            .tenant(&xlarge_platform::db::TenantId::parse("listed")?)
            .await?;
        crate::migrate(&handle).await?;
        let list = list();
        assert_eq!(load_exemptions(&handle).await?, list.exemptions.len());
        insert_blindly(u32::MAX);
        assert_eq!(load_exemptions(&handle).await?, 0);

        let mut response = handle
            .conn()
            .query(
                "SELECT code FROM country_exemption;
                 SELECT VALUE name FROM country_exemption WHERE list = 'tam' AND code = '301'",
            )
            .await
            .map_err(AppError::from)?;
        let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
        let name: Option<String> = response.take(1).map_err(AppError::from)?;
        assert_eq!(rows.len(), list.exemptions.len());
        // turkish-on-purpose: the row is compared with the list's own words.
        assert_eq!(name.as_deref(), Some("11/1-a Mal İhracatı"));
        Ok(())
    }
}
