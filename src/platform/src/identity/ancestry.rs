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
    job: String,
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
         SELECT record::id(id) AS id, companies ?? [] AS companies,
            IF file = NONE OR file.company = NONE THEN NONE ELSE record::id(file.company) END AS company,
            array::concat(asked_before ?? recovered_askers ?? [], IF on_delivery = true THEN [] ELSE [started_by] END).map(|$one| record::id($one)) AS people
         FROM import_job WHERE cancelled = false;
         SELECT record::id(job) AS job, field FROM import_row
         WHERE state = 'unknown' AND code = 'imports.waits_approval' AND field != NONE;"
    ).await?.check()?;
    let requests: Vec<Request> = rows.take(0)?;
    let jobs: Vec<Job> = rows.take(1)?;
    let waiting: Vec<WaitingRow> = rows.take(2)?;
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
    let mut origins = BTreeMap::new();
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
        origins.insert(job.id.as_str(), (job, people));
    }
    let mut loads = BTreeMap::new();
    for row in &waiting {
        if let Some(origin) = origins.get(row.job.as_str()) {
            for id in row.field.split_whitespace() {
                loads.insert(id, origin);
            }
        }
    }
    for request in requests.iter().filter(|row| row.pending) {
        let path = ancestors(&parents, &request.id, &request.company);
        let mut people = Vec::new();
        // An import row keeps the first request even if that request
        // has been replaced or asked for another approval.
        for link in path.into_iter().chain([request]) {
            if let Some((job, origin)) = loads.get(link.id.as_str())
                && job.includes(&request.company)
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
    }
    Ok(())
}
