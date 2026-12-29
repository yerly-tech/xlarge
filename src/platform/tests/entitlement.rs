//! What a workspace may use, and what it takes to get more than it was given.
//!
//! Four promises are tried here. Granting twice makes one row and not two, a
//! revoked module drops off the live list, a workspace nobody granted anything
//! has nothing, one workspace's grants are invisible to the next, and a call
//! has to get past both gates — the workspace's grant and the person's role —
//! before a handler runs.

use std::collections::BTreeSet;

use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::entitlement;
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::{ActionDef, ActionKind, ActionResult, Registry};
use xlarge_platform::tenant::{self, NewTenant};

/// The modules this build ships. Standing in for the catalogue a real one
/// would seed: what matters is that it is a list somebody hands over twice.
const CATALOGUE: [&str; 3] = ["partners", "notes", "stock"];

/// Two modules' worth of actions, so that a refusal can be told apart from an
/// action nobody registered.
fn registry() -> Registry {
    fn nothing(_: Ctx, _: serde_json::Value) -> ActionResult {
        Box::pin(async { Ok(serde_json::json!({ "done": true })) })
    }
    let mut registry = Registry::new();
    registry
        .add([
            ActionDef {
                name: "notes.read",
                permission: "notes.read",
                kind: ActionKind::Read,
                confirm: false,
                script_safe: true,
                summary: "Read the notes",
                personal: &[],
                handler: nothing,
            },
            ActionDef {
                name: "notes.write",
                permission: "notes.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: true,
                summary: "Write a note",
                personal: &[],
                handler: nothing,
            },
            ActionDef {
                name: "partners.write",
                permission: "partners.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: true,
                summary: "Write a partner",
                personal: &[],
                handler: nothing,
            },
        ])
        .expect("three names, no collision");
    registry
}

/// A workspace that exists, with a database and an owner in it.
///
/// Nothing is granted here. That is the starting state the rules are about.
async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    // An owner has to exist before anybody else can, or the schema refuses to
    // leave the workspace without one.
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    Ok(handle)
}

async fn add_person(handle: &Handle, email: &str, role: Role) -> Result<()> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    Ok(())
}

/// A context for somebody in that workspace. Opened after the grants are
/// settled: a context reads what the workspace may use once, at the door.
async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

#[tokio::test]
// invariant 9 11
async fn granting_the_same_module_twice_leaves_one_row_and_revoking_takes_it_off_the_list()
-> Result<()> {
    let db = Db::in_memory().await?;
    workspace(&db, "acme").await?;

    // Granted once, then granted again with a different note. The second one is
    // not an error and it is not a second row.
    entitlement::grant(&db, "acme", "partners", Some("bought it".into()), None).await?;
    entitlement::grant(&db, "acme", "partners", Some("renewed".into()), None).await?;
    let rows = entitlement::list(&db, "acme").await?;
    assert_eq!(rows.len(), 1, "one module, one row: {rows:?}");
    assert_eq!(rows[0].note.as_deref(), Some("renewed"));

    // The whole catalogue handed over on top of a module that was already
    // there, twice. Still exactly one entry per module, and no module the
    // catalogue does not name.
    for _ in 0..2 {
        for module in CATALOGUE {
            entitlement::grant(&db, "acme", module, Some("the catalogue".into()), None).await?;
        }
    }
    let rows = entitlement::list(&db, "acme").await?;
    assert_eq!(rows.len(), CATALOGUE.len(), "duplicates: {rows:?}");
    assert_eq!(
        entitlement::live(&db, "acme").await?,
        CATALOGUE
            .iter()
            .map(|m| m.to_string())
            .collect::<BTreeSet<_>>()
    );

    // The index behind it, tried head-on: a second row for the same workspace
    // and module has to be impossible in the database, not merely avoided by
    // the deterministic id `grant` picks. Two rows that disagree about whether
    // a module is enabled is a question with two answers.
    let platform = db.platform().await?;
    // The same statement against a pair nobody has taken goes through, so what
    // refuses the next one is the index and not a typo.
    platform
        .conn()
        .query("CREATE entitlement SET tenant = 'zzz', module = 'partners', enabled = false")
        .await
        .and_then(|response| response.check())
        .expect("a pair nobody has taken");
    let smuggled = platform
        .conn()
        .query("CREATE entitlement SET tenant = 'acme', module = 'partners', enabled = false")
        .await
        .and_then(|response| response.check());
    assert!(
        smuggled.is_err(),
        "a second row for one module must be refused"
    );
    assert_eq!(entitlement::list(&db, "acme").await?.len(), CATALOGUE.len());

    // Taken away: the row stays, because "this was taken away on that day" is a
    // question with an answer, but the live list no longer names it.
    entitlement::revoke(&db, "acme", "partners").await?;
    let live = entitlement::live(&db, "acme").await?;
    assert!(
        !live.contains("partners"),
        "revoked and still live: {live:?}"
    );
    assert!(live.contains("notes"), "and the others are untouched");
    assert_eq!(
        entitlement::list(&db, "acme").await?.len(),
        CATALOGUE.len(),
        "revoking is not forgetting"
    );

    // And the door agrees with the list. A context opened now cannot reach the
    // module that was taken away, however the call arrives.
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    let ctx = signed_in(&db, &handle, "acme", "owner@example.com").await?;
    let refused = registry()
        .authorize(&ctx, "partners.write")
        .expect_err("revoked");
    assert_eq!(refused.code, "entitlement.not_enabled");
    registry()
        .authorize(&ctx, "notes.write")
        .expect("still granted");
    Ok(())
}

