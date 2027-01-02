//! Disposable checkpoints for the stock value report. A checkpoint only
//! advances when the stock_cost rows still have the revisions we read.
use super::*;
use std::collections::BTreeMap;

#[derive(Deserialize, SurrealValue)]
struct Saved {
    company: String,
    product: String,
    revision: String,
    pending: Option<bool>,
    checked: Option<String>,
    days: String,
}

#[derive(Default, Serialize, Deserialize, PartialEq)]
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

impl State {
    fn add(&mut self, days: &mut Days, line: Change) {
        let pool = self
            .pools
            .entry(line.variant.clone().unwrap_or_default())
            .or_default();
        let (value, fifo, unvalued) = pool.apply(&line);
        let sum = days
            .entry(line.day.unwrap_or_else(|| line.at.clone()))
            .or_default();
        sum.qty += line.qty;
        sum.value += value;
        sum.fifo += fifo;
        sum.unvalued += unvalued;
        self.through = Some(line.at);
    }
}

fn instant(at: &str) -> Result<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(at)
        .map_err(|_| AppError::internal("stock.value_task_failed"))
}

/// A write can start before another and commit after it. Only advance
/// through rows older than an hour on the same clock that stamped them.
/// A check replays the saved prefix independently, including FIFO layers.
async fn advance(
    handle: &Handle,
    key: &Key,
    revision: &str,
    days: &mut Days,
    check: bool,
) -> Result<bool> {
    let (company, product) = key;
    let mut response = handle
        .conn()
        .query(
            "SELECT days, layers, pending FROM stock_day WHERE company = type::record('company', $company)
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
        pending: Option<bool>,
    }
    let previous: Vec<Previous> = response.take(0)?;
    let mut state = State::default();
    if !check && let Some(prior) = previous.first().filter(|row| row.pending.is_some()) {
        *days = decode(&prior.days)?;
        state = decode(&prior.layers)?;
    }
    let (open, companies) = company::bound(handle);
    let timeout = xlarge_platform::db::read_timeout_clause();
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "LET $p = type::record('product', $product);
         LET $c = type::record('company', $company);
         LET $since = type::datetime($through);
         RETURN time::format(time::now() - 1h, '%+');
         SELECT record::id(product) AS product, $company AS company,
                IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant,
                time::format(at, '%+') AS at, moved_on AS day, qty, value, unvalued,
                on_hand_qty = 0dec AND on_hand_value = 0dec AS emptied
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
    let cutoff: Option<String> = response.take(3)?;
    let cutoff = instant(cutoff.as_deref().unwrap_or_default())?;
    let mut changes: Vec<Change> = response.take(4)?;
    changes.extend(response.take::<Vec<Change>>(5)?);
    changes.extend(response.take::<Vec<Change>>(6)?);
    changes.sort_by_cached_key(|line| chrono::DateTime::parse_from_rfc3339(&line.at).ok());
    let mut changes = changes.into_iter().peekable();
    let mut differs = false;
    if check && let Some(prior) = previous.first() {
        let saved = decode::<State>(&prior.layers).ok();
        let through = saved
            .as_ref()
            .and_then(|s| s.through.as_deref())
            .and_then(|at| instant(at).ok());
        while let Some(line) = changes.peek() {
            let at = instant(&line.at)?;
            if at >= cutoff || Some(at) > through {
                break;
            }
            state.add(days, changes.next().expect("peeked change"));
        }
        differs = saved.as_ref() != Some(&state)
            || decode::<Days>(&prior.days).as_ref().ok() != Some(days);
    }
    while let Some(line) = changes.peek() {
        if instant(&line.at)? >= cutoff {
            break;
        }
        state.add(days, changes.next().expect("peeked change"));
    }
    let pending = changes.peek().is_some();
    let mut saved = handle
        .guarded(
            "LET $c = type::record('company', $company);
         LET $p = type::record('product', $product);
         LET $now = array::sort(SELECT VALUE (revision ?? 'old') FROM stock_cost
              WHERE (company ?? type::record('company','the')) = $c AND product = $p);
         IF $now = $revisions {
             UPSERT type::record('stock_day', [$c,$p]) SET company = $c, product = $p,
                 revision = $revision, days = $days, layers = $layers, pending = $pending,
                 checked = IF $check AND !$pending THEN $revision ELSE NONE END;
         };
         RETURN $now = $revisions;",
        )
        .bind("company", company)
        .bind("product", product)
        .bind("revision", revision)
        .bind("revisions", revision.split(',').collect::<Vec<_>>())
        .bind("check", check)
        .bind("pending", pending)
        .bind("days", encode(days)?)
        .bind("layers", encode(&state)?)
        .run()
        .await?;
    let committed: Option<bool> = saved.answer()?;
    for change in changes {
        state.add(days, change);
    }
    Ok(committed == Some(true) && differs)
}

