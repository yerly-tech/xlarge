//! Spec 189. A context opened for a person, an agent, an API key or a stream
//! is restricted to the companies they belong to. An open scope on any of
//! those is a bug. A handle that was never narrowed is used only by the paths
//! listed here, each with why it stays open.

use std::path::{Path, PathBuf};

use chrono::Duration;
use xlarge_platform::apikeys::{self, NewKey};
use xlarge_platform::context::{self, Ctx};
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant::{self, NewTenant};

fn person(email: &str) -> NewUser {
    NewUser {
        email: email.into(),
        name: "Ada".into(),
        role: Role::Owner,
        password: Some("a long enough password".into()),
    }
}

/// Restricted means the company wall filters. An empty company list is still
/// restricted: the request sees nothing, it does not see every company.
fn restricted(ctx: &Ctx, companies: &[&str]) {
    assert!(
        !ctx.sees_every_company(),
        "{} is open, and an open scope here is a bug",
        ctx.principal().kind
    );
    assert_eq!(
        ctx.companies(),
        companies
            .iter()
            .map(|company| (*company).to_string())
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn every_person_agent_key_and_stream_is_restricted() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let files = Store::in_memory();
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    // Two companies, so "sees the one company a workspace has" cannot pass
    // for an open scope. The raw handle the test plants with stays open:
    // nothing has narrowed it, and the source test below says who may hold one.
    assert!(!handle.company_scope().restricted);
    handle
        .conn()
        .query(
            "CREATE type::record('company', 'subsidiary') SET
                 name = 'Subsidiary', tax_number = '1234567890',
                 tax_office = 'Kadikoy', address = 'Istanbul'",
        )
        .await?
        .check()?;
    let ada = identity::create_user(&handle, person("ada@example.com")).await?;
    identity::add_company_member(&handle, "the", &ada.id).await?;

    let grant = identity::sign_in(&handle, "ada@example.com", "a long enough password").await?;
    let ada_ctx = Ctx::open(&db, &files, "acme", &grant.token).await?;
    assert_eq!(ada_ctx.principal().kind, "person");
    restricted(&ada_ctx, &["the"]);
    restricted(&ada_ctx.as_an_agent(), &["the"]);
    assert_eq!(ada_ctx.as_an_agent().principal().kind, "agent");
    restricted(&ada_ctx.as_script("job", Vec::new()), &["the"]);

    let agent = identity::issue_agent_session(&handle, "ada@example.com").await?;
    let agent_ctx = Ctx::open(&db, &files, "acme", &agent.token).await?;
    assert_eq!(agent_ctx.principal().kind, "agent");
    restricted(&agent_ctx, &["the"]);

    // An owner's key is made by that owner alone.
    let made = apikeys::add(
        &ada_ctx,
        NewKey {
            name: "Books".into(),
            person: "ada@example.com".into(),
            expires_on: None,
        },
    )
    .await?;
    let key_ctx = Ctx::open(&db, &files, "acme", &made.secret).await?;
    assert!(key_ctx.principal().kind.starts_with("key:"));
    restricted(&key_ctx, &["the"]);

    let ticket = identity::issue_stream_ticket(&handle, &ada.id, None).await?;
    let stream = Ctx::open_with_ticket(&db, &files, "acme", &ticket.token).await?;
    assert_eq!(stream.principal().kind, "stream");
    restricted(&stream, &["the"]);

    let machine = Ctx::system(&db, &files, "acme").await?;
    assert!(machine.sees_every_company());
    assert!(machine.companies().is_empty());
    let scheduled = machine.as_scheduled_by(&ada.id).await?;
    assert_eq!(scheduled.principal().kind, "scheduled");
    restricted(&scheduled, &["the"]);
    assert!(
        machine.sees_every_company(),
        "drawing for a person leaves the machine's own handle open"
    );

    assert!(
        Ctx::stranger(&db, &files, "acme")
            .await?
            .sees_every_company()
    );
    let signing_in = context::door(&db, "acme").await?;
    assert!(!signing_in.company_scope().restricted);
    let console = machine.acting_for("console", "42")?;
    assert!(console.sees_every_company());
    assert_eq!(console.principal().kind, "console");

    // A guest has no membership: it stays open, and the registry limits what
    // it can call. A portal session is narrowed to the one company its link
    // was issued in (security review 2026-11-27).
    let guest = identity::open_guest_pass(&handle, "table:1", Duration::hours(2)).await?;
    let guest_ctx = Ctx::open(&db, &files, "acme", &guest.token).await?;
    assert_eq!(guest_ctx.principal().kind, "guest");
    assert!(guest_ctx.sees_every_company());
    let (guest_ticket, _) = identity::issue_guest_stream_ticket(&handle, &guest.pass).await?;
    let guest_stream = Ctx::open_with_ticket(&db, &files, "acme", &guest_ticket).await?;
    assert_eq!(guest_stream.principal().kind, "guest");
    assert!(guest_stream.sees_every_company());

    let (portal, _) = identity::open_portal_session(&handle, "customer:1").await?;
    let portal_ctx = Ctx::open(&db, &files, "acme", &portal).await?;
    assert_eq!(portal_ctx.principal().kind, "portal");
    restricted(&portal_ctx, &["the"]);
    Ok(())
}

/// A function in `context.rs` that obtains a fresh handle and does not narrow it.
struct OpenFresh {
    item: &'static str,
    reason: &'static str,
}

/// These call `open_tenant` and leave the handle open.
const OPEN_FRESH: &[OpenFresh] = &[
    OpenFresh {
        item: "door",
        reason: "sign-in, before a person is on the request. It returns a handle, never a context",
    },
    OpenFresh {
        item: "system",
        reason: "the machine migrates, posts and draws. It has no membership to narrow to",
    },
    OpenFresh {
        item: "stranger",
        reason: "a public read. Nobody is signed in, so there is no company to belong to",
    },
    OpenFresh {
        item: "operator",
        reason: "the person at the server's own command line, with the machine's authority and no session. Only the command line makes one, and it has no membership to narrow to",
    },
];

/// These call `open_tenant` and then `remember_companies`.
const NARROWED_FRESH: &[&str] = &["open_from", "open_with_ticket"];

/// A fresh handle cloned open, without calling `open_tenant` itself.
struct OpenClone {
    item: &'static str,
    reason: &'static str,
}

const OPEN_CLONES: &[OpenClone] = &[
    OpenClone {
        item: "acting_for",
        reason: "only the machine may call it, and it clones that open handle. The actor is outside the workspace",
    },
    OpenClone {
        item: "in_a_member",
        reason: "reads another workspace of the group as the machine, after the person is shown to be its owner",
    },
];

/// Kinds `member_of_companies` does not narrow, and why an open scope is right.
const OPEN_KINDS: &[(&str, &str)] = &[
    (
        "guest",
        "a table guest has no company membership. The registry limits them to .guest actions",
    ),
    ("system", "the machine migrates, posts and draws"),
    ("stranger", "a public read, nobody signed in"),
    (
        "script",
        "a script keeps the handle it was called on. A person's script stays narrowed",
    ),
    (
        "waiting",
        "a sign-in waiting for its second step is refused before a context exists",
    ),
];

/// A production function that opens a workspace handle with `db.tenant` and
/// never narrows it. Tests are not in this list: they are stripped first.
struct RawOpen {
    /// Path ending, from `src/`.
    file: &'static str,
    item: &'static str,
    reason: &'static str,
}

const RAW_OPEN: &[RawOpen] = &[
    RawOpen {
        file: "platform/src/context.rs",
        item: "open_tenant",
        reason: "the factory. A person's, an agent's, a key's and a stream's callers narrow it; \
                 the machine, a stranger and the sign-in door are the open list above",
    },
    RawOpen {
        file: "platform/src/tenant.rs",
        item: "export_to",
        reason: "a takeout is the machine copying the workspace. It is not a person's request",
    },
    RawOpen {
        file: "door/src/jobs.rs",
        item: "declare",
        reason: "the door declares the machine's outbox job. No person is signed in",
    },
    RawOpen {
        file: "door/src/company.rs",
        item: "counted",
        reason: "the operator console counts support threads across workspaces. It is not a workspace person",
    },
    RawOpen {
        file: "door/src/company.rs",
        item: "read",
        reason: "the operator console reads those conversations. It is not a workspace person",
    },
    RawOpen {
        file: "door/src/workspaces.rs",
        item: "one_turn_each",
        reason: "the turn gate authenticates a token to choose a queue, then drops the handle. \
                 It does not read a company-tagged table",
    },
    RawOpen {
        file: "door/src/http/export.rs",
        item: "shared",
        reason: "a signed link opens one file as the machine, after the link is checked. Nobody is signed in",
    },
];

fn workspace_src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("src")
        .to_path_buf()
}

