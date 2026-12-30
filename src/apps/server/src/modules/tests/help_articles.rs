#![cfg(test)]
//! YerlyBot's articles and the questions they are found by (spec 036).

/// YerlyBot's articles (spec 036): every one reads, is written in every
/// language the product speaks with the same module and screens in each,
/// and names a module and screens this build has. An article about a
/// screen that was renamed is offered nowhere and found by nobody, so it
/// fails here instead.
#[tokio::test]
async fn every_help_article_reads_in_every_language_about_what_this_build_has() {
    let library = xlarge_platform::help::Library::open(&super::help())
        .await
        .expect("every article reads, each once a language");
    let modules: Vec<String> = super::manifests()
        .expect("the manifests")
        .into_iter()
        .map(|manifest| manifest.key)
        .collect();
    let screens: Vec<&str> = super::surfaces().iter().map(|(name, _)| *name).collect();
    let mut seen: std::collections::BTreeMap<String, Vec<&xlarge_platform::help::Article>> =
        std::collections::BTreeMap::new();
    for article in library.every_version() {
        seen.entry(article.id.clone()).or_default().push(article);
    }
    assert!(!seen.is_empty());
    for (id, versions) in &seen {
        let mut languages: Vec<&str> = versions.iter().map(|a| a.lang.as_str()).collect();
        languages.sort_unstable();
        let mut wanted = xlarge_platform::i18n::LANGUAGES.to_vec();
        wanted.sort_unstable();
        assert_eq!(languages, wanted, "{id} is not written in every language");
        let first = versions[0];
        assert!(
            modules.contains(&first.module)
                || xlarge_platform::entitlement::is_platform(&first.module),
            "{id} names {}, which is no module of this build",
            first.module
        );
        assert!(
            id.starts_with(&format!("{}.", first.module)) || first.module == "platform",
            "{id} is not named after its module {}",
            first.module
        );
        assert!(!first.screens.is_empty(), "{id} is about no screen");
        for screen in &first.screens {
            assert!(
                screens.contains(&screen.as_str()),
                "{id} names {screen}, which is no screen"
            );
        }
        for other in &versions[1..] {
            assert_eq!(
                (&other.module, &other.screens),
                (&first.module, &first.screens),
                "{id} in {} is not about what it is about in {}",
                other.lang,
                first.lang
            );
        }
    }
}

/// Every module in this build has something to say in the bubble.
#[test]
fn every_module_in_this_build_ships_help() {
    let library = super::help();
    for manifest in super::manifests().expect("the manifests") {
        let named = format!("module = \"{}\"", manifest.key);
        assert!(
            library.iter().any(|article| article.contains(&named)),
            "{} ships no help article",
            manifest.key
        );
    }
}

/// Every help page on disk reaches the bot: each `.md` file in the
/// platform's, the server's and each built module's `help/` folder is one
/// of the articles this build compiles in. A page written but left out of
/// its crate's `HELP` is found by nobody, so it fails here instead.
#[test]
fn every_help_page_on_disk_is_compiled_in() {
    let library = super::help();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut folders = vec![root.join("help"), root.join("../../platform/help")];
    let built: Vec<String> = super::manifests()
        .expect("the manifests")
        .into_iter()
        .map(|manifest| manifest.key)
        .collect();
    let modules = root.join("../../modules");
    for entry in std::fs::read_dir(&modules).expect("the modules folder") {
        let folder = entry.expect("a module folder").path();
        let Ok(text) = std::fs::read_to_string(folder.join("module.toml")) else {
            continue;
        };
        let manifest: toml::Value = toml::from_str(&text).expect("a module.toml reads");
        let key = manifest.get("key").and_then(|key| key.as_str());
        if key.is_some_and(|key| built.iter().any(|b| b == key)) {
            folders.push(folder.join("help"));
        }
    }
    let mut checked = 0;
    let mut missing = Vec::new();
    for folder in folders {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries {
            let path = entry.expect("a help page").path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                continue;
            }
            let page = std::fs::read_to_string(&path).expect("a help page reads");
            checked += 1;
            if !library.contains(&page.as_str()) {
                missing.push(path.display().to_string());
            }
        }
    }
    assert!(checked > 0, "no help page was found on disk");
    missing.sort();
    assert!(
        missing.is_empty(),
        "help pages on disk that no HELP compiles in: {missing:#?}"
    );
}

