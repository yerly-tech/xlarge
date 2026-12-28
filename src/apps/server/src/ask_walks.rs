use crate::walk_helpers::ready;
use serde_json::{Value, json};
use xlarge_platform::{context::Ctx, identity::Role};

async fn ask(registry: &xlarge_platform::registry::Registry, ctx: &Ctx, words: &str) -> Value {
    registry
        .call(ctx, "shell.ask", json!({"text":words}))
        .await
        .unwrap()
}

#[tokio::test]
async fn no_wrong_record_in_three_languages() {
    let f = ready().await;
    crate::crm_walks::granted(&f).await;
    let token = f.owner().await;
    let owner = Ctx::open(&f.db, &f.files, "acme", &token).await.unwrap();
    let registry = crate::modules::registry().unwrap();
    // turkish-on-purpose: names keep their spelling across all three languages.
    let names = [
        "Acme",
        "Acme Export",
        "add customer Acme",
        "O'Neil",
        "D’Angelo",
        "İstanbul Gıda",
        "Işık",
        "Straße",
        "Müller",
        "Depot 7",
        "Depot 71",
        "Ada",
        "A 9",
        "B2B",
        "Zürich",
        "Nova",
        "Deniz",
        "Ankara",
        "Lima",
        "Ada Ltd",
        "Köln",
        "One",
        "Two",
        "Three",
        "Four",
        "Five",
        "Six",
        "Seven",
        "Eight",
        "Nine",
        "Ten",
        "North",
        "South",
        "East",
        "West",
        "Blue",
        "Green",
        "Gold",
        "Sky",
        "Moon",
        "Sun",
    ];
    let company = xlarge_platform::identity::company_of(owner.handle(), "the")
        .await
        .unwrap();
    let own = company.partner.expect("the company's partner");
    let mut rows = vec![];
    for name in names {
        let row = registry
            .call(&owner, "partners.create", json!({"name":name}))
            .await
            .unwrap();
        rows.push(row);
    }
    // turkish-on-purpose: the actual registered phrases, with case and suffixes.
    for (lang, template, list, write) in [
        (
            "en",
            "OPEN customer {}",
            "Show leads",
            "add customer Invisible",
        ),
        (
            "tr",
            "{} müşterisini aç",
            "ADAYLARI GÖSTER",
            "Invisible adında müşteri ekle",
        ),
        (
            "de",
            "Kunden {} öffnen",
            "LEADS ANZEIGEN",
            "Kunden Invisible anlegen",
        ),
    ] {
        let ctx = owner.clone().with_language(lang);
        let mut wrong = 0;
        for row in &rows {
            let name = row["name"].as_str().unwrap();
            let sentence = template.replace("{}", name);
            let result = ask(&registry, &ctx, &sentence).await;
            assert_eq!(result["screen"], "screen:partners.partner");
            // The customer and our own company have the same folded name.
            if name == "Acme" {
                assert_eq!(result["kind"], "choose");
                let choices = result["choices"].as_array().unwrap();
                assert_eq!(choices.len(), 2);
                assert!(
                    choices
                        .iter()
                        .any(|choice| choice["about"]["id"] == row["id"])
                );
                assert!(
                    choices
                        .iter()
                        .any(|choice| choice["title"] == company.name
                            && choice["about"]["id"] == own),
                    "{choices:?}"
                );
                assert!(result.get("about").is_none());
                continue;
            }
            if result["about"]["id"] != row["id"] {
                eprintln!("{lang} {name} {result}");
                wrong += 1;
            }
        }
        assert_eq!(wrong, 0, "{lang}");
        assert_eq!(
            ask(&registry, &ctx, list).await["screen"],
            "screen:crm.leads"
        );
        let answer = ask(&registry, &ctx, write).await;
        assert_eq!(
            answer,
            json!({"kind":"write","screen":"screen:partners.form"})
        );
        let missing = ask(&registry, &ctx, &template.replace("{}", "Invisible")).await;
        assert_eq!(missing["kind"], "missing");
        assert_eq!(missing["field"], "id");
        assert!(!missing.to_string().contains("Invisible"));
        for invalid in ["", "nonsense", &format!("please {list}"), &"x".repeat(4096)] {
            assert_eq!(ask(&registry, &ctx, invalid).await, json!({"kind":"none"}));
        }
    }
    // turkish-on-purpose: suffixes must survive a name containing an apostrophe.
    for (words, i) in [
        ("İSTANBUL GIDA'yı müşterisini aç", 5),
        ("O'Neil’e müşterisini aç", 3),
        ("ANKARA`ya müşterisini aç", 17),
    ] {
        assert_eq!(
            ask(&registry, &owner.clone().with_language("tr"), words).await["about"]["id"],
            rows[i]["id"]
        );
    }
    for _ in 0..7 {
        registry
            .call(&owner, "partners.create", json!({"name":"Twin"}))
            .await
            .unwrap();
    }
    let answer = ask(&registry, &owner, "open customer Twin").await;
    let choices = answer["choices"].as_array().unwrap();
    assert_eq!(choices.len(), 5);
    assert_eq!(answer["more"], 2);
    assert_eq!(
        choices
            .iter()
            .map(|c| c["detail"].as_str().unwrap())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        5
    );
}