#[tokio::test]
// invariant 10
async fn a_new_workspace_has_nothing_granted_until_somebody_grants_it() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "globex").await?;

    // Nothing. Not "everything until somebody restricts it", which is the
    // default the previous system had and this one inverts.
    assert!(entitlement::list(&db, "globex").await?.is_empty());
    assert!(entitlement::live(&db, "globex").await?.is_empty());

    // And the emptiness bites. The owner of a brand-new workspace — the person
    // who may do everything — cannot call a module action, because the module
    // shipping in the binary is not the module being granted.
    let ctx = signed_in(&db, &handle, "globex", "owner@example.com").await?;
    assert!(ctx.entitled().is_empty());
    let refused = registry()
        .authorize(&ctx, "notes.write")
        .expect_err("nobody granted notes");
    assert_eq!(refused.code, "entitlement.not_enabled");
    assert_eq!(
        refused.params.get("module").map(String::as_str),
        Some("notes")
    );

    // What is not empty is the way in: signing in and being told the workspace
    // has nothing is not itself something a customer subscribes to.
    assert!(
        ctx.may_use("identity.read"),
        "a workspace with no grants must still be usable enough to say so"
    );

    // Seeding the catalogue enables exactly the keys it names, and no more.
    for module in CATALOGUE {
        entitlement::grant(&db, "globex", module, Some("the catalogue".into()), None).await?;
    }
    let after = entitlement::live(&db, "globex").await?;
    assert_eq!(
        after,
        CATALOGUE
            .iter()
            .map(|m| m.to_string())
            .collect::<BTreeSet<_>>(),
        "exactly the listed keys, nothing else"
    );

    // Run the same seed again, the way an operator re-running a setup script
    // would. The count does not move.
    for module in CATALOGUE {
        entitlement::grant(&db, "globex", module, Some("the catalogue".into()), None).await?;
    }
    assert_eq!(
        entitlement::list(&db, "globex").await?.len(),
        CATALOGUE.len()
    );
    Ok(())
}

