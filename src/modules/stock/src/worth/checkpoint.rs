//! Disposable checkpoints for the stock value report. A checkpoint only
//! advances when the stock_cost rows still have the revisions we read.
use super::*;
use std::collections::BTreeMap;

#[derive(Deserialize, SurrealValue)]
struct Saved {
    company: String,
    product: String,
    revision: String,
    days: String,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    pools: HashMap<String, Pool>,
    through: Option<String>,
}

type Days = BTreeMap<String, Amounts>;
type Key = (String, String);

fn decode<T: serde::de::DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|_| AppError::internal("stock.value_task_failed"))
}

fn encode<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| AppError::internal("stock.value_task_failed"))
}

/// One product, all its variants. The wall is checked before this call as
/// well as on the source rows. The checkpoint never writes to a source.
async fn advance(handle: &Handle, key: &Key, revision: &str, days: &mut Days) -> Result<()> {
    let (company, product) = key;
    let mut response = handle
        .conn()
        .query(
            "SELECT days, layers FROM stock_day WHERE company = type::record('company', $company)
             AND product = type::record('product', $product) LIMIT 1",
        )
        .bind(("company", company.clone()))
        .bind(("product", product.clone()))
        .await?
        .check()?;
    #[derive(Deserialize, SurrealValue)]
    struct Previous {
        days: String,
        layers: String,
    }
    let previous: Vec<Previous> = response.take(0)?;
    let mut state = State::default();
    if let Some(prior) = previous.first() {
        *days = decode(&prior.days)?;
        state = decode(&prior.layers)?;
    }
    let (open, companies) = company::bound(handle);
    let timeout = xlarge_platform::db::read_timeout_clause();
    let mut response = handle
        .conn()
        .query(format!(
            "LET $p = type::record('product', $product);
         LET $c = type::record('company', $company);
         LET $since = type::datetime($through);
         SELECT record::id(product) AS product, $company AS company,
                IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant,
                time::format(at, '%+') AS at, moved_on AS day, qty, value, unvalued
         FROM stock_move_cost WHERE product = $p AND at > $since
            AND (company ?? type::record('company','the')) = $c
            AND reason NOT IN ['transit','transfer'] {READ_AND} ORDER BY at,id {timeout};
         SELECT record::id(product) AS product, $company AS company,
                IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant,
                time::format(at, '%+') AS at, day, 0dec AS qty, value
         FROM stock_value_share WHERE product = $p AND at > $since AND value != 0dec
            AND (company ?? type::record('company','the')) = $c {READ_AND} {timeout};
         SELECT record::id(product) AS product, $company AS company,
                time::format(landed.posted_at ?? landed.at, '%+') AS at,
                landed.day AS day, 0dec AS qty,
                <decimal>amount / [1dec,10dec,100dec,1000dec,10000dec][landed.places ?? 2] AS value
         FROM stock_landed_cost_line WHERE product = $p AND landed.state = 'posted'
            AND (landed.posted_at ?? landed.at) > $since
            AND (landed.company ?? type::record('company','the')) = $c
            AND ($xl_open = true OR $company IN $xl_companies) {timeout};"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("company", company.clone()))
        .bind(("product", product.clone()))
        .bind((
            "through",
            state
                .through
                .clone()
                .unwrap_or_else(|| "0001-01-01T00:00:00Z".into()),
        ))
        .await?
        .check()?;
    let mut changes: Vec<Change> = response.take(3)?;
    changes.extend(response.take::<Vec<Change>>(4)?);
    changes.extend(response.take::<Vec<Change>>(5)?);
    changes.sort_by_cached_key(|line| chrono::DateTime::parse_from_rfc3339(&line.at).ok());
    for line in changes {
        let pool = state
            .pools
            .entry(line.variant.clone().unwrap_or_default())
            .or_default();
        let (fifo, unvalued) = pool.apply(&line);
        let day = line.day.unwrap_or_else(|| line.at.clone());
        let sum = days.entry(day).or_default();
        sum.qty += line.qty;
        sum.value += line.value;
        sum.fifo += fifo;
        sum.unvalued += unvalued;
        state.through = Some(line.at);
    }
    handle
        .guarded(
            "LET $c = type::record('company', $company);
         LET $p = type::record('product', $product);
         LET $now = array::sort(SELECT VALUE (revision ?? 'old') FROM stock_cost
              WHERE (company ?? type::record('company','the')) = $c AND product = $p);
         IF $now = $revisions {
             UPSERT type::record('stock_day', [$c,$p]) SET company = $c, product = $p,
                 revision = $revision, days = $days, layers = $layers;
         };",
        )
        .bind("company", company)
        .bind("product", product)
        .bind("revision", revision)
        .bind("revisions", revision.split(',').collect::<Vec<_>>())
        .bind("days", encode(days)?)
        .bind("layers", encode(&state)?)
        .run()
        .await?;
    Ok(())
}

pub(super) async fn read(
    handle: &Handle,
    held: &[Held],
    end: &str,
    midnight: chrono::DateTime<chrono::Utc>,
    upgrade: bool,
) -> Result<Option<HashMap<Key, Amounts>>> {
    let (open, companies) = company::bound(handle);
    let timeout = xlarge_platform::db::read_timeout_clause();
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(company) AS company, record::id(product) AS product, revision, days
         FROM stock_day WHERE {READ_IN} {timeout}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?
        .check()?;
    let saved: Vec<Saved> = response.take(0)?;
    // Unversioned rows can also be read during import before backfill.
    if !upgrade && saved.is_empty() && held.iter().all(|h| h.revision.is_none()) {
        return Ok(None);
    }
    let mut saved: HashMap<_, _> = saved
        .into_iter()
        .map(|s| ((s.company, s.product), (s.revision, s.days)))
        .collect();
    let mut revisions = HashMap::<Key, Vec<String>>::new();
    for item in held {
        revisions
            .entry((item.company.clone(), item.product.clone()))
            .or_default()
            .push(item.revision.clone().unwrap_or_else(|| "old".to_string()));
    }
    let mut sums = HashMap::new();
    for (key, mut versions) in revisions {
        versions.sort();
        let revision = versions.join(",");
        let prior = saved.remove(&key);
        let mut days: Days = match &prior {
            Some((_, text)) => decode(text)?,
            None => Days::new(),
        };
        if prior.is_none_or(|(old, _)| old != revision) {
            advance(handle, &key, &revision, &mut days).await?;
        }
        let mut sum = Amounts::default();
        for (day, delta) in days {
            let included = if day.len() == 10 {
                day.as_str() <= end
            } else {
                chrono::DateTime::parse_from_rfc3339(&day).is_ok_and(|at| at < midnight)
            };
            if included {
                sum.qty += delta.qty;
                sum.value += delta.value;
                sum.fifo += delta.fifo;
                sum.unvalued += delta.unvalued;
            }
        }
        sums.insert(key, sum);
    }
    Ok(Some(sums))
}

pub(super) async fn products(handle: &Handle) -> Result<Vec<Held>> {
    let (open, companies) = company::bound(handle);
    let timeout = xlarge_platform::db::read_timeout_clause();
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(product) AS product,
                record::id(company ?? type::record('company', 'the')) AS company,
                product.sku AS sku, product.name AS name, revision
         FROM stock_cost WHERE {READ_IN} {timeout};"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?
        .check()?;
    Ok(response.take(0)?)
}

pub(crate) async fn upgrade(handle: &Handle) -> Result<()> {
    let held = products(handle).await?;
    // One independently committed checkpoint per product. Already saved
    // products are skipped after a restart, including their FIFO queues.
    if !held.is_empty() {
        read(handle, &held, "", chrono::DateTime::UNIX_EPOCH, true).await?;
    }
    Ok(())
}