#[derive(serde::Deserialize)]
struct Question {
    article: String,
    query: String,
    lang: Option<String>,
}

impl Question {
    fn language(&self) -> &str {
        self.lang.as_deref().unwrap_or("tr")
    }
}

fn questions(text: &str) -> Vec<Question> {
    #[derive(serde::Deserialize)]
    struct Pairs {
        pairs: Vec<Question>,
    }
    toml::from_str::<Pairs>(text)
        .expect("the frozen pairs")
        .pairs
}

/// Keep the original fixture intact. Only the vertical's questions go
/// with it (spec 207). A missing article of a built module still fails.
fn meaning_pairs() -> Vec<Question> {
    let verticals = super::not_carried_but_used();
    let mut pairs = questions(include_str!("../../../tests/fixtures/meaning-pairs.toml"));
    pairs.retain(|pair| !verticals.contains(pair.article.split('.').next().unwrap_or_default()));
    pairs
}

fn multilingual_pairs() -> Vec<Question> {
    questions(include_str!(
        "../../../tests/fixtures/meaning-multilingual.toml"
    ))
}

// turkish-on-purpose: Turkish words are folded and stopped as the measure was written
/// Compare the first five letters, lowercased in the article's language
/// and folded as in the original Turkish measurement.
fn stems_of(lang: &str, text: &str) -> std::collections::BTreeSet<String> {
    const STOP: [&str; 14] = [
        "ve", "ile", "bir", "bu", "su", "icin", "gibi", "da", "de", "ya", "mi", "ne", "nasil",
        "nereye",
    ];
    let lowered = xlarge_platform::help::lowered(lang, text);
    lowered
        .split(|c: char| !c.is_alphanumeric())
        .map(|word| {
            word.chars()
                .map(|c| match c {
                    'ç' => 'c',
                    'ğ' => 'g',
                    'ı' | 'î' => 'i',
                    'ö' => 'o',
                    'ş' => 's',
                    'ü' | 'û' => 'u',
                    'â' => 'a',
                    other => other,
                })
                .collect::<String>()
        })
        .filter(|word| {
            word.chars().count() >= 3 && (lang != "tr" || !STOP.contains(&word.as_str()))
        })
        .map(|word| word.chars().take(5).collect())
        .collect()
}

/// Measure the list a person sees on both sets with one index (ADR 0034).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the model: just meaning-check"]
async fn the_frozen_questions_find_their_article_in_the_list_shown() {
    let folder = std::env::var("XLARGE_MEANING_MODEL").expect("XLARGE_MEANING_MODEL");
    let model = xlarge_meaning::Model::open(std::path::Path::new(&folder)).expect("the model");
    let started = std::time::Instant::now();
    let library = xlarge_platform::help::Library::open_with_meaning(
        &super::help(),
        std::sync::Arc::new(model),
    )
    .await
    .expect("the library");
    println!("MEANING indexed_ms={}", started.elapsed().as_millis());
    let frozen = measure(&library, "frozen", &meaning_pairs()).await;
    let multilingual = measure(&library, "multilingual", &multilingual_pairs()).await;
    // Keep the original 60% target on the 27 articles still here.
    assert!(
        frozen >= 17,
        "{frozen} of 27 frozen questions in the first three"
    );
    assert!(
        multilingual >= 15,
        "{multilingual} of 30 multilingual questions in the first three"
    );
}

async fn measure(
    library: &xlarge_platform::help::Library,
    name: &str,
    pairs: &[Question],
) -> usize {
    let (mut first, mut three, mut missed) = (0, 0, Vec::new());
    let mut times = Vec::new();
    for pair in pairs {
        let query = &pair.query;
        let wanted = &pair.article;
        let asked = std::time::Instant::now();
        let found: Vec<_> = library
            .search(query, pair.language())
            .await
            .expect("a search")
            .into_iter()
            .take(3)
            .map(|article| &article.id)
            .collect();
        times.push(asked.elapsed());
        match found.iter().position(|&id| id == wanted) {
            Some(0) => {
                first += 1;
                three += 1;
            }
            Some(_) => three += 1,
            None => missed.push(format!("{query:?}: {found:?}, not {wanted}")),
        }
    }
    times.sort();
    println!(
        "MEANING {name} first={first} three={three} of {} query_ms_median={} query_ms_max={} missed={missed:#?}",
        pairs.len(),
        times[times.len() / 2].as_millis(),
        times[times.len() - 1].as_millis(),
    );
    three
}

