//! Recover only links saved by the platform. A matching input, timestamp or
//! actor is never evidence that two writes belong together.
use crate::{db::Handle, error::Result};
use std::collections::{BTreeMap, BTreeSet};
use surrealdb::types::SurrealValue;

#[derive(SurrealValue)]
struct Request {
    id: String,
    company: String,
    people: Vec<String>,
    pending: bool,
    starts_job: bool,
    written: Option<String>,
}

#[derive(SurrealValue)]
struct Job {
    ancestry_after: Option<i64>,
    id: String,
    companies: Vec<String>,
    company: Option<String>,
    people: Vec<String>,
}

impl Job {
    fn includes(&self, company: &str) -> bool {
        if self.companies.is_empty() {
            self.company.as_deref().is_none_or(|only| only == company)
        } else {
            self.companies.iter().any(|one| one == company)
        }
    }
}

#[derive(SurrealValue)]
struct WaitingRow {
    n: i64,
    field: String,
}

/// Walk upwards first. Each level may itself have a list from version 119.
/// Re-asks repeat a direct asker, so keep the earliest occurrence.
fn ancestors<'a>(
    parents: &BTreeMap<&str, &'a Request>,
    id: &str,
    company: &str,
) -> Vec<&'a Request> {
    let mut path = Vec::new();
    let mut seen = BTreeSet::new();
    let mut here = id;
    while let Some(parent) = parents.get(here) {
        if parent.company != company || !seen.insert(parent.id.as_str()) {
            break;
        }
        path.push(*parent);
        here = &parent.id;
    }
    path.reverse();
    path
}

pub(super) async fn recover(handle: &Handle) -> Result<()> {
    // Identity migration runs on the whole tenant. Group the links by
    // company before adding any names, including for multi-row approvals.
    let mut rows = handle.conn().query(
        "SELECT record::id(id) AS id, record::id(company ?? company:the) AS company,
            array::concat(asked_before ?? recovered_askers ?? [], IF on_delivery = true THEN [] ELSE [requested_by] END).map(|$one| record::id($one)) AS people,
            (state = 'pending') AS pending, (ran = 'done') AS starts_job, written
         FROM approval_request WHERE (state = 'pending' AND asked_before = NONE AND recovered_askers = NONE)
            OR (state = 'approved' AND written != NONE AND
                (ran = 'waiting' OR (ran = 'done' AND subject = 'action:imports.start' AND action = 'imports.start')));
         SELECT record::id(id) AS id, ancestry_after, companies ?? [] AS companies,
            IF file = NONE OR file.company = NONE THEN NONE ELSE record::id(file.company) END AS company,
            array::concat(asked_before ?? recovered_askers ?? [], IF on_delivery = true THEN [] ELSE [started_by] END).map(|$one| record::id($one)) AS people
         FROM import_job WHERE cancelled = false AND (ancestry_after ?? 0) >= 0;"
    ).await?.check()?;
    let requests: Vec<Request> = rows.take(0)?;
    let jobs: Vec<Job> = rows.take(1)?;
    let mut parents = BTreeMap::new();
    let mut starts = BTreeMap::new();
    for request in &requests {
        for child in request
            .written
            .iter()
            .flat_map(|links| links.split_whitespace())
        {
            if request.starts_job {
                starts.insert(child, request);
            } else {
                parents.insert(child, request);
            }
        }
    }
    // A replacement can still be linked from the first request in the chain.
    // Keep only pending targets in memory, never the history of every import.
    let mut targets = BTreeMap::<&str, Vec<&Request>>::new();
    for request in requests.iter().filter(|r| r.pending) {
        for link in ancestors(&parents, &request.id, &request.company)
            .into_iter()
            .chain([request])
        {
            targets.entry(&link.id).or_default().push(request);
        }
    }
    for job in &jobs {
        let mut people = Vec::new();
        if let Some(start) = starts
            .get(job.id.as_str())
            .filter(|start| job.includes(&start.company))
        {
            for parent in ancestors(&parents, &start.id, &start.company) {
                people.extend_from_slice(&parent.people);
            }
            people.extend_from_slice(&start.people);
            handle.guarded(
                "UPDATE type::record('import_job', $id) SET
                    recovered_askers = array::distinct($people).map(|$one| type::record('app_user', $one))
                 WHERE asked_before = NONE AND recovered_askers = NONE AND cancelled = false AND file != NONE;"
            ).bind("id",&job.id).bind("people",&people).run().await?;
        }
        people.extend_from_slice(&job.people);
        if targets.is_empty() {
            continue;
        }
        // A row's id is its job and its number, so the cursor reads on from
        // the last one and needs no index of its own: one more column on the
        // index every workspace has is a rebuild of it. Text sorts after every
        // number, which ends the range at the job's last row. Checkpoint only
        // after all links on the page are durable. A replay is harmless.
        let mut after = job.ancestry_after.unwrap_or_default();
        loop {
            let page: Vec<WaitingRow> = handle
                .conn()
                .query(
                    "SELECT n, field FROM import_row:[$job, $after]>..[$job, '']
                 WHERE state = 'unknown' AND code = 'imports.waits_approval' AND field != NONE
                 ORDER BY n LIMIT 256",
                )
                .bind(("job", job.id.clone()))
                .bind(("after", after))
                .await?
                .take(0)?;
            for row in &page {
                for id in row.field.split_whitespace() {
                    for request in targets.get(id).into_iter().flatten() {
                        if job.includes(&request.company) {
                            save(handle, request, &parents, Some((id, &people))).await?;
                        }
                    }
                }
            }
            let next = if page.len() == 256 { page[255].n } else { -1 };
            handle
                .guarded(
                    "UPDATE type::record('import_job', $id) SET ancestry_after = $next
                 WHERE (ancestry_after ?? 0) = $after AND cancelled = false;",
                )
                .bind("id", &job.id)
                .bind("next", next)
                .bind("after", after)
                .run()
                .await?;
            if next < 0 {
                break;
            }
            after = next;
        }
    }
    for request in requests.iter().filter(|r| r.pending) {
        save(handle, request, &parents, None).await?;
    }
    Ok(())
}

async fn save(
    handle: &Handle,
    request: &Request,
    parents: &BTreeMap<&str, &Request>,
    load: Option<(&str, &[String])>,
) -> Result<()> {
    let mut people = Vec::new();
    for link in ancestors(parents, &request.id, &request.company)
        .into_iter()
        .chain([request])
    {
        if let Some((id, origin)) = load
            && link.id == id
        {
            people.extend_from_slice(origin);
        }
        if !link.pending {
            people.extend_from_slice(&link.people);
        }
    }
    if !people.is_empty() {
        handle.guarded(
                "UPDATE type::record('approval_request', $id) SET
                    recovered_askers = array::distinct($people).map(|$one| type::record('app_user', $one))
                 WHERE state = 'pending' AND asked_before = NONE AND recovered_askers = NONE
                    AND record::id(company ?? company:the) = $company;"
            ).bind("id",&request.id).bind("company",&request.company).bind("people",people).run().await?;
    }
    Ok(())
}