async fn checkpoints(handle: &Handle) -> Result<HashMap<Key, Saved>> {
    let (open, companies) = company::bound(handle);
    let timeout = xlarge_platform::db::read_timeout_clause();
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(company) AS company, record::id(product) AS product, revision, days, pending, checked
         FROM stock_day WHERE {READ_IN} {timeout}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?
        .check()?;
    let saved: Vec<Saved> = response.take(0)?;
    Ok(saved
        .into_iter()
        .map(|s| ((s.company.clone(), s.product.clone()), s))
        .collect())
}

fn revisions(held: &[Held]) -> impl Iterator<Item = (Key, String)> {
    let mut revisions = HashMap::<Key, Vec<String>>::new();
    for item in held {
        revisions
            .entry((item.company.clone(), item.product.clone()))
            .or_default()
            .push(item.revision.clone().unwrap_or_else(|| "old".to_string()));
    }
    revisions.into_iter().map(|(key, mut versions)| {
        versions.sort();
        (key, versions.join(","))
    })
}

pub(super) async fn read(
    handle: &Handle,
    held: &[Held],
    end: &str,
    midnight: chrono::DateTime<chrono::Utc>,
    upgrade: bool,
) -> Result<Option<HashMap<Key, Amounts>>> {
    let mut saved = checkpoints(handle).await?;
    // Unversioned rows can also be read during import before backfill.
    if !upgrade && saved.is_empty() && held.iter().all(|h| h.revision.is_none()) {
        return Ok(None);
    }
    let mut sums = HashMap::new();
    for (key, revision) in revisions(held) {
        let prior = saved.remove(&key);
        let mut days = Days::new();
        if let Some(prior) = prior
            && prior.revision == revision
            && prior.pending == Some(false)
        {
            days = decode(&prior.days)?;
        } else {
            advance(handle, &key, &revision, &mut days, false).await?;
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
        .company_read()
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

/// Verify products that moved since the last complete check. Comparing
/// revisions also catches old dates entered since a missed or delayed job.
pub(crate) async fn check(ctx: &xlarge_platform::context::Ctx) -> Result<usize> {
    use xlarge_platform::audit;
    let handle = ctx.handle();
    let held = products(handle).await?;
    let saved = checkpoints(handle).await?;
    let mut rebuilt = 0;
    // One product that cannot be compared does not keep the others from it.
    let mut failed = None;
    for (key, revision) in revisions(&held) {
        if saved.get(&key).and_then(|s| s.checked.as_deref()) == Some(&revision) {
            continue;
        }
        match advance(handle, &key, &revision, &mut Days::new(), true).await {
            Ok(true) => {}
            Ok(false) => continue,
            Err(err) => {
                failed.get_or_insert(err);
                continue;
            }
        }
        let sku = held
            .iter()
            .find(|h| h.company == key.0 && h.product == key.1)
            .and_then(|h| h.sku.as_deref())
            .unwrap_or(&key.1);
        let after = serde_json::json!({"company":key.0,"sku":sku,"day":ctx.today().to_string()});
        audit::write(
            handle,
            audit::Record {
                tenant: ctx.tenant().as_str(),
                principal: ctx.principal(),
                action: "stock.rebuilt_days",
                input: None,
                before: None,
                subject: None,
                after: Some(after),
            },
        )
        .await?;
        rebuilt += 1;
    }
    failed.map_or(Ok(rebuilt), Err)
}