fn production_sources() -> Vec<PathBuf> {
    let root = workspace_src();
    let mut out = Vec::new();
    for dir in ["platform/src", "door/src"] {
        let mut stack = vec![root.join(dir)];
        while let Some(dir) = stack.pop() {
            let entries =
                std::fs::read_dir(&dir).unwrap_or_else(|_| panic!("readable: {}", dir.display()));
            for entry in entries {
                let path = entry.expect("an entry").path();
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if path.is_dir() {
                    if name != "target" && name != "tests" {
                        stack.push(path);
                    }
                } else if name.ends_with(".rs") && name != "tests.rs" {
                    out.push(path);
                }
            }
        }
    }
    out.sort();
    out
}

fn step(text: &str, at: usize) -> usize {
    at + text[at..].chars().next().map_or(1, |c| c.len_utf8())
}

fn strip_tests(text: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    let mut line_comment = false;
    let mut block = false;
    let mut string = false;
    let mut escaped = false;
    while at < text.len() {
        let rest = &text[at..];
        if line_comment {
            if rest.starts_with('\n') {
                line_comment = false;
            }
            out.push_str(&rest[..rest.chars().next().map_or(1, |c| c.len_utf8())]);
            at = step(text, at);
            continue;
        }
        if block {
            if rest.starts_with("*/") {
                block = false;
                out.push_str("*/");
                at += 2;
                continue;
            }
            out.push_str(&rest[..rest.chars().next().map_or(1, |c| c.len_utf8())]);
            at = step(text, at);
            continue;
        }
        if string {
            let size = rest.chars().next().map_or(1, |c| c.len_utf8());
            if escaped {
                escaped = false;
            } else if rest.starts_with('\\') {
                escaped = true;
            } else if rest.starts_with('"') {
                string = false;
            }
            out.push_str(&rest[..size]);
            at += size;
            continue;
        }
        if rest.starts_with("//") {
            line_comment = true;
            out.push_str("//");
            at += 2;
            continue;
        }
        if rest.starts_with("/*") {
            block = true;
            out.push_str("/*");
            at += 2;
            continue;
        }
        if rest.starts_with('"') {
            string = true;
            out.push('"');
            at += 1;
            continue;
        }
        if rest.starts_with("#[cfg(test)]") {
            at = skip_item(text, at + "#[cfg(test)]".len());
            continue;
        }
        let size = rest.chars().next().map_or(1, |c| c.len_utf8());
        out.push_str(&rest[..size]);
        at += size;
    }
    out
}

