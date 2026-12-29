//! Owners who stop being one at the same moment, in every pair and every three
//! of the ways there are, and an owner who is made while another leaves: one
//! is always left, and whoever is refused is told so in words.

use std::collections::BTreeMap;

use tokio::sync::Barrier;
use xlarge_platform::ldap::{self, Directory, Found};

use super::*;

/// How an owner stops being one: by the server or a screen, with a second
/// person's yes, by themselves, or because the directory says so as they
/// sign in.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    Lowered,
    LoweredWithAYes,
    Closed,
    ClosedWithAYes,
    Deleted,
    Directory,
}

const WAYS: [Way; 6] = [
    Way::Lowered,
    Way::LoweredWithAYes,
    Way::Closed,
    Way::ClosedWithAYes,
    Way::Deleted,
    Way::Directory,
];

/// A directory where everybody is, in no group: whoever signs in is staff.
struct Book;

impl Directory for Book {
    async fn bind(&self, _dn: &str, _password: &str) -> Result<bool> {
        Ok(true)
    }

    async fn search(&self, dn: &str, _: &str, _: &str, _: &str) -> Result<Vec<Found>> {
        Ok(vec![Found {
            dn: dn.into(),
            groups: Vec::new(),
            id: None,
        }])
    }
}

const PEOPLE: &str = "uid={email},ou=people,dc=acme,dc=example";

async fn with_a_directory() -> Result<Ready> {
    let ready = ready().await?;
    ldap::set(
        &ready.handle,
        ldap::Setting {
            url: "ldaps://directory.acme.example".into(),
            starttls: false,
            mode: "dn".into(),
            base: None,
            filter: None,
            bind_dn: None,
            user_dn: Some(PEOPLE.into()),
            password: None,
            version: None,
        },
    )
    .await?;
    Ok(ready)
}

/// The only owners there are, each with a password of their own and an entry
/// in the directory. Whoever was an owner before is gone.
async fn the_owners(ready: &Ready, many: usize) -> Result<Vec<Account>> {
    let mut owners = Vec::new();
    for n in 0..many {
        let one = xlarge_platform::ids::new_id().to_lowercase();
        let email = format!("owner-{n}-{one}@acme.com");
        let made = identity::create_user(
            &ready.handle,
            NewUser {
                email: email.clone(),
                name: email.clone(),
                role: Role::Owner,
                password: None,
            },
        )
        .await?;
        ready
            .handle
            .guarded(
                "UPDATE type::record('app_user', $id) SET state = 'active', password_hash =
                     (SELECT VALUE password_hash FROM ONLY app_user
                          WHERE email = 'manager@acme.com' LIMIT 1);
                 CREATE ldap_person SET user = type::record('app_user', $id), dn = $dn;",
            )
            .bind("id", &made.id)
            .bind("dn", ldap::person_dn(PEOPLE, &email))
            .run()
            .await?;
        owners.push(Account { email, id: made.id });
    }
    let kept: Vec<&str> = owners.iter().map(|who| who.id.as_str()).collect();
    ready
        .handle
        .guarded(
            "DELETE app_user WHERE email != 'manager@acme.com'
                 AND !(record::id(id) IN $kept);",
        )
        .bind("kept", kept)
        .run()
        .await?;
    Ok(owners)
}

async fn goes(handle: &Handle, email: &str, id: &str, way: Way) -> Result<()> {
    let with_a_yes = async |action: &str, input: serde_json::Value| {
        let effect = xlarge_platform::actions::sensitive_effects()
            .into_iter()
            .find(|effect| effect.action == action)
            .expect("it can wait for a yes");
        let run = handle.guarded(effect.body).bind("about", id);
        run.bind("input", input).run().await.map(|_| ())
    };
    match way {
        Way::Lowered => identity::set_role(handle, email, Role::Staff)
            .await
            .map(|_| ()),
        Way::LoweredWithAYes => with_a_yes("identity.set_role", json!({"role": "manager"})).await,
        Way::Closed => identity::set_state(handle, email, identity::UserState::Disabled)
            .await
            .map(|_| ()),
        Way::ClosedWithAYes => with_a_yes("identity.disable", json!({"email": email})).await,
        Way::Deleted => identity::delete_account(handle, id).await,
        Way::Directory => ldap::sign_in_with(handle, &Book, email, "their own")
            .await
            .map(|_| ()),
    }
}

async fn owners_left(handle: &Handle) -> Result<i64> {
    let count: Option<i64> = handle
        .guarded("RETURN count(SELECT id FROM app_user WHERE role = 'owner' AND state = 'active');")
        .run()
        .await?
        .answer()?;
    Ok(count.unwrap_or_default())
}

/// What the rounds came to: how many ended with so many owners, and how many
/// were answered with what.
#[derive(Debug, Default)]
struct Tally {
    left: BTreeMap<i64, usize>,
    told: BTreeMap<String, usize>,
}