#[tokio::test]
// invariant 49
async fn a_workspace_is_told_only_about_its_own_grants() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = workspace(&db, "acme").await?;
    let globex = workspace(&db, "globex").await?;

    entitlement::grant(&db, "acme", "partners", Some("acme bought it".into()), None).await?;
    entitlement::grant(
        &db,
        "globex",
        "stock",
        Some("globex bought it".into()),
        None,
    )
    .await?;

    // Neither list carries the other's row. Both live in one table in the
    // platform database, so this is the one place a workspace's grants could
    // leak, and it is asked from both sides.
    let acme_rows = entitlement::list(&db, "acme").await?;
    let globex_rows = entitlement::list(&db, "globex").await?;
    assert_eq!(acme_rows.len(), 1, "{acme_rows:?}");
    assert_eq!(globex_rows.len(), 1, "{globex_rows:?}");
    assert_eq!(acme_rows[0].module, "partners");
    assert_eq!(globex_rows[0].module, "stock");
    assert_eq!(globex_rows[0].note.as_deref(), Some("globex bought it"));

    let acme_live = entitlement::live(&db, "acme").await?;
    let globex_live = entitlement::live(&db, "globex").await?;
    assert!(
        !acme_live.contains("stock"),
        "acme sees globex: {acme_live:?}"
    );
    assert!(
        !globex_live.contains("partners"),
        "globex sees acme: {globex_live:?}"
    );

    // Not just the read: the door. An owner at globex holding every role there
    // is cannot reach the module the workspace next door paid for.
    let there = signed_in(&db, &globex, "globex", "owner@example.com").await?;
    let refused = registry()
        .authorize(&there, "partners.write")
        .expect_err("that is acme's module");
    assert_eq!(refused.code, "entitlement.not_enabled");
    assert_eq!(there.entitled().len(), 1);

    // A workspace nobody granted anything sees neither of them, so this is not
    // one list being shown to whoever asks first.
    workspace(&db, "initech").await?;
    assert!(entitlement::live(&db, "initech").await?.is_empty());

    let here = signed_in(&db, &acme, "acme", "owner@example.com").await?;
    registry()
        .authorize(&here, "partners.write")
        .expect("acme's own module");
    Ok(())
}

#[tokio::test]
// invariant 86
async fn both_gates_must_pass_the_workspaces_grant_and_the_persons_role() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    add_person(&handle, "manager@example.com", Role::Manager).await?;
    add_person(&handle, "staff@example.com", Role::Staff).await?;

    // Notes is granted. Partners is not, and never is in this test.
    entitlement::grant(&db, "acme", "notes", Some("bought it".into()), None).await?;
    let registry = registry();

    // The role alone is not enough. A manager may write, and an owner may do
    // anything at all, and neither can touch a module the workspace was not
    // granted. There is no exemption from the entitlement gate: that is the one
    // thing fail-closed cannot have.
    for who in ["manager@example.com", "owner@example.com"] {
        let ctx = signed_in(&db, &handle, "acme", who).await?;
        assert!(
            xlarge_platform::permission::allows(ctx.role(), "partners.write"),
            "{who} may write, as far as the role table is concerned"
        );
        let refused = registry
            .authorize(&ctx, "partners.write")
            .expect_err("not granted to the workspace");
        assert_eq!(refused.code, "entitlement.not_enabled", "{who}");
    }

    // The grant alone is not enough either. Notes is granted to everybody in
    // the workspace, and a staff member still cannot write one.
    let staff = signed_in(&db, &handle, "acme", "staff@example.com").await?;
    assert!(staff.may_use("notes.write"), "the workspace has notes");
    let refused = registry
        .authorize(&staff, "notes.write")
        .expect_err("staff read, staff do not write");
    assert_eq!(refused.code, "action.not_allowed");
    registry
        .authorize(&staff, "notes.read")
        .expect("reading is what staff may do");

    // Both, and only then. The manager writes a note in the granted module.
    let manager = signed_in(&db, &handle, "acme", "manager@example.com").await?;
    registry
        .call(
            &manager,
            "notes.write",
            serde_json::json!({ "text": "hello" }),
        )
        .await?;

    // And taking the grant away closes it again for the same person with the
    // same role, so it is the grant doing the work and not the role.
    entitlement::revoke(&db, "acme", "notes").await?;
    let manager = signed_in(&db, &handle, "acme", "manager@example.com").await?;
    let refused = registry
        .authorize(&manager, "notes.write")
        .expect_err("revoked under them");
    assert_eq!(refused.code, "entitlement.not_enabled");
    Ok(())
}

