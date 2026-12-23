//! Who sees an import: a job is seen and handled only by people who may read
//! every company it loads into. Anyone else is told it does not exist.
#![cfg(test)]

use crate::company_reads_walks::only_in;
use crate::walk_helpers::*;
use serde_json::{Value, json};

const STATEMENT: &str = "account,day,amount,description\nMain,2026-09-30,100,EFT\n";

async fn call(who: &Ctx, action: &str, input: Value) -> Result<Value, AppError> {
    static REGISTRY: std::sync::LazyLock<Registry> =
        std::sync::LazyLock::new(|| modules::registry().unwrap());
    REGISTRY.call(who, action, input).await
}

/// Two companies, a person in each, and the owner, who reads both. Each
/// company has a bank account called Main.
async fn companies(server: &Fixture) -> (Ctx, Ctx, Ctx) {
    let owner = server.owner().await;
    let (status, added) = server
        .post(
            json!({"surfaceId": "", "action": "identity.add_company",
            "context": {"id": "north", "name": "Northern Holding"}}),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{added}");
    let both = Ctx::open(&server.db, &server.files, "acme", &owner)
        .await
        .unwrap();
    assert_eq!(both.companies().len(), 2);
    let the = only_in(server, "the").await;
    let north = only_in(server, "north").await;
    for (who, iban) in [
        (&the, "TR330006100519786457841326"),
        (&north, "DE89370400440532013000"),
    ] {
        call(
            who,
            "bank.add_account",
            json!({"name":"Main","bank":"Ziraat","iban":iban,"ledgerAccount":"102"}),
        )
        .await
        .unwrap();
    }
    (the, north, both)
}

async fn start(who: &Ctx, rows: &str) -> Result<Value, AppError> {
    call(
        who,
        "imports.start",
        json!({"action":"bank.add_line","rows":rows}),
    )
    .await
}

/// The ids a person finds in the history, every page of it, one job a page.
async fn listed(who: &Ctx) -> Vec<String> {
    let mut ids = vec![];
    let mut cursor: Option<String> = None;
    loop {
        let mut asking = json!({"limit": 1});
        if let Some(at) = &cursor {
            asking["cursor"] = json!(at);
        }
        let page = call(who, "imports.list", asking).await.unwrap();
        for row in page["rows"].as_array().unwrap() {
            ids.push(row["id"].as_str().unwrap().to_string());
        }
        match page["nextCursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => return ids,
        }
    }
}

/// The answer for an id nobody has, which is what another company's job is.
fn not_found(result: Result<Value, AppError>) {
    let error = result.unwrap_err();
    assert_eq!(error.code, "imports.not_found", "{error:?}");
    assert_eq!(error.status, 404);
}

fn id_of(job: &Value) -> String {
    job["id"].as_str().unwrap().to_string()
}

async fn file_of(server: &Fixture, job: &str) -> String {
    let handle = server.db.tenant_as_server(&server.tenant).await.unwrap();
    let files: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(file) FROM type::record('import_job', $id)")
        .bind(("id", job.to_string()))
        .await
        .unwrap()
        .take(0)
        .unwrap();
    files
        .into_iter()
        .next()
        .expect("the job still holds its file")
}

async fn files_listed(who: &Ctx) -> Vec<String> {
    let page = call(who, "files.list", json!({})).await.unwrap();
    page["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn another_companys_job_is_not_there() {
    let server = ready().await;
    let (the, north, both) = companies(&server).await;
    // One job over, with a row that did not go in and its file handed back;
    // one still waiting with its file.
    let over = call(
        &the,
        "imports.start",
        json!({"action":"bank.add_line", "partial": true, "language": "en",
               "rows": "account,day,amount,description\nMain,2026-09-30,100,EFT\nMain,not a day,5,Bad\n"}),
    )
    .await
    .unwrap();
    let done = call(&the, "imports.commit", json!({"id": over["id"]}))
        .await
        .unwrap();
    assert_eq!(
        (done["done"].as_i64(), done["failed"].as_i64()),
        (Some(1), Some(1)),
        "{done}"
    );
    let rejected = done["rejectedFile"]
        .as_str()
        .expect("a file handed back")
        .to_string();
    let waiting = start(&the, &STATEMENT.replace("EFT", "Rent"))
        .await
        .unwrap();
    let source = file_of(&server, &id_of(&waiting)).await;

    // The other company finds neither, on any page, nor anything under them.
    assert!(listed(&north).await.is_empty());
    let nobody = json!("01M2KZZZZZZZZZZZZZZZZZZZZZ");
    for job in [over["id"].clone(), waiting["id"].clone(), nobody] {
        not_found(call(&north, "imports.problems", json!({"job": job})).await);
        not_found(call(&north, "imports.rejected", json!({"job": job})).await);
        not_found(call(&north, "imports.commit", json!({"id": job})).await);
        not_found(call(&north, "imports.cancel", json!({"id": job})).await);
    }
    // Nor the files: the one handed back and the one still waiting.
    for file in [&rejected, &source] {
        let error = call(&north, "files.get", json!({"id": file}))
            .await
            .unwrap_err();
        assert_eq!(error.code, "files.not_found", "{error:?}");
    }
    let north_files = files_listed(&north).await;
    assert!(
        !north_files.contains(&rejected) && !north_files.contains(&source),
        "{north_files:?}"
    );

    // Its own company and the owner see both, and the waiting one still loads.
    for who in [&the, &both] {
        let ids = listed(who).await;
        assert!(
            ids.contains(&id_of(&over)) && ids.contains(&id_of(&waiting)),
            "{ids:?}"
        );
        let problems = call(who, "imports.problems", json!({"job": over["id"]}))
            .await
            .unwrap();
        assert_eq!(problems["rows"].as_array().unwrap().len(), 1, "{problems}");
        assert_eq!(problems["rejectedFile"], json!(rejected));
    }
    let the_files = files_listed(&the).await;
    assert!(
        the_files.contains(&rejected) && the_files.contains(&source),
        "{the_files:?}"
    );
    let loaded = call(&the, "imports.commit", json!({"id": waiting["id"]}))
        .await
        .unwrap();
    assert_eq!(loaded["done"], 1, "{loaded}");

    // The other way round too: north's job is north's, and so is the file
    // handed back when the owner, working in the first company, finishes it.
    let theirs = call(
        &north,
        "imports.start",
        json!({"action":"bank.add_line", "partial": true,
               "rows": "account,day,amount,description\nMain,2026-09-30,100,EFT\nMain,not a day,5,Bad\n"}),
    )
    .await
    .unwrap();
    assert_eq!(listed(&north).await, vec![id_of(&theirs)]);
    assert!(!listed(&the).await.contains(&id_of(&theirs)));
    not_found(call(&the, "imports.cancel", json!({"id": theirs["id"]})).await);
    assert!(listed(&both).await.contains(&id_of(&theirs)));
    let finished = call(&both, "imports.commit", json!({"id": theirs["id"]}))
        .await
        .unwrap();
    let handed = finished["rejectedFile"]
        .as_str()
        .expect("a file handed back")
        .to_string();
    assert!(files_listed(&north).await.contains(&handed));
    assert!(!files_listed(&the).await.contains(&handed));

    // The machine sees every job, as before.
    let machine = server.db.tenant_as_server(&server.tenant).await.unwrap();
    let all = xlarge_platform::import::list(&machine, &Default::default())
        .await
        .unwrap();
    assert_eq!(all["rows"].as_array().unwrap().len(), 3, "{all}");
    xlarge_platform::import::job(&machine, &id_of(&theirs))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_job_spanning_both_companies_is_only_for_who_reads_both() {
    let server = ready().await;
    let (the, north, both) = companies(&server).await;
    // The owner works in both, so their statement holds the file in both.
    let rows = STATEMENT.replace("Main", "DE89370400440532013000");
    let job = start(&both, &rows).await.unwrap();
    for who in [&the, &north] {
        assert!(!listed(who).await.contains(&id_of(&job)));
        not_found(call(who, "imports.commit", json!({"id": job["id"]})).await);
        // The same file again is still refused, without naming a job this
        // person may not read.
        let error = start(who, &rows).await.unwrap_err();
        assert_eq!(error.code, "imports.already_loaded");
        assert_eq!(error.status, 409);
        assert_eq!(error.params.get("job"), None, "{error:?}");
    }
    let error = start(&both, &rows).await.unwrap_err();
    assert_eq!(error.code, "imports.already_loaded");
    assert_eq!(error.params.get("job"), Some(&id_of(&job)));
    assert_eq!(
        call(&both, "imports.commit", json!({"id": job["id"]}))
            .await
            .unwrap()["done"],
        1
    );
}

#[tokio::test]
async fn shared_records_load_in_view_of_every_company() {
    let server = ready().await;
    let (the, north, _) = companies(&server).await;
    let input = json!({"action":"partners.create","rows":"code,name\nC-1,Deniz Su\n"});
    let job = call(&the, "imports.start", input.clone()).await.unwrap();
    // A partner belongs to no company: whoever may load one sees the job.
    assert!(listed(&north).await.contains(&id_of(&job)));
    call(&north, "imports.problems", json!({"job": job["id"]}))
        .await
        .unwrap();
    let done = call(&the, "imports.commit", json!({"id": job["id"]}))
        .await
        .unwrap();
    assert_eq!(done["done"], 1, "{done}");
    let error = call(&north, "imports.start", input).await.unwrap_err();
    assert_eq!(error.code, "imports.already_loaded");
    assert_eq!(error.params.get("job"), Some(&id_of(&job)));
}

#[tokio::test]
async fn a_mapping_is_remembered_only_from_a_job_one_may_read() {
    let server = ready().await;
    let (the, north, _) = companies(&server).await;
    let sheet = |amount: &str| format!("account,day,amount,note\nMain,2026-09-30,{amount},EFT\n");
    let first = call(
        &the,
        "imports.start",
        json!({"action":"bank.add_line","rows":sheet("100"),"mapping":{"note":"description"}}),
    )
    .await
    .unwrap();
    assert_eq!(first["mapping"]["note"], "description", "{first}");
    // North never told anybody what `note` is.
    let theirs = start(&north, &sheet("200")).await.unwrap();
    assert_eq!(theirs["mapping"].get("note"), None, "{theirs}");
    assert_eq!(theirs["ignored"], json!(["note"]), "{theirs}");
    // The company that did is reminded of it.
    let again = start(&the, &sheet("300")).await.unwrap();
    assert_eq!(again["mapping"]["note"], "description", "{again}");
}

/// Jobs written before a job kept its companies: what its claim says.
#[tokio::test]
async fn a_job_from_before_is_read_by_its_claim() {
    let server = ready().await;
    let (the, north, both) = companies(&server).await;
    let machine = server.db.tenant_as_server(&server.tenant).await.unwrap();
    let mut answer = machine
        .conn()
        .query(
            "LET $by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];
             CREATE import_job:north_only SET action = 'bank.add_line', file_name = 'a.csv',
                 checksum = 'aaa', mapping = {}, encoding = 'utf-8', started_by = $by,
                 claim = 'bank.add_line:aaa:north';
             CREATE import_job:everywhere SET action = 'bank.add_line', file_name = 'b.csv',
                 checksum = 'bbb', mapping = {}, encoding = 'utf-8', started_by = $by,
                 claim = 'bank.add_line:bbb';
             CREATE import_job:let_go SET action = 'bank.add_line', file_name = 'c.csv',
                 checksum = 'ccc', mapping = {}, encoding = 'utf-8', started_by = $by,
                 cancelled = true;
             CREATE import_job:partners SET action = 'partners.create', file_name = 'd.csv',
                 checksum = 'ddd', mapping = {}, encoding = 'utf-8', started_by = $by,
                 claim = 'partners.create:ddd';",
        )
        .await
        .unwrap();
    assert!(answer.take_errors().is_empty());
    let ids = |who| async move {
        let mut ids = listed(who).await;
        ids.sort();
        ids
    };
    assert_eq!(ids(&north).await, ["north_only", "partners"]);
    assert_eq!(ids(&the).await, ["partners"]);
    assert_eq!(
        ids(&both).await,
        ["everywhere", "let_go", "north_only", "partners"]
    );
    call(&north, "imports.problems", json!({"job": "north_only"}))
        .await
        .unwrap();
    not_found(call(&the, "imports.problems", json!({"job": "north_only"})).await);
    not_found(call(&north, "imports.problems", json!({"job": "everywhere"})).await);
    not_found(call(&north, "imports.cancel", json!({"id": "let_go"})).await);
    call(&both, "imports.problems", json!({"job": "let_go"}))
        .await
        .unwrap();
}

#[tokio::test]
async fn cancelling_a_schema_108_job_keeps_its_company() {
    release_old_claim("imports.cancel").await;
}

#[tokio::test]
async fn refusing_every_row_of_a_schema_108_job_keeps_its_company() {
    release_old_claim("imports.commit").await;
}

async fn release_old_claim(action: &str) {
    use xlarge_platform::files::{self, NewAttachment, Retention};

    let server = ready().await;
    let (the, north, _) = companies(&server).await;
    // One row failed the check. The other waits for an account lookup
    // that will fail at commit. Schema 108 kept north only in the claim.
    let rows =
        "account,day,amount,description\nMain,bad,5,Invalid date\nMissing,2026-09-30,100,EFT\n";
    let source = files::attach(
        north.handle(),
        north.files(),
        north.tenant(),
        &north.principal().user,
        NewAttachment {
            name: "old.csv",
            content_type: "text/csv",
            bytes: rows.as_bytes().to_vec(),
            about: None,
            retention: Retention::Scratch,
        },
    )
    .await
    .unwrap();
    let machine = server.db.tenant_as_server(&server.tenant).await.unwrap();
    machine
        .conn()
        .query(
            "CREATE import_job:old SET action = 'bank.add_line', file_name = 'old.csv',
             file = type::record('attachment', $file), checksum = $checksum,
             mapping = { account: 'account', day: 'day', amount: 'amount', description: 'description' },
             encoding = 'utf-8', started_by = type::record('app_user', $by),
             partial = true, language = 'en', ignored = [],
             claim = 'bank.add_line:' + $checksum + ':north';
         CREATE import_row:['old', 2] SET job = import_job:old, n = 2, state = 'failed',
             code = 'imports.not_a_day', field = 'day';
         CREATE import_row:['old', 3] SET job = import_job:old, n = 3, state = 'waiting';"
        )
        .bind(("file", source.id.clone()))
        .bind(("checksum", source.checksum))
        .bind(("by", north.principal().user.clone()))
        .await
        .unwrap()
        .check()
        .unwrap();

    let cannot_reassign = async || {
        machine
            .conn()
            .query("UPDATE import_job:old SET companies = ['the']")
            .await
            .unwrap()
            .check()
            .expect_err("the company is fixed");
    };
    cannot_reassign().await;
    let asking = json!({"job":"old"});
    assert_eq!(listed(&north).await, ["old"]);
    not_found(call(&the, action, json!({"id":"old"})).await);
    not_found(call(&the, "imports.rejected", asking.clone()).await);
    let result = call(&north, action, json!({"id":"old"})).await.unwrap();
    let cancelled = action == "imports.cancel";
    assert_eq!(result["cancelled"], cancelled);
    assert_eq!(result["failed"], if cancelled { 1 } else { 2 });
    let file = result["rejectedFile"].as_str().unwrap();
    not_found(call(&the, action, json!({"id":"old"})).await);
    not_found(call(&the, "imports.rejected", asking.clone()).await);
    let download = call(&north, "imports.rejected", asking).await.unwrap();
    assert_eq!(download["printed"]["file"], file);
    assert_eq!(listed(&north).await, ["old"]);
    assert_eq!(
        call(&north, "files.get", json!({"id":source.id}))
            .await
            .unwrap_err()
            .code,
        "files.not_found"
    );
    call(&north, "files.get", json!({"id":file})).await.unwrap();
    let (_, bytes) = files::read(north.handle(), north.files(), file)
        .await
        .unwrap();
    let rows = String::from_utf8(bytes).unwrap();
    assert!(rows.contains("Invalid date"));
    assert_eq!(rows.contains("EFT"), !cancelled);
    assert_eq!(
        north.files().get(&source.key).await.unwrap_err().code,
        "files.not_found"
    );
    cannot_reassign().await;
}

#[tokio::test]
async fn one_company_sees_every_import_as_before() {
    let server = ready().await;
    let owner = server.owner().await;
    let owner = Ctx::open(&server.db, &server.files, "acme", &owner)
        .await
        .unwrap();
    call(
        &owner,
        "bank.add_account",
        json!({"name":"Main","bank":"Ziraat","iban":"TR330006100519786457841326","ledgerAccount":"102"}),
    )
    .await
    .unwrap();
    let job = start(&owner, STATEMENT).await.unwrap();
    // Somebody nobody put in a company, in a workspace with one.
    let handle = server.db.tenant(&server.tenant).await.unwrap();
    identity::create_user(
        &handle,
        NewUser {
            email: "second@example.com".into(),
            name: "Second".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .unwrap();
    let token = server
        .sign_in("second@example.com", "a long enough password")
        .await;
    let second = Ctx::open(&server.db, &server.files, "acme", &token)
        .await
        .unwrap();
    assert_eq!(listed(&second).await, vec![id_of(&job)]);
    let done = call(&second, "imports.commit", json!({"id": job["id"]}))
        .await
        .unwrap();
    assert_eq!(done["done"], 1, "{done}");
    let error = start(&second, STATEMENT).await.unwrap_err();
    assert_eq!(error.params.get("job"), Some(&id_of(&job)));
}

#[tokio::test]
async fn alert_rules_cannot_read_import_tables() {
    let server = ready().await;
    let (the, north, _) = companies(&server).await;
    start(&the, STATEMENT).await.unwrap();
    let mut refused = vec![];
    for table in ["import_claim", "import_job", "import_row"] {
        let result = call(
            &north,
            "alerts.put_rule",
            json!({
                "key": table, "name": "Imports", "code": "c",
                "query": format!("SELECT record::id(id) AS id FROM {table}")
            }),
        )
        .await;
        refused.push(result.err().map(|error| error.code));
    }
    assert_eq!(refused, vec![Some("notify.rule_reads_a_secret".into()); 3]);
}

#[tokio::test]
async fn an_empty_job_id_is_an_unknown_job() {
    let server = ready().await;
    let (the, _, _) = companies(&server).await;
    let mut errors = vec![];
    for (action, field) in [
        ("imports.problems", "job"),
        ("imports.rejected", "job"),
        ("imports.commit", "id"),
        ("imports.cancel", "id"),
    ] {
        let error = call(&the, action, json!({(field): ""})).await.unwrap_err();
        errors.push((error.status, error.code, error.field));
    }
    assert_eq!(
        errors,
        vec![(404, "imports.not_found".into(), Some("id".into())); 4]
    );
}

#[tokio::test]
async fn searching_by_file_or_action_only_finds_visible_jobs() {
    let server = ready().await;
    let (the, north, _) = companies(&server).await;
    let own = start(&the, STATEMENT).await.unwrap();
    start(&north, STATEMENT).await.unwrap();
    for query in ["pasted-", "bank.add_line"] {
        let page = call(&the, "imports.list", json!({"query":query, "limit":2}))
            .await
            .unwrap();
        assert_eq!(page["rows"].as_array().unwrap().len(), 1, "{page}");
        assert_eq!(page["rows"][0]["id"], own["id"], "{page}");
        assert!(page["nextCursor"].is_null(), "{page}");
    }
}

async fn partial_partners(the: &Ctx) -> Value {
    call(
        the,
        "imports.start",
        json!({"action":"partners.create","partial":true,
        "rows":"code,name\nC-1,Deniz Su\nC-2,\n"}),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn a_source_without_a_company_hands_back_its_rows_in_the_first_company() {
    let server = ready().await;
    let (the, north, both) = companies(&server).await;
    let job = partial_partners(&the).await;
    let source = file_of(&server, &id_of(&job)).await;
    let handle = server.db.tenant_as_server(&server.tenant).await.unwrap();
    handle
        .conn()
        .query("UPDATE type::record('attachment', $file) SET company = NONE")
        .bind(("file", source))
        .await
        .unwrap()
        .check()
        .unwrap();
    let done = call(&both, "imports.commit", json!({"id":job["id"]}))
        .await
        .unwrap();
    let file = done["rejectedFile"].as_str().expect("a refused row");
    // An ordinary attachment also defaults to the first company. Only the
    // wall requires permission to read imports.
    let (returned, _) = xlarge_platform::files::read(the.handle(), the.files(), file)
        .await
        .unwrap();
    assert_eq!(returned.read_permission.as_deref(), Some("imports.read"));
    call(&the, "files.get", json!({"id":file})).await.unwrap();
    assert_eq!(
        call(&north, "files.get", json!({"id":file}))
            .await
            .unwrap_err()
            .code,
        "files.not_found"
    );
}

#[tokio::test]
async fn a_shared_job_only_offers_its_file_in_the_source_company() {
    let server = ready().await;
    let (the, north, _) = companies(&server).await;
    let job = partial_partners(&the).await;
    let done = call(&the, "imports.commit", json!({"id":job["id"]}))
        .await
        .unwrap();
    let file = done["rejectedFile"].as_str().expect("a refused row");
    let asking = json!({"job":job["id"]});
    assert_eq!(
        call(&the, "imports.rejected", asking.clone())
            .await
            .unwrap()["printed"]["file"],
        file
    );
    let page = call(&north, "imports.list", json!({})).await.unwrap();
    assert_eq!(page["rows"][0]["id"], job["id"]);
    assert!(page["rows"][0]["rejectedFile"].is_null(), "{page}");
    let problems = call(&north, "imports.problems", asking.clone())
        .await
        .unwrap();
    assert!(problems["rejectedFile"].is_null(), "{problems}");
    assert_eq!(
        call(&north, "imports.rejected", asking)
            .await
            .unwrap_err()
            .code,
        "imports.nothing_handed_back"
    );
}

#[tokio::test]
async fn an_old_rule_over_imports_is_counted_as_broken() {
    let server = ready().await;
    let (the, north, _) = companies(&server).await;
    start(&the, STATEMENT).await.unwrap();
    let before = call(&north, "alerts.evaluate", json!({})).await.unwrap();
    call(
        &north,
        "alerts.put_rule",
        json!({
            "key":"old_imports", "name":"Old rule", "code":"c",
            "query":"SELECT record::id(id) AS id FROM partner"
        }),
    )
    .await
    .unwrap();
    // Stand in for a rule saved before the tables became private.
    let handle = server.db.tenant_as_server(&server.tenant).await.unwrap();
    handle.conn().query("UPDATE alert_rule:old_imports SET query = 'SELECT record::id(id) AS id FROM import_job'")
        .await.unwrap().check().unwrap();
    let after = call(&north, "alerts.evaluate", json!({})).await.unwrap();
    assert_eq!(
        after["broken"],
        before["broken"].as_u64().unwrap() + 1,
        "{after}"
    );
}