/// All the owners there are leave at one moment, `rounds` times each.
async fn all_leave(ready: &Ready, together: &[Vec<Way>], rounds: usize) -> Result<Tally> {
    let mut tally = Tally::default();
    for ways in together {
        for _ in 0..rounds {
            let owners = the_owners(ready, ways.len()).await?;
            let start = Arc::new(Barrier::new(ways.len()));
            let going: Vec<_> = owners
                .into_iter()
                .zip(ways.clone())
                .map(|(who, way)| {
                    let (handle, start) = (ready.handle.clone(), Arc::clone(&start));
                    tokio::spawn(async move {
                        start.wait().await;
                        goes(&handle, &who.email, &who.id, way).await
                    })
                })
                .collect();
            for one in going {
                let told = match one.await.expect("nobody panics") {
                    Ok(()) => "ok".to_string(),
                    Err(err) => err.code.clone(),
                };
                *tally.told.entry(told).or_default() += 1;
            }
            let left = owners_left(&ready.handle).await?;
            if left != 1 {
                println!("{ways:?}: {left} left");
            }
            *tally.left.entry(left).or_default() += 1;
        }
    }
    Ok(tally)
}

fn every_pair() -> Vec<Vec<Way>> {
    let mut pairs = Vec::new();
    for (n, one) in WAYS.into_iter().enumerate() {
        pairs.extend(WAYS[n..].iter().map(|other| vec![one, *other]));
    }
    pairs
}

fn every_three() -> Vec<Vec<Way>> {
    let mut threes = Vec::new();
    for (n, one) in WAYS.into_iter().enumerate() {
        for (m, other) in WAYS.into_iter().enumerate().skip(n) {
            threes.extend(WAYS[m..].iter().map(|third| vec![one, other, *third]));
        }
    }
    threes
}

fn one_is_left(tally: &Tally) {
    println!("{tally:?}");
    assert_eq!(tally.left.keys().collect::<Vec<_>>(), [&1], "{tally:?}");
    for told in tally.told.keys() {
        assert!(
            matches!(told.as_str(), "ok" | "identity.last_owner"),
            "{tally:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn owners_who_leave_at_once_in_any_two_or_three_ways_leave_one() -> Result<()> {
    let ready = with_a_directory().await?;
    one_is_left(&all_leave(&ready, &every_pair(), 1).await?);
    one_is_left(&all_leave(&ready, &every_three(), 1).await?);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "minutes: thirty rounds of every pair and every three"]
async fn thirty_rounds_of_every_two_and_three_ways() -> Result<()> {
    let ready = with_a_directory().await?;
    one_is_left(&all_leave(&ready, &every_pair(), 30).await?);
    one_is_left(&all_leave(&ready, &every_three(), 30).await?);
    Ok(())
}

/// The rounds do race: the rule of version 115, which wrote no row, leaves
/// nobody in some of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement: whether the rounds above race at all"]
async fn the_rule_before_116_leaves_nobody_in_some_rounds() -> Result<()> {
    let ready = with_a_directory().await?;
    let before = include_str!("../fixtures/tenant-schema-v115.surql");
    let from = before
        .find("DEFINE EVENT OVERWRITE last_owner_stays")
        .expect("the rule");
    let rule = &before[from..];
    let rule = &rule[..rule.find("\n    };\n").expect("its end") + 7];
    ready
        .handle
        .conn()
        .query(rule)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let tally = all_leave(&ready, &every_pair(), 10).await?;
    println!("{tally:?}");
    assert!(tally.left.contains_key(&0), "{tally:?}");
    Ok(())
}

/// Somebody becomes an owner, by a role or by being opened again, as the only
/// one leaves. Either the one who leaves is refused or the other is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_owner_made_while_another_leaves_counts() -> Result<()> {
    let ready = with_a_directory().await?;
    let mut left = BTreeMap::<i64, usize>::new();
    for (round, way) in WAYS.into_iter().cycle().take(60).enumerate() {
        let owners = the_owners(&ready, 2).await?;
        let (goer, comer) = (&owners[0], &owners[1]);
        let reopened = round % 12 >= 6;
        if reopened {
            identity::set_state(&ready.handle, &comer.email, identity::UserState::Disabled).await?;
        } else {
            identity::set_role(&ready.handle, &comer.email, Role::Staff).await?;
        }
        let (gone, made) = tokio::join!(goes(&ready.handle, &goer.email, &goer.id, way), async {
            if reopened {
                let active = identity::UserState::Active;
                identity::set_state(&ready.handle, &comer.email, active).await
            } else {
                identity::set_role(&ready.handle, &comer.email, Role::Owner).await
            }
        });
        made?;
        if let Err(err) = gone {
            assert_eq!(err.code, "identity.last_owner", "{way:?}");
        }
        *left.entry(owners_left(&ready.handle).await?).or_default() += 1;
    }
    println!("{left:?}");
    assert!(!left.contains_key(&0), "{left:?}");
    Ok(())
}

/// A takeout carries the rule and not its row, and the copy keeps an owner too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restored_copy_keeps_an_owner_too() -> Result<()> {
    let mut ready = with_a_directory().await?;
    let files = Store::in_memory();
    all_leave(&ready, &[vec![Way::Lowered, Way::Closed]], 1).await?;
    let takeout = tenant::export(&ready.db, &files, "acme").await?;
    assert!(!takeout.contains("owner_leaving:"), "its row stays here");
    let copy = tenant::import(&ready.db, &files, "copy", "Copy", &takeout).await?;
    // As the door's restore does before it opens the copy: an import carries no
    // event, and this build's rules are read again.
    ready.handle = ready.db.tenant(&copy.id()?).await?;
    ready
        .handle
        .conn()
        .query(format!("DELETE {}", xlarge_platform::schema::VERSION_TABLE))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    identity::migrate(&ready.handle).await?;
    one_is_left(&all_leave(&ready, &[vec![Way::Lowered, Way::Deleted]], 5).await?);
    Ok(())
}