/// Eight owners at once (spec 081): four switch accounting off while four
/// switch bank on, which needs it, round after round, with a pause between
/// each one's check and its write. Bank is never left on without accounting.
/// Guard: `entitlement::TAKE_TURN`, the workspace's one row every switch
/// writes first.
///
/// Without it, one owner switching off and one switching on leave bank on
/// with no accounting in every round: measured below, with the switches' own
/// text and the turn taken out. Two and not eight there, because among eight
/// the losers' own retries mend what the first two did — the four switching
/// on go again, find accounting off, and switch it back on — and a race whose
/// damage is mended by luck would show nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn switching_a_module_off_while_another_needing_it_goes_on_leaves_neither_half() -> Result<()>
{
    let guarded = race(true, 8).await?;
    assert_eq!(
        guarded, 0,
        "bank was left on without accounting in {guarded} rounds"
    );
    let guarded = race(true, 2).await?;
    assert_eq!(
        guarded, 0,
        "bank was left on without accounting in {guarded} rounds"
    );
    let unguarded = race(false, 2).await?;
    assert!(
        unguarded > 0,
        "without the turn no round went wrong, so this race proves nothing about the turn"
    );
    Ok(())
}

/// Rounds of writers on one workspace, half switching accounting off and half
/// switching bank on, each on a session of its own, all started at once, with
/// the switches' own text and a pause inside it; the number of rounds that
/// left bank on without accounting.
async fn race(with_the_turn: bool, writers: usize) -> Result<usize> {
    const ROUNDS: usize = 10;
    let writers_at_once = writers;
    let db = Db::in_memory().await?;
    workspace(&db, "acme").await?;
    let platform = db.platform().await?;
    // The switches' own text, a pause put between each one's check and its
    // write, and, for the measure, the turn taken out.
    assert!(entitlement::SWITCH_ON.starts_with(entitlement::TAKE_TURN));
    assert!(entitlement::SWITCH_OFF.starts_with(entitlement::TAKE_TURN));
    let windowed = |body: &str, before: &str| {
        let body = if with_the_turn {
            body.to_string()
        } else {
            body.replacen(entitlement::TAKE_TURN, "", 1)
        };
        let paused = body.replacen(before, &format!("SLEEP 15ms; {before}"), 1);
        assert_ne!(paused, body, "no pause was put in");
        paused
    };
    let on = windowed(entitlement::SWITCH_ON, "LET $now");
    let off = windowed(entitlement::SWITCH_OFF, "IF array::len");
    let accounting = vec!["accounting".to_string()];
    let both = vec!["accounting".to_string(), "bank".to_string()];
    let mut broken = 0;
    for _ in 0..ROUNDS {
        entitlement::switch_on_in(&platform, "acme", &accounting, "start").await?;
        entitlement::revoke_in(&platform, "acme", "bank").await?;
        // A session each, opened before anybody starts: writers sharing one
        // are queued by the driver and never collide (idiom 12).
        let mut sessions = Vec::new();
        for _ in 0..writers_at_once {
            sessions.push(platform.own_session().await?);
        }
        let start = std::sync::Arc::new(tokio::sync::Barrier::new(writers_at_once));
        let mut writers = Vec::new();
        for (n, platform) in sessions.into_iter().enumerate() {
            let (on, off, both, start) = (on.clone(), off.clone(), both.clone(), start.clone());
            writers.push(tokio::spawn(async move {
                start.wait().await;
                // As `switch_off_in` and `switch_on_in` bind them.
                let _ = if n % 2 == 0 {
                    platform
                        .guarded(off)
                        .bind("tenant", "acme")
                        .bind("module", "accounting")
                        .bind("dependents", ["bank"])
                        .run()
                        .await
                } else {
                    platform
                        .guarded(on)
                        .bind("tenant", "acme")
                        .bind("modules", both)
                        .bind("note", "race")
                        .run()
                        .await
                };
            }));
        }
        for writer in writers {
            writer.await.expect("a writer");
        }
        let live = entitlement::live(&db, "acme").await?;
        if live.contains("bank") && !live.contains("accounting") {
            broken += 1;
        }
    }
    Ok(broken)
}