#[tokio::test]
async fn only_a_person_with_the_right_can_ask() {
    let f = ready().await;
    let token = f.owner().await;
    let owner = Ctx::open(&f.db, &f.files, "acme", &token).await.unwrap();
    let registry = crate::modules::registry().unwrap();
    let input = json!({"text":"show leads"});
    assert!(
        registry
            .call(&owner.as_an_agent(), "shell.ask", input.clone())
            .await
            .is_err()
    );
    assert!(!crate::mcp::tool_names(&registry).contains_key("shell_ask"));
    let key = xlarge_platform::apikeys::add(
        &owner,
        xlarge_platform::apikeys::NewKey {
            name: "lookup".into(),
            person: "owner@example.com".into(),
            expires_on: None,
        },
    )
    .await
    .unwrap();
    let key = Ctx::open(&f.db, &f.files, "acme", &key.secret)
        .await
        .unwrap();
    assert!(registry.call(&key, "shell.ask", input).await.is_err());
    let staff_token = f.joins(Role::Staff).await;
    let staff = Ctx::open(&f.db, &f.files, "acme", &staff_token)
        .await
        .unwrap();
    assert!(registry.authorize(&staff, "partners.create").is_err());
    assert_eq!(
        ask(&registry, &staff, "add customer Acme").await,
        ask(&registry, &staff, "unknown").await
    );
    xlarge_platform::identity::set_modules(owner.handle(), "staff@example.com", Some(vec![]))
        .await
        .unwrap();
    let narrowed = Ctx::open(&f.db, &f.files, "acme", &staff_token)
        .await
        .unwrap();
    assert!(registry.authorize(&narrowed, "partners.get").is_err());
    assert_eq!(
        ask(&registry, &narrowed, "open customer Acme").await,
        json!({"kind":"none"})
    );
    assert_eq!(
        ask(&registry, &owner, "open customer").await,
        json!({"kind":"clarify"})
    );
    assert_eq!(
        ask(&registry, &owner, "add customer").await,
        json!({"kind":"clarify"})
    );
    let (status, _) = f.post(f.action("shell.ask"), None).await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn another_companys_lead_is_as_absent_as_an_unknown_name() {
    let f = ready().await;
    crate::crm_walks::granted(&f).await;
    let token = f.owner().await;
    let owner = Ctx::open(&f.db, &f.files, "acme", &token).await.unwrap();
    let mut registry = crate::modules::registry().unwrap();
    let row = registry
        .call(&owner, "crm.create", json!({"title":"Hidden"}))
        .await
        .unwrap();
    registry
        .call(
            &owner,
            "identity.add_company",
            json!({"id":"north","name":"North"}),
        )
        .await
        .unwrap();
    let other = crate::company_reads_walks::only_in(&f, "north").await;
    let manifest = xlarge_platform::manifest::ModuleManifest::parse(
        r#"
key="crm"
name="Leads"
group="commercial"
edition="community"
schema_version=1
[[spoken]]
action="crm.lead"
screen="crm.lead"
phrases={en=["find lead {id}"], de=["Kontakt {id}"], tr=["{id} bul"]}
fields={id="record:crm.leads"}
"#,
    )
    .unwrap();
    registry.declare_spoken(&manifest).unwrap();
    let found = ask(&registry, &owner, "find lead Hidden").await;
    assert_eq!(found["about"]["id"], row["id"], "{found}");
    let absent = ask(&registry, &other, "find lead Hidden").await;
    assert_eq!(absent, ask(&registry, &other, "find lead Nobody").await);
    assert_eq!(absent["kind"], "missing");
}

/// Ten thousand customers in one statement, the oldest first: the list is
/// newest first, so a low number is on its last page.
async fn ten_thousand_customers(owner: &Ctx, named: &[(usize, &str)]) {
    let names: Vec<String> = (0..10_000)
        .map(|n| {
            named
                .iter()
                .find(|(at, _)| *at == n)
                .map_or_else(|| format!("Customer {n}"), |(_, name)| (*name).to_string())
        })
        .collect();
    owner
        .handle()
        .conn()
        .query(
            "FOR $n IN 0..array::len($names) {
                 CREATE type::record('partner', string::concat('n', <string>(10000 + $n)))
                 SET code = string::concat('N-', <string>$n), name = $names[$n]
                 RETURN NONE;
             };",
        )
        .bind(("names", names))
        .await
        .unwrap()
        .check()
        .unwrap();
}