fn skip_item(text: &str, mut at: usize) -> usize {
    at = skip_noise(text, at);
    let mut string = false;
    let mut escaped = false;
    let mut line_comment = false;
    let mut block = false;
    let mut depth = 0i32;
    let mut started = false;
    while at < text.len() {
        let rest = &text[at..];
        if line_comment {
            if rest.starts_with('\n') {
                line_comment = false;
            }
            at = step(text, at);
            continue;
        }
        if block {
            if rest.starts_with("*/") {
                block = false;
                at += 2;
                continue;
            }
            at = step(text, at);
            continue;
        }
        if string {
            if escaped {
                escaped = false;
            } else if rest.starts_with('\\') {
                escaped = true;
            } else if rest.starts_with('"') {
                string = false;
            }
            at = step(text, at);
            continue;
        }
        if rest.starts_with("//") {
            line_comment = true;
            at += 2;
            continue;
        }
        if rest.starts_with("/*") {
            block = true;
            at += 2;
            continue;
        }
        if rest.starts_with('"') {
            string = true;
            at += 1;
            continue;
        }
        if rest.starts_with('{') {
            depth += 1;
            started = true;
            at += 1;
            continue;
        }
        if rest.starts_with('}') {
            depth -= 1;
            at += 1;
            if started && depth == 0 {
                return at;
            }
            continue;
        }
        if rest.starts_with(';') && depth == 0 {
            return at + 1;
        }
        at = step(text, at);
    }
    text.len()
}

fn skip_noise(text: &str, mut at: usize) -> usize {
    // bounded: each pass eats whitespace or one attribute, and the source is finite
    loop {
        while at < text.len() {
            let rest = &text[at..];
            let ch = rest.chars().next().unwrap_or(' ');
            if ch.is_whitespace() {
                at += ch.len_utf8();
                continue;
            }
            if rest.starts_with("//") {
                at = text[at..].find('\n').map_or(text.len(), |n| at + n + 1);
                continue;
            }
            if rest.starts_with("/*") {
                at = text[at + 2..]
                    .find("*/")
                    .map_or(text.len(), |n| at + 2 + n + 2);
                continue;
            }
            break;
        }
        if text[at..].starts_with("#[") {
            at = skip_bracket(text, at + 1, '[', ']');
            continue;
        }
        return at;
    }
}