/// Giving modules (spec 085): what is asked for ends at the day given, what
/// it needs is on for good, the note is kept, and a module given again moves
/// its end.
#[tokio::test]
async fn a_module_given_until_a_day_ends_then_and_what_it_needs_does_not() -> Result<()> {
    let db = Db::in_memory().await?;
    workspace(&db, "acme").await?;
    let platform = db.platform().await?;
    let tonight = chrono::Utc::now() + chrono::Duration::hours(6);
    let given = entitlement::give_in(
        &platform,
        "acme",
        &["accounting".to_string(), "bank".to_string()],
        &["bank".to_string()],
        Some(tonight),
        "order 7",
    )
    .await?;
    assert_eq!(given.wrote, ["accounting", "bank"]);
    let rows = entitlement::list(&db, "acme").await?;
    let row = |module: &str| {
        rows.iter()
            .find(|row| row.module == module)
            .cloned()
            .expect("a row")
    };
    assert_eq!(
        row("bank").until.map(|at| at.timestamp()),
        Some(tonight.timestamp())
    );
    assert_eq!(row("accounting").until, None);
    assert_eq!(row("bank").note.as_deref(), Some("order 7"));
    assert!(row("bank").is_live());

    // Given again for good: the end goes.
    entitlement::give_in(
        &platform,
        "acme",
        &["bank".to_string()],
        &[],
        None,
        "renewed",
    )
    .await?;
    let rows = entitlement::list(&db, "acme").await?;
    let bank = rows.iter().find(|row| row.module == "bank").expect("a row");
    assert_eq!(bank.until, None);
    assert_eq!(bank.note.as_deref(), Some("renewed"));
    Ok(())
}

#[tokio::test]
async fn a_module_the_server_holds_back_is_live_in_no_workspace_whatever_it_was_granted()
-> Result<()> {
    // The counter sale behind `XLARGE_POS` (2026-10-14): held
    // back, a granted module is not live, so its menu, screens and actions
    // are not there; given back, it is again. A name no other test uses, so
    // the server-wide set touches nothing else running beside it.
    let db = Db::in_memory().await?;
    workspace(&db, "acme").await?;
    entitlement::grant(&db, "acme", "held_back_probe", None, None).await?;
    assert!(
        entitlement::live(&db, "acme")
            .await?
            .contains("held_back_probe")
    );
    entitlement::hold_back("held_back_probe", true);
    assert!(entitlement::is_held_back("held_back_probe"));
    assert!(
        !entitlement::live(&db, "acme")
            .await?
            .contains("held_back_probe")
    );
    entitlement::hold_back("held_back_probe", false);
    assert!(
        entitlement::live(&db, "acme")
            .await?
            .contains("held_back_probe")
    );
    Ok(())
}

/// What this test process says its build is. The names are no other test's:
/// every file here runs in one process, and the list is said once in it.
fn a_build_of_three() {
    fn fact(key: &str, depends_on: &[&str]) -> entitlement::ModuleFact {
        entitlement::ModuleFact {
            key: key.into(),
            depends_on: depends_on.iter().map(ToString::to_string).collect(),
            tables: vec![format!("{key}_row")],
        }
    }
    entitlement::ask_the_build(|| {
        Ok(vec![
            fact("probe_ground", &[]),
            fact("probe_middle", &["probe_ground"]),
            fact("probe_top", &["probe_middle"]),
        ])
    });
}