#[tokio::test]
async fn the_only_customer_of_a_name_opens_among_ten_thousand() {
    let f = ready().await;
    crate::crm_walks::granted(&f).await;
    let token = f.owner().await;
    let owner = Ctx::open(&f.db, &f.files, "acme", &token).await.unwrap();
    let registry = crate::modules::registry().unwrap();
    // turkish-on-purpose: the two Turkish I's make four names of one key.
    ten_thousand_customers(
        &owner,
        &[
            (0, "Işıl İnşaat"),
            (1, "İşil Inşaat"),
            (2, "Twin"),
            (3, "Twin"),
            (4, "Twin"),
            (5, "Gone"),
            // The accent as a letter and a mark, the way some files spell it.
            (6, "Mu\u{308}nchen  Depot"),
            (7, "O'Neil"),
            (9_999, "Twin"),
        ],
    )
    .await;
    // Rows the list does not show: put away, or an address of a company.
    owner
        .handle()
        .conn()
        .query(
            "UPDATE partner:n10003, partner:n10005 SET archived = true, version += 1;
             UPDATE partner:n10004 SET relation = 'contact', parent = partner:n10000, version += 1;",
        )
        .await
        .unwrap()
        .check()
        .unwrap();

    // turkish-on-purpose: case and suffixes as a person types them.
    for (lang, words, id) in [
        ("tr", "IŞIL İNŞAAT müşterisini aç", "n10000"),
        ("tr", "ışıl inşaat'ı müşterisini aç", "n10000"),
        ("tr", "işil ınşaat müşterisini aç", "n10001"),
        ("tr", "O'Neil’i müşterisini aç", "n10007"),
        ("en", "open customer customer 4321", "n14321"),
        ("en", "open customer MÜNCHEN depot", "n10006"),
        ("de", "Kunden München Depot öffnen", "n10006"),
        ("de", "Kunden Customer 8 öffnen", "n10008"),
    ] {
        let ctx = owner.clone().with_language(lang);
        let began = std::time::Instant::now();
        let answer = ask(&registry, &ctx, words).await;
        eprintln!("{words}: {:?}", began.elapsed());
        assert_eq!(answer["kind"], "open", "{words}: {answer}");
        assert_eq!(answer["about"]["id"], id, "{words}: {answer}");
    }

    // The two the list shows, and no word of the two it does not.
    let twins = ask(&registry, &owner, "open customer twin").await;
    assert_eq!(twins["kind"], "choose", "{twins}");
    assert_eq!(twins["more"], 0, "{twins}");
    let ids: Vec<_> = twins["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|choice| choice["about"]["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["n19999", "n10002"]);
    let unknown = ask(&registry, &owner, "open customer Nope").await;
    assert_eq!(unknown["kind"], "missing", "{unknown}");
    assert_eq!(ask(&registry, &owner, "open customer Gone").await, unknown);

    // A new name is found at once, and the old one is nobody's.
    registry
        .call(
            &owner,
            "partners.update",
            json!({"id":"n10008","version":1,"name":"Renamed"}),
        )
        .await
        .unwrap();
    let renamed = ask(&registry, &owner, "open customer renamed").await;
    assert_eq!(renamed["about"]["id"], "n10008", "{renamed}");
    let before = ask(&registry, &owner, "open customer Customer 8").await;
    assert_eq!(before["kind"], "missing", "{before}");
}

#[test]
fn generated_sentences_never_name_two_actions() {
    use xlarge_platform::registry::spoken::{Reading, read};
    let registry = crate::modules::registry().unwrap();
    for lang in ["en", "de", "tr"] {
        let phrases: Vec<_> = registry
            .spoken()
            .flat_map(|entry| &entry.phrases[lang])
            .collect();
        for phrase in &phrases {
            for a in &phrases {
                for b in &phrases {
                    for value in [format!("{a} {b}"), format!("{a}\t{b} Acme"), String::new()] {
                        let sentence = phrase.replace("{id}", &value).replace("{name}", &value);
                        assert!(
                            registry
                                .spoken()
                                .filter(|entry| !matches!(
                                    read(&sentence, lang, [*entry]),
                                    Reading::None
                                ))
                                .count()
                                <= 1
                        );
                    }
                }
            }
        }
    }
}