/// The two sets cover different articles. The original questions predate
/// the examples, so only the second set checks those too (ADR 0034).
#[tokio::test]
async fn the_meaning_pairs_share_no_word_with_their_article() {
    use xlarge_platform::help::Block;
    let library = xlarge_platform::help::Library::open(&super::help())
        .await
        .expect("the library");
    let pairs = meaning_pairs();
    assert_eq!(pairs.len(), 27, "only the three laboratory pairs left");
    let other = multilingual_pairs();
    assert_eq!(other.len(), 30);
    for lang in ["tr", "de", "en"] {
        assert_eq!(
            other
                .iter()
                .filter(|q| q.lang.as_deref() == Some(lang))
                .count(),
            10
        );
    }
    let mut articles = std::collections::BTreeSet::new();
    let mut sharing = Vec::new();
    for pair in pairs.iter().chain(&other) {
        let id = &pair.article;
        let query = &pair.query;
        assert!(articles.insert(id), "repeated target {id}");
        let lang = pair.language();
        let article = library
            .article(id, lang)
            .unwrap_or_else(|| panic!("{id} has no article"));
        assert_eq!(article.lang, lang, "{id}");
        let mut words = article.title.clone();
        if pair.lang.is_some() {
            words.push(' ');
            words.push_str(&article.asks.join(" "));
        }
        for block in &article.blocks {
            let spans: Vec<&xlarge_platform::help::Span> = match block {
                Block::Heading { text } => {
                    words.push(' ');
                    words.push_str(text);
                    continue;
                }
                Block::Paragraph { spans } => spans.iter().collect(),
                Block::Steps { items } | Block::Points { items } => {
                    items.iter().flatten().collect()
                }
            };
            for span in spans {
                words.push(' ');
                words.push_str(&span.text);
            }
        }
        let shared: Vec<String> = stems_of(lang, query)
            .intersection(&stems_of(lang, &words))
            .cloned()
            .collect();
        if !shared.is_empty() {
            sharing.push(format!("{query:?} shares {shared:?} with {id}"));
        }
    }
    assert!(sharing.is_empty(), "{sharing:#?}");
}

// turkish-on-purpose: the questions are asked in the three languages
/// A query that starts with a common word still narrows the list.
#[tokio::test]
async fn a_small_word_does_not_bring_every_article() {
    let library = xlarge_platform::help::Library::open(&super::help())
        .await
        .expect("the library");
    for (lang, query) in [
        ("de", "Einrichtung"),
        ("de", "Einladung"),
        ("de", "Wasser"),
        ("en", "canteen"),
        ("en", "these"),
        ("en", "forecast"),
        ("tr", "kurulum"),
    ] {
        let every = library.all(lang).len();
        let found = library.search(query, lang).await.expect("a search").len();
        assert!(found * 4 < every, "{query:?} found {found} of {every}");
    }
}