/// A module is live with everything it needs and not without it, whichever
/// way the need went: its term ended, it was switched off, or it was never
/// given. No row is written for it, and it is back when the need is. One the
/// server holds back is off by itself and takes nothing with it.
#[tokio::test]
async fn a_module_is_live_only_while_everything_it_needs_is() -> Result<()> {
    a_build_of_three();
    let db = Db::in_memory().await?;
    workspace(&db, "acme").await?;
    let live = async || -> Result<Vec<String>> {
        Ok(entitlement::live(&db, "acme").await?.into_iter().collect())
    };
    let rows = async || -> Result<Vec<String>> {
        Ok(entitlement::list(&db, "acme")
            .await?
            .into_iter()
            .filter(|row| row.module != "probe_ground")
            .map(|row| format!("{row:?}"))
            .collect())
    };
    let whole = ["probe_ground", "probe_middle", "probe_top"];

    entitlement::grant(&db, "acme", "probe_middle", None, None).await?;
    entitlement::grant(&db, "acme", "probe_top", None, None).await?;
    let before = rows().await?;
    assert!(live().await?.is_empty(), "the need has no row at all");

    let ago = chrono::Utc::now() - chrono::Duration::seconds(1);
    let later = chrono::Utc::now() + chrono::Duration::days(1);
    entitlement::grant(&db, "acme", "probe_ground", None, Some(ago)).await?;
    assert!(live().await?.is_empty(), "the need's term has ended");
    entitlement::grant(&db, "acme", "probe_ground", None, Some(later)).await?;
    assert_eq!(live().await?, whole, "the term was extended");

    entitlement::revoke(&db, "acme", "probe_ground").await?;
    assert!(live().await?.is_empty(), "the need is switched off");
    entitlement::grant(&db, "acme", "probe_ground", None, None).await?;
    assert_eq!(live().await?, whole);

    entitlement::hold_back("probe_middle", true);
    let held = live().await;
    entitlement::hold_back("probe_middle", false);
    assert_eq!(
        held?,
        ["probe_ground", "probe_top"],
        "the server holds the middle one back, and that is no missing need"
    );
    assert_eq!(live().await?, whole);

    // Nobody can extend it while it is held back, so its end closes nothing
    // until the server offers it again.
    entitlement::grant(&db, "acme", "probe_middle", None, Some(ago)).await?;
    entitlement::hold_back("probe_middle", true);
    let held = live().await;
    entitlement::hold_back("probe_middle", false);
    assert_eq!(held?, ["probe_ground", "probe_top"], "its term ended too");
    assert_eq!(live().await?, ["probe_ground"], "and it is offered again");
    entitlement::grant(&db, "acme", "probe_middle", None, None).await?;
    assert_eq!(live().await?, whole);

    assert_eq!(rows().await?, before, "nothing was written for the others");
    Ok(())
}