fn skip_bracket(text: &str, mut at: usize, open: char, close: char) -> usize {
    let mut depth = 1i32;
    let mut string = false;
    let mut escaped = false;
    while at < text.len() && depth > 0 {
        let rest = &text[at..];
        if string {
            if escaped {
                escaped = false;
            } else if rest.starts_with('\\') {
                escaped = true;
            } else if rest.starts_with('"') {
                string = false;
            }
            at = step(text, at);
            continue;
        }
        if rest.starts_with('"') {
            string = true;
            at += 1;
            continue;
        }
        let ch = rest.chars().next().unwrap_or(' ');
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
        }
        at += ch.len_utf8();
    }
    at
}

struct Item {
    name: String,
    start: usize,
    end: usize,
}

fn commented(text: &str, at: usize) -> bool {
    let start = text[..at].rfind('\n').map_or(0, |newline| newline + 1);
    text[start..].trim_start().starts_with("//")
}

fn functions(text: &str) -> Vec<Item> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        if commented(text, at) {
            at = text[at..].find('\n').map_or(text.len(), |n| at + n + 1);
            continue;
        }
        if let Some(header) = starts_fn(text, at) {
            let open = text[at + header.len()..]
                .find('{')
                .map(|n| at + header.len() + n);
            let Some(open) = open else {
                at += header.len();
                continue;
            };
            let end = close_brace(text, open);
            let name = header
                .rsplit([' ', '\n'])
                .next()
                .unwrap_or(header)
                .to_string();
            out.push(Item {
                name,
                start: at,
                end,
            });
            at = open + 1;
            continue;
        }
        at = step(text, at);
    }
    out
}

fn starts_fn(text: &str, at: usize) -> Option<&str> {
    let rest = &text[at..];
    for prefix in ["async fn ", "fn "] {
        if rest.starts_with(prefix) && (at == 0 || text.as_bytes()[at - 1].is_ascii_whitespace()) {
            let name_at = prefix.len();
            let name_end = rest[name_at..]
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .map_or(rest.len(), |n| name_at + n);
            if name_end > name_at {
                return Some(&rest[..name_end]);
            }
        }
    }
    None
}

fn close_brace(text: &str, open: usize) -> usize {
    let mut depth = 0i32;
    let mut string = false;
    let mut escaped = false;
    let mut at = open;
    while at < text.len() {
        let rest = &text[at..];
        if string {
            if escaped {
                escaped = false;
            } else if rest.starts_with('\\') {
                escaped = true;
            } else if rest.starts_with('"') {
                string = false;
            }
            at = step(text, at);
            continue;
        }
        if rest.starts_with('"') {
            string = true;
            at += 1;
            continue;
        }
        if rest.starts_with('{') {
            depth += 1;
        } else if rest.starts_with('}') {
            depth -= 1;
            if depth == 0 {
                return at;
            }
        }
        at = step(text, at);
    }
    text.len()
}

fn body<'a>(items: &'a [Item], text: &'a str, name: &str) -> &'a str {
    let found: Vec<_> = items.iter().filter(|item| item.name == name).collect();
    assert_eq!(found.len(), 1, "one function named {name}");
    &text[found[0].start..=found[0].end]
}

fn opens_handle(text: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let mut at = 0;
    let mut line_comment = false;
    let mut block = false;
    let mut string = false;
    let mut escaped = false;
    while at < text.len() {
        let rest = &text[at..];
        if line_comment {
            if rest.starts_with('\n') {
                line_comment = false;
            }
            at = step(text, at);
            continue;
        }
        if block {
            if rest.starts_with("*/") {
                block = false;
                at += 2;
                continue;
            }
            at = step(text, at);
            continue;
        }
        if string {
            if escaped {
                escaped = false;
            } else if rest.starts_with('\\') {
                escaped = true;
            } else if rest.starts_with('"') {
                string = false;
            }
            at = step(text, at);
            continue;
        }
        if rest.starts_with("//") {
            line_comment = true;
            at += 2;
            continue;
        }
        if rest.starts_with("/*") {
            block = true;
            at += 2;
            continue;
        }
        if rest.starts_with('"') {
            string = true;
            at += 1;
            continue;
        }
        if rest.starts_with("db.tenant(") {
            let before_ok = at == 0 || {
                let byte = text.as_bytes()[at - 1];
                !byte.is_ascii_alphanumeric() && byte != b'_'
            };
            if before_ok {
                found.push(at);
            }
            at += "db.tenant(".len();
            continue;
        }
        at = step(text, at);
    }
    found
}