// turkish-on-purpose: questions and short forms in each language of the build
#[tokio::test]
async fn short_words_and_questions_find_their_articles() {
    let library = xlarge_platform::help::Library::open(&super::help())
        .await
        .expect("the library");
    for (lang, query, wanted, limit) in [
        ("en", "taxes", "tax.rates", 1),
        // Beside the article on people, which says whose an API key is.
        ("en", "apis", "payment.about", 2),
        ("en", "pdfs", "invoice.issue", 8),
        ("en", "gases", "equipment.energy", 1),
        ("en", "erps", "erp_import.about", 1),
        ("en", "buying", "manufacturing.planning", 1),
        ("en", "paying", "payroll.about", 1),
        ("en", "running", "payroll.about", 1),
        ("en", "order", "sales.order", 1),
        ("en", "how do I set up taxes", "tax.rates", 1),
        ("en", "how do I add a customer", "partners.add", 3),
        ("en", "how do I move stock", "stock.transfer", 3),
        ("de", "APIs", "payment.about", 2),
        ("de", "PDFs", "invoice.issue", 8),
        ("de", "Gase", "equipment.energy", 1),
        ("de", "ERPs", "erp_import.about", 1),
        ("de", "Einrichtung", "mail.server", 8),
        ("tr", "kdvli", "accounting.books", 1),
        ("tr", "stok sayımı nasıl yapılır", "stock.count", 1),
        ("tr", "nasıl müşteri eklerim", "partners.add", 3),
        // First, because YerlyBot reads the first article first.
        ("tr", "faturayı nasıl keserim", "invoice.issue", 1),
        ("tr", "ilk faturamı nasıl keserim", "invoice.issue", 1),
        ("tr", "ilk faturamı nasıl keseriz", "invoice.issue", 1),
        ("tr", "ilk faturamı nasıl keseyim", "invoice.issue", 1),
        ("tr", "ilk faturamı nasıl kesiyorum", "invoice.issue", 1),
        ("tr", "ilk faturamı nasıl kesebiliriz", "invoice.issue", 1),
        ("tr", "tedarikçi nasıl seçerim", "purchase.rfq", 1),
        ("tr", "tedarikçi nasıl seçeriz", "purchase.rfq", 1),
    ] {
        let found = library.search(query, lang).await.expect("a search");
        assert!(
            found.iter().take(limit).any(|article| article.id == wanted),
            "{lang} {query:?} did not find {wanted} in the first {limit}"
        );
    }
}

// turkish-on-purpose: German nouns and articles with similar words
#[tokio::test]
async fn german_nouns_do_not_match_unrelated_words_with_the_same_start() {
    let library = xlarge_platform::help::Library::open(&super::help())
        .await
        .expect("the library");
    for (query, unrelated) in [
        ("Verbindung", "accounting.statements"),
        ("Fertigung", "employees.card"),
        ("Lieferung", "purchase.return"),
        ("Lieferung", "purchase.order"),
    ] {
        let found = library.search(query, "de").await.expect("a search");
        assert!(
            !found.iter().any(|article| article.id == unrelated),
            "{query:?} found {unrelated}"
        );
    }
}