/// A call writes in no read-only module but its own, by whatever way it
/// reaches the table, and nothing of the refused text is stored. It reads
/// there as before, and the platform's own actions write as before.
#[tokio::test]
async fn a_call_does_not_write_in_another_module_that_is_read_only() -> Result<()> {
    a_build_of_three();
    fn both(ctx: Ctx, _: serde_json::Value) -> ActionResult {
        Box::pin(async move {
            ctx.handle()
                .guarded(
                    "CREATE probe_top_row SET n = 1;
                     LET $to = type::record('probe_ground_row', 'one');
                     UPSERT $to SET n = 1",
                )
                .run()
                .await?;
            Ok(serde_json::json!({}))
        })
    }
    fn plainly(ctx: Ctx, _: serde_json::Value) -> ActionResult {
        Box::pin(async move {
            let mut answer = ctx
                .handle()
                .conn()
                .query("RETURN 1; CREATE ONLY probe_ground_row SET n = 1")
                .await?;
            let made: Option<serde_json::Value> = answer.take(1)?;
            Ok(serde_json::json!({ "made": made.is_some() }))
        })
    }
    fn read(ctx: Ctx, _: serde_json::Value) -> ActionResult {
        Box::pin(async move {
            let mut answer = ctx
                .handle()
                .conn()
                .query("RETURN count(SELECT id FROM probe_top_row, probe_ground_row)")
                .await?;
            let rows: Option<i64> = answer.take(0)?;
            Ok(serde_json::json!({ "rows": rows }))
        })
    }
    let action = |name, kind, handler| ActionDef {
        name,
        permission: "partners.write",
        kind,
        confirm: false,
        script_safe: false,
        summary: "A probe",
        personal: &[],
        handler,
    };
    let mut registry = Registry::new();
    registry.add([
        action("probe_top.both", ActionKind::Write, both),
        action("probe_top.plainly", ActionKind::Write, plainly),
        action("probe_top.read", ActionKind::Read, read),
        action("audit.probe", ActionKind::Write, both),
    ])?;

    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    handle
        .conn()
        .query("DEFINE TABLE probe_top_row SCHEMALESS; DEFINE TABLE probe_ground_row SCHEMALESS")
        .await?
        .check()?;
    for module in ["probe_ground", "probe_middle", "probe_top"] {
        entitlement::grant(&db, "acme", module, None, None).await?;
    }
    add_person(&handle, "owner@acme.example", Role::Owner).await?;
    let platform = db.platform().await?;
    entitlement::mark_read_only(&platform, "acme", &["probe_ground".to_string()]).await?;

    let ctx = signed_in(&db, &handle, "acme", "owner@acme.example").await?;
    for name in ["probe_top.both", "probe_top.plainly"] {
        let refused = registry
            .call(&ctx, name, serde_json::json!({}))
            .await
            .expect_err(name);
        assert_eq!(refused.code, "entitlement.read_only", "{name}");
        assert_eq!(refused.status, 403, "{name}");
        assert_eq!(refused.params["module"], "probe_ground", "{name}");
        assert_eq!(refused.params["app"], "probe_ground.module_name", "{name}");
        assert_eq!(refused.params["action"], name);
    }
    let seen = registry
        .call(&ctx, "probe_top.read", serde_json::json!({}))
        .await?;
    assert_eq!(seen["rows"], 0, "neither half was stored");
    registry
        .call(&ctx, "audit.probe", serde_json::json!({}))
        .await?;

    entitlement::clear_read_only_in(&platform, "acme", &["probe_ground".to_string()]).await?;
    let ctx = signed_in(&db, &handle, "acme", "owner@acme.example").await?;
    registry
        .call(&ctx, "probe_top.both", serde_json::json!({}))
        .await?;
    Ok(())
}

