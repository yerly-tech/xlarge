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

/// The questions search by meaning is measured on (spec 036, task 9),
/// frozen before any article had example questions.
fn meaning_pairs() -> Vec<(String, String)> {
    #[derive(serde::Deserialize)]
    struct Pair {
        article: String,
        query: String,
    }
    #[derive(serde::Deserialize)]
    struct Pairs {
        pairs: Vec<Pair>,
    }
    let text = include_str!("../../../tests/fixtures/meaning-pairs.toml");
    let read: Pairs = toml::from_str(text).expect("the frozen pairs");
    read.pairs
        .into_iter()
        .map(|pair| (pair.query, pair.article))
        .collect()
}

// turkish-on-purpose: Turkish words are folded and stopped as the measure was written
/// A word's stem for the rule below: lowered the Turkish way, in plain
/// letters, its first five. Two words share a stem when these are equal.
fn stems_of(text: &str) -> std::collections::BTreeSet<String> {
    const STOP: [&str; 14] = [
        "ve", "ile", "bir", "bu", "su", "icin", "gibi", "da", "de", "ya", "mi", "ne", "nasil",
        "nereye",
    ];
    let lowered = xlarge_platform::help::lowered("tr", text);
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
        .filter(|word| word.chars().count() >= 3 && !STOP.contains(&word.as_str()))
        .map(|word| word.chars().take(5).collect())
        .collect()
}

/// **The thirty frozen questions, in the list a person is shown** (spec
/// 036, task 9): full text and meaning merged, at least eighteen of the
/// thirty with their article in the first three. Needs
/// the model, and a release build to finish in seconds: `just
/// meaning-check`, whose numbers go into ADR 0034.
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
    let indexed = started.elapsed();
    let (mut first, mut three, mut missed) = (0, 0, Vec::new());
    let mut times = Vec::new();
    for (query, wanted) in meaning_pairs() {
        let asked = std::time::Instant::now();
        let found: Vec<String> = library
            .search(&query, "tr")
            .await
            .expect("a search")
            .into_iter()
            .take(3)
            .map(|article| article.id.clone())
            .collect();
        times.push(asked.elapsed());
        match found.iter().position(|id| id == &wanted) {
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
        "MEANING first={first} three={three} of {} indexed_ms={} query_ms_median={} query_ms_max={}",
        meaning_pairs().len(),
        indexed.as_millis(),
        times[times.len() / 2].as_millis(),
        times[times.len() - 1].as_millis(),
    );
    assert!(
        three >= 18,
        "{three} of thirty in the first three; missed: {missed:#?}"
    );
}

/// Every frozen question shared no word with its article when it was
/// frozen: not with its title or its text. The example questions written
/// after it, by somebody who had not read the list, are left out: people
/// ask in the words other people use, and sixteen of the thirty came to
/// share one with them, which is the product working (spec 036, task 9).
#[tokio::test]
async fn the_meaning_pairs_share_no_word_with_their_article() {
    use xlarge_platform::help::Block;
    let library = xlarge_platform::help::Library::open(&super::help())
        .await
        .expect("the library");
    let pairs = meaning_pairs();
    assert!(pairs.len() >= 15, "{}", pairs.len());
    // The file stays frozen. Three of its articles are the laboratory's,
    // which left the build (spec 207 step 2.5): their pairs are the
    // vertical's to read, and here count only as answers this build lacks.
    let verticals = super::not_carried_but_used();
    let mut sharing = Vec::new();
    for (query, id) in &pairs {
        if verticals.contains(id.split('.').next().unwrap_or_default()) {
            continue;
        }
        let article = library
            .article(id, "tr")
            .unwrap_or_else(|| panic!("{id} has no Turkish article"));
        let mut words = article.title.clone();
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
        let shared: Vec<String> = stems_of(query)
            .intersection(&stems_of(&words))
            .cloned()
            .collect();
        if !shared.is_empty() {
            sharing.push(format!("{query:?} shares {shared:?} with {id}"));
        }
    }
    assert!(sharing.is_empty(), "{sharing:#?}");
}

// turkish-on-purpose: the questions are asked in the three languages
/// A small word that begins the asked one does not answer it, over every
/// article this build ships: "ein" is in every German article, and "for" and
/// "can" are in most English ones, so these were answered by most of them.
#[tokio::test]
async fn a_small_word_does_not_bring_every_article() {
    let library = xlarge_platform::help::Library::open(&super::help())
        .await
        .expect("the library");
    for (lang, query) in [
        ("de", "Einrichtung"),
        ("de", "Einladung"),
        ("en", "canteen"),
        ("en", "forecast"),
        ("tr", "kurulum"),
    ] {
        let every = library.all(lang).len();
        let found = library.search(query, lang).await.expect("a search").len();
        assert!(found * 4 < every, "{query:?} found {found} of {every}");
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