fn collapsed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn an_unrestricted_handle_is_only_the_listed_open_paths() {
    for open in OPEN_FRESH {
        assert!(!open.reason.is_empty(), "{}", open.item);
    }
    for open in OPEN_CLONES {
        assert!(!open.reason.is_empty(), "{}", open.item);
    }
    for (_, reason) in OPEN_KINDS {
        assert!(!reason.is_empty());
    }
    for open in RAW_OPEN {
        assert!(!open.reason.is_empty(), "{} {}", open.file, open.item);
    }

    let context_path = workspace_src().join("platform/src/context.rs");
    let context = std::fs::read_to_string(&context_path).expect("context.rs");
    let items = functions(&context);

    let narrowed: Vec<&str> = NARROWED_FRESH.to_vec();
    let mut callers = Vec::new();
    for item in &items {
        let text = &context[item.start..=item.end];
        if text.contains("open_tenant(") && item.name != "open_tenant" {
            callers.push(item.name.as_str());
        }
    }
    callers.sort();
    callers.dedup();
    let mut expected: Vec<&str> = OPEN_FRESH
        .iter()
        .map(|open| open.item)
        .chain(narrowed.iter().copied())
        .collect();
    expected.sort();
    assert_eq!(
        callers, expected,
        "a new open_tenant caller must narrow the handle or be listed as open"
    );
    for name in NARROWED_FRESH {
        let text = body(&items, &context, name);
        assert!(
            text.contains("remember_companies"),
            "{name} obtains a handle and does not narrow it"
        );
    }
    for open in OPEN_FRESH {
        let text = body(&items, &context, open.item);
        assert!(
            !text.contains("remember_companies"),
            "{} is listed as open and also narrows",
            open.item
        );
    }

    let scheduled = body(&items, &context, "as_scheduled_by");
    assert!(scheduled.contains("remember_companies"));
    assert!(scheduled.contains("with_its_own_companies"));

    let author = body(&items, &context, "as_rules_author");
    assert!(author.contains("remember_companies"));
    assert!(author.contains("with_its_own_companies"));

    let acting = body(&items, &context, "acting_for");
    assert!(acting.contains("is_system"));
    assert!(!acting.contains("remember_companies"));
    assert!(!acting.contains("open_tenant("));
    let member = body(&items, &context, "in_a_member");
    assert!(member.contains("Self::system"));

    let arms = body(&items, &context, "member_of_companies");
    assert_eq!(
        collapsed(arms),
        collapsed(
            r#"fn member_of_companies(principal: &Principal) -> bool {
                matches!(
                    principal.kind.as_str(),
                    "person" | "agent" | "stream" | "scheduled" | "automation" | "portal"
                ) || principal.kind.starts_with("key:")
            }"#
        ),
        "a new principal kind stays open unless it is added here on purpose"
    );
    for (kind, _) in OPEN_KINDS {
        assert!(
            !arms.contains(&format!("\"{kind}\"")),
            "{kind} is listed as open and is also narrowed"
        );
    }

    let mut found = Vec::new();
    for path in production_sources() {
        let raw = std::fs::read_to_string(&path).expect("source");
        let text = strip_tests(&raw);
        let fns = functions(&text);
        let file = path
            .strip_prefix(workspace_src())
            .expect("under src")
            .display()
            .to_string();
        for at in opens_handle(&text) {
            let mut best: Option<&Item> = None;
            for item in &fns {
                if item.start <= at && at < item.end {
                    let smaller = match best {
                        None => true,
                        Some(held) => item.end - item.start <= held.end - held.start,
                    };
                    if smaller {
                        best = Some(item);
                    }
                }
            }
            let name = best
                .map(|item| item.name.clone())
                .unwrap_or_else(|| "<outside>".into());
            found.push((file.clone(), name));
        }
    }
    found.sort();
    found.dedup();

    let mut listed: Vec<(String, String)> = RAW_OPEN
        .iter()
        .map(|open| (open.file.to_string(), open.item.to_string()))
        .collect();
    listed.sort();
    assert_eq!(
        found, listed,
        "a handle opened with db.tenant and never narrowed must be listed, with a reason"
    );
    for open in RAW_OPEN {
        let path = workspace_src().join(open.file);
        assert!(path.is_file(), "missing {}", open.file);
    }
}