/// Outside a call a context writes in no read-only module, whoever it was
/// opened as, and neither does the database a visitor's page is given. A door
/// that has to be heard opens one module by name and no other.
#[tokio::test]
async fn a_door_that_calls_no_action_writes_in_no_read_only_module() -> Result<()> {
    a_build_of_three();
    async fn code(handle: &Handle, module: &str) -> String {
        match handle
            .guarded(format!("CREATE {module}_row SET n = 1"))
            .run()
            .await
        {
            Ok(_) => "written".into(),
            Err(err) => err.code,
        }
    }
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    handle
        .conn()
        .query("DEFINE TABLE probe_top_row SCHEMALESS; DEFINE TABLE probe_ground_row SCHEMALESS")
        .await?
        .check()?;
    for module in ["probe_ground", "probe_middle", "probe_top"] {
        entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let platform = db.platform().await?;
    let both = ["probe_ground".to_string(), "probe_top".to_string()];
    entitlement::mark_read_only(&platform, "acme", &both).await?;

    let files = Store::in_memory();
    let system = Ctx::system(&db, &files, "acme").await?;
    let person = signed_in(&db, &handle, "acme", "owner@example.com").await?;
    for (who, ctx) in [
        ("signed in", person),
        ("system", system.clone()),
        ("operator", Ctx::operator(&db, &files, "acme").await?),
        ("stranger", Ctx::stranger(&db, &files, "acme").await?),
    ] {
        for module in ["probe_ground", "probe_top"] {
            assert_eq!(
                code(ctx.handle(), module).await,
                "entitlement.read_only",
                "{who} in {module}"
            );
        }
    }
    let visitor = xlarge_platform::context::for_a_visitor(&db, &TenantId::parse("acme")?).await?;
    assert_eq!(
        code(&visitor, "probe_ground").await,
        "entitlement.read_only"
    );

    let heard = system.still_writing_in("probe_ground");
    assert_eq!(code(heard.handle(), "probe_ground").await, "written");
    assert_eq!(
        code(heard.handle(), "probe_top").await,
        "entitlement.read_only"
    );
    assert!(heard.is_read_only("probe_ground"), "and it still says so");

    // The server's own hand, for a migration, is free.
    assert_eq!(code(&handle, "probe_top").await, "written");
    Ok(())
}

/// Whether this text writes the table: a statement on it by name or by record,
/// a record id bound to a name first, or the driver's own calls.
fn writes_the_table(text: &str) -> bool {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let after = |word: &str| -> bool {
        one_line.match_indices(word).any(|(at, _)| {
            let rest =
                one_line[at + word.len()..].trim_start_matches([' ', '(', '\'', '"', '⟨', '`']);
            let rest = rest.strip_prefix("ONLY ").unwrap_or(rest);
            let rest = rest.strip_prefix("INTO ").unwrap_or(rest);
            let rest = ["type::record", "type::thing", "type::table"]
                .iter()
                .find_map(|call| rest.strip_prefix(call))
                .unwrap_or(rest)
                .trim_start_matches(['(', '\'', '"', '⟨', '`']);
            rest.strip_prefix("entitlement").is_some_and(|end| {
                !end.starts_with(|next: char| next.is_alphanumeric() || next == '_')
                    && !end.starts_with("::")
            })
        })
    };
    [
        "UPSERT", "UPDATE", "CREATE", "INSERT", "DELETE", "RELATE", "MERGE",
    ]
    .iter()
    .any(|word| after(word))
        || [
            "= type::record(",
            ".upsert",
            ".update",
            ".create",
            ".insert",
            ".delete",
        ]
        .iter()
        .any(|word| after(word))
}

/// One door: every write of a workspace's grants is in `entitlement.rs`, where
/// a module this server holds back is left alone, and there each function that
/// writes asks the guard first. Only a restore writes past it.
#[test]
fn every_write_of_a_grant_goes_through_the_one_door() {
    // Neither gives nor takes a module: a workspace that is gone takes its
    // rows with it, a row moves whole to its module's new key, and a column is
    // filled in where an older build left it out.
    const ELSEWHERE: [&str; 3] = [
        "platform/src/tenant.rs",
        "platform/src/module_rename.rs",
        "platform/schema/platform.surql",
    ];
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut folders = vec![src.clone()];
    let mut writers = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("a folder") {
            let path = entry.expect("an entry").path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if path.is_dir() {
                if !["tests", "node_modules", "dist", "target"].contains(&name)
                    && !name.ends_with("_walks")
                {
                    folders.push(path);
                }
            } else if (name.ends_with(".rs") || name.ends_with(".surql"))
                && !name.ends_with("tests.rs")
                && !name.contains("_walks")
            {
                let text = std::fs::read_to_string(&path).expect("a source file");
                // A file's own tests are at its end.
                let text = text.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
                if writes_the_table(text) {
                    let path = path.strip_prefix(&src).expect("under src");
                    writers.push(path.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    writers.sort();
    let mut known: Vec<&str> = ELSEWHERE.to_vec();
    known.push("platform/src/entitlement.rs");
    known.sort();
    assert_eq!(writers, known, "a grant is written outside its door");

    let door = std::fs::read_to_string(src.join("platform/src/entitlement.rs")).expect("the door");
    let door = door.split("#[cfg(test)]").next().unwrap_or_default();
    let writing = ["SWITCH_ON)", "SWITCH_OFF)", "GIVE)"];
    let past_the_guard: Vec<&str> = door
        .split("pub async fn ")
        .skip(1)
        .filter_map(|rest| rest.split("\n}\n").next())
        .filter(|body| writes_the_table(body) || writing.iter().any(|one| body.contains(one)))
        .filter(|body| !body.contains("leave_held(") && !body.contains("offered("))
        .filter_map(|body| body.split('(').next())
        .collect();
    assert_eq!(past_the_guard, ["restore"]);
}