// turkish-on-purpose: Turkish as people type it is what this test measures
/// Turkish, as people type it, finds the article (spec 036): a word in
/// another of its forms, typed without Turkish letters, in capitals with
/// a dotted and a dotless I, and two words of which one is in another
/// form than the article's. Each finds its article first or second, among
/// every article this build ships (measured on surrealdb 3.3.0).
#[tokio::test]
async fn turkish_as_people_type_it_finds_the_article() {
    let library = xlarge_platform::help::Library::open(&super::help())
        .await
        .expect("the library");
    let pairs = [
        // Another form of the word.
        ("faturayı nasıl keserim", "invoice.issue"),
        ("tekliflerimi göndermek", "sales.quote"),
        ("sayımı", "stock.count"),
        ("çekler", "bank.cheques"),
        ("kalibrasyonlar", "calibration.record"),
        ("departmanlar", "departments.manage"),
        ("abonelikler", "sales.subscription"),
        // Without Turkish letters.
        ("sozlesme", "documents.contracts"),
        ("olcu birimi", "uom.add"),
        ("musteri iadesi", "invoice.return"),
        ("tahsilat kaydi", "invoice.payment"),
        ("yevmiye fisi", "accounting.entry"),
        ("satin alma siparisi", "purchase.order"),
        ("calisan karti", "employees.card"),
        ("sikayetler", "quality.complaint"),
        // In capitals.
        ("TCMB KURLARI", "currency.central_bank"),
        ("İADE", "invoice.return"),
        ("KALİBRASYON", "calibration.record"),
        ("BİLANÇO", "accounting.statements"),
        ("PAROLAMI DEĞİŞTİRMEK", "auth.account"),
        // Two words, one of them in another form than the article's.
        ("malzeme talebi", "purchase.request"),
        ("bakım planı", "equipment.maintenance"),
        ("banka ekstresi eşleştirme", "bank.matching"),
        ("kişi davet etmek", "identity.people"),
        ("kontrol listesi", "quality.checks"),
        ("ürünler eklemek", "products.add"),
        // Asked as a question, whose asking words are in every article
        // (measured with a model in the building, spec 036).
        ("Çalışan kartı nasıl açılır?", "employees.card"),
        ("Mizanı nereden alırım?", "accounting.statements"),
    ];
    let mut missed = Vec::new();
    for (query, wanted) in pairs {
        let found: Vec<String> = library
            .search(query, "tr")
            .await
            .expect("a search")
            .into_iter()
            .take(2)
            .map(|article| article.id.clone())
            .collect();
        if !found.iter().any(|id| id == wanted) {
            missed.push(format!("{query:?} found {found:?}, not {wanted}"));
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

// turkish-on-purpose: compare the eight results shown for everyday searches in all three languages
#[tokio::test]
async fn a_single_word_finds_its_article_in_the_first_eight() {
    let library = xlarge_platform::help::Library::open(&super::help())
        .await
        .unwrap();
    let cases = [
        ("auth.account", "parolamı", "password", "Passwort"),
        (
            "notify.bell",
            "bildirimler",
            "notifications",
            "Benachrichtigungen",
        ),
        ("calendar.about", "takvim", "calendar", "Kalender"),
        ("shell.camera", "kamera", "camera", "Kamera"),
        ("identity.people", "roller", "roles", "Rollen"),
        ("imports.load", "tablodan", "spreadsheet", "Tabelle"),
        ("mail.server", "sunucunuz", "server", "Mailserver"),
        ("scripts.about", "betikler", "scripts", "Skripte"),
        ("series.about", "serileri", "series", "Nummernkreise"),
        ("accounting.entry", "yevmiye", "journal", "Buchungssatz"),
        ("accounting.statements", "bilanço", "balance", "Bilanz"),
        (
            "accounting.profitability",
            "karlilik",
            "profitability",
            "Rentabilität",
        ),
        ("appointment.about", "randevu", "appointments", "Termine"),
        ("assets.about", "demirbaş", "depreciation", "Abschreibung"),
        ("attendance.about", "vardiya", "roster", "Dienstplan"),
        ("bank.cheques", "çekler", "cheques", "Schecks"),
        ("bank.matching", "banka", "matching", "Kontoauszüge"),
        (
            "calibration.record",
            "kalibrasyonlar",
            "calibration",
            "Kalibrierung",
        ),
        ("campaigns.about", "kampanya", "campaigns", "Kampagnen"),
        (
            "communication.about",
            "duyurular",
            "announcements",
            "Mitteilungen",
        ),
        (
            "company_events.about",
            "etkinlikler",
            "events",
            "Veranstaltungen",
        ),
        ("crm.form", "iletişim", "inquiry", "Anfrageformular"),
        ("crm.whatsapp", "whatsapp", "WhatsApp", "Einrichtung"),
        ("currency.central_bank", "TCMB", "rates", "Zentralbank"),
        ("dealers.about", "bayiler", "dealers", "Händler"),
        (
            "departments.manage",
            "departmanlar",
            "departments",
            "Abteilung",
        ),
        (
            "trainings.about",
            "sertifikalar",
            "certificates",
            "Zertifikate",
        ),
        ("vehicles.about", "sürücüler", "drivers", "Fahrer"),
        ("visitors.about", "ziyaretçiler", "visitors", "Besucher"),
        ("workplace.about", "yemekhane", "cafeteria", "Kantine"),
    ];
    let mut missed = Vec::new();
    for lang in ["tr", "en", "de"] {
        let mut hits = 0;
        for (wanted, tr, en, de) in cases {
            let query = match lang {
                "tr" => tr,
                "de" => de,
                _ => en,
            };
            let results = library.search(query, lang).await.unwrap();
            let rank = results.iter().position(|a| a.id == wanted).map(|i| i + 1);
            println!("{lang} {query}: {wanted} at {rank:?} of {}", results.len());
            if rank.is_some_and(|r| r <= 8) {
                hits += 1;
            } else {
                missed.push((lang, query, wanted, rank));
            }
        }
        println!("{lang}: {hits}/{} in the first eight", cases.len());
    }
    assert!(missed.is_empty(), "{missed:?}");
}
