//! The help articles' search, over the articles themselves (spec 036, spec 154):
//! a Turkish word found in its forms, typed without Turkish letters, in
//! capitals, and a query of several words still finding an article that holds
//! most of them.

use xlarge_platform::error::Result;
use xlarge_platform::help::Library;

fn article(id: &str, lang: &str, title: &str, body: &str) -> String {
    format!(
        "+++\nid = \"{id}\"\nmodule = \"notes\"\nlang = \"{lang}\"\ntitle = \"{title}\"\n+++\n{body}\n"
    )
}

// turkish-on-purpose: Turkish articles and queries are what this test measures
async fn library() -> Result<Library> {
    let sources = [
        article(
            "samples.receive",
            "tr",
            "Numune kabulü",
            "Numuneler laboratuvara geldiğinde teslim alınır ve kabul kriterleri kontrol edilir.",
        ),
        article(
            "calibration.certificate",
            "tr",
            "Kalibrasyon sertifikası",
            "Kalibrasyon sertifikasında cihazın ölçüm belirsizliği ve bir sonraki tarih bulunur.",
        ),
        article(
            "sales.discount",
            "tr",
            "Teklifte indirim",
            "Teklif hazırlarken müşteriye satır başına indirim uygulanabilir.",
        ),
        article(
            "invoice.issue",
            "tr",
            "Fatura kesmek",
            "Onaylanan siparişten fatura kesilir; ödeme vadesi müşterinin koşullarından gelir.",
        ),
        article(
            "sales.discount",
            "en",
            "A discount on a quote",
            "A discount can be given per line while a quote is drafted.",
        ),
    ];
    let borrowed: Vec<&str> = sources.iter().map(String::as_str).collect();
    Library::open(&borrowed).await
}

async fn first_two(library: &Library, query: &str, lang: &str) -> Result<Vec<String>> {
    Ok(library
        .search(query, lang)
        .await?
        .into_iter()
        .take(2)
        .map(|article| article.id.clone())
        .collect())
}

// turkish-on-purpose: Turkish articles and queries are what this test measures
#[tokio::test]
async fn a_turkish_word_is_found_however_it_is_typed() -> Result<()> {
    let library = library().await?;
    for (query, wanted) in [
        // In another of its forms.
        ("numuneler", "samples.receive"),
        ("tekliflerimi", "sales.discount"),
        ("faturayı", "invoice.issue"),
        // Without Turkish letters.
        ("musteri indirimi", "sales.discount"),
        ("kalibrasyon sertifikasi", "calibration.certificate"),
        ("olcum belirsizligi", "calibration.certificate"),
        // In capitals, with a dotted and a dotless I.
        ("İNDİRİM", "sales.discount"),
        ("FATURA KESMEK", "invoice.issue"),
        ("KALİBRASYON", "calibration.certificate"),
        // Two words, one of them in another form than the article's.
        ("kalibrasyon sertifikası", "calibration.certificate"),
        ("numune kabul kriterlerini", "samples.receive"),
    ] {
        let found = first_two(&library, query, "tr").await?;
        assert!(
            found.iter().any(|id| id == wanted),
            "{query:?} found {found:?}, not {wanted}"
        );
    }
    Ok(())
}

async fn titled(lang: &str, articles: &[(&str, &str, &str)]) -> Result<Library> {
    let sources: Vec<String> = articles
        .iter()
        .map(|(id, title, body)| article(id, lang, title, body))
        .collect();
    let borrowed: Vec<&str> = sources.iter().map(String::as_str).collect();
    Library::open(&borrowed).await
}

async fn found(library: &Library, query: &str, lang: &str) -> Result<Vec<String>> {
    Ok(library
        .search(query, lang)
        .await?
        .into_iter()
        .map(|article| article.id.clone())
        .collect())
}

/// The model favours one article. An incidental word in another article's
/// body used to put that article first, even for an exact title.
#[tokio::test]
async fn meaning_respects_titles_and_specific_examples_but_not_incidental_words() -> Result<()> {
    use xlarge_platform::help::{Embedder, ModelId, Nearness};

    struct Model;
    impl Embedder for Model {
        fn embed(&self, text: &str) -> Result<Vec<Nearness>> {
            Ok(match text {
                "Dispatch. send a parcel. trace delivery" => vec![1.0, 0.0],
                "Archive. record delivery" => vec![0.9, 0.43589],
                _ => vec![0.0, 1.0],
            })
        }

        fn embed_query(&self, query: &str) -> Result<Vec<Nearness>> {
            Ok(if query == "unrelated" {
                vec![-1.0, 0.0]
            } else {
                vec![1.0, 0.0]
            })
        }

        fn model(&self) -> ModelId {
            ModelId::new("test", "", 2)
        }
    }

    let sources = [
        "+++\nid='a'\nmodule='notes'\nlang='en'\ntitle='Dispatch'\n\
         asks=['send a parcel', 'trace delivery']\n+++\nPackages",
        "+++\nid='b'\nmodule='notes'\nlang='en'\ntitle='Archive'\n\
         asks=['record delivery']\n+++\nPackages arrive",
        "+++\nid='c'\nmodule='notes'\nlang='en'\ntitle='Return'\n\
         asks=['trace parcel']\n+++\nItems",
    ];
    let library = Library::open_with_meaning(&sources, std::sync::Arc::new(Model)).await?;
    assert_eq!(found(&library, "arrive", "en").await?[0], "a");
    assert_eq!(found(&library, "return", "en").await?[0], "c");
    assert_eq!(found(&library, "record", "en").await?[0], "b");
    assert_eq!(found(&library, "delivery", "en").await?[0], "a");
    assert_eq!(
        found(&library, "trace parcel", "en").await?[..2],
        ["a", "c"]
    );
    assert!(found(&library, "unrelated", "en").await?.is_empty());
    Ok(())
}

async fn check_word_pairs(lang: &str, pairs: &[(&str, &str, bool)]) -> Result<()> {
    for &(query, word, matches) in pairs {
        let library = titled(lang, &[("notes.entry", word, "Xyz")]).await?;
        assert_eq!(
            !library.search(query, lang).await?.is_empty(),
            matches,
            "{lang}: {query:?} against {word:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn english_plurals_and_verbs_match_short_words() -> Result<()> {
    check_word_pairs(
        "en",
        &[
            ("taxes", "tax", true),
            ("apis", "api", true),
            ("pdfs", "pdf", true),
            ("gases", "gas", true),
            ("erps", "erp", true),
            ("buying", "buy", true),
            ("paying", "pay", true),
            ("running", "run", true),
            ("canteen", "can", false),
            ("these", "the", false),
        ],
    )
    .await
}

// turkish-on-purpose: German plurals, verbs and unrelated words with the same start
#[tokio::test]
async fn german_plurals_and_nouns_match_their_words() -> Result<()> {
    check_word_pairs(
        "de",
        &[
            ("APIs", "API", true),
            ("PDFs", "PDF", true),
            ("ERPs", "ERP", true),
            ("Gase", "Gas", true),
            ("Gasen", "Gas", true),
            ("Einrichtung", "einrichten", true),
            ("Einrichtung", "ein", false),
            ("eine", "ein", false),
            ("Wasser", "was", false),
            ("Verbindung", "Verbindlichkeiten", false),
            ("Fertigung", "fertige", false),
            ("Lieferung", "Lieferanten", false),
        ],
    )
    .await
}

// turkish-on-purpose: Turkish endings on short words
#[tokio::test]
async fn turkish_endings_match_short_words() -> Result<()> {
    check_word_pairs(
        "tr",
        &[
            ("kdvli", "KDV", true),
            ("kdvyi", "KDV", true),
            ("indiririm", "indir", true),
            ("keserim", "kes", true),
            ("kesebilirim", "kes", true),
            ("keseriz", "kes", true),
            ("keseyim", "kes", true),
            ("kesiyorum", "kes", true),
            ("kesebiliriz", "kes", true),
            ("seçerim", "seç", true),
            ("kararım", "kar", false),
            ("tamirim", "tam", false),
            ("noterim", "not", false),
            ("onarım", "ona", false),
            ("kurulum", "kur", false),
        ],
    )
    .await
}

// turkish-on-purpose: Turkish articles and queries are what this test measures
/// **A small word that merely begins the asked one brings nothing.** "ein" is
/// in every German article, "the" in every English one, and "kur" is a rate
/// of exchange: none of them is about setting up, a theme or an installation.
#[tokio::test]
async fn a_small_word_that_begins_the_asked_one_finds_nothing() -> Result<()> {
    let german = titled(
        "de",
        &[
            (
                "a.product",
                "Ein Produkt anlegen",
                "Ein Produkt hat einen Preis.",
            ),
            ("b.over", "Was es übergibt", "Es steht über der Liste."),
            ("z.setup", "Die Einrichtung", "Den Mailserver einrichten."),
            (
                "z.mail",
                "Mailserver",
                "So wird er eingerichtet: erst einrichten, dann senden.",
            ),
        ],
    )
    .await?;
    assert_eq!(
        found(&german, "Einrichtung", "de").await?,
        ["z.setup", "z.mail"]
    );
    assert!(found(&german, "Einheit", "de").await?.is_empty());
    assert!(found(&german, "Übertragung", "de").await?.is_empty());

    let english = titled(
        "en",
        &[
            (
                "a.quote",
                "Preparing the quote",
                "Not for the customer yet.",
            ),
            ("z.theme", "Choosing a theme", "Dark or light."),
        ],
    )
    .await?;
    assert_eq!(found(&english, "theme", "en").await?, ["z.theme"]);
    assert!(found(&english, "notes", "en").await?.is_empty());
    assert!(found(&english, "forecast", "en").await?.is_empty());

    // turkish-on-purpose: Turkish words with a shared prefix
    let turkish = titled(
        "tr",
        &[
            ("a.rates", "Kur girmek", "Her gün bir kur girilir."),
            ("z.setup", "Kurulum", "Sunucunun kurulumu."),
        ],
    )
    .await?;
    assert_eq!(found(&turkish, "kurulum", "tr").await?, ["z.setup"]);
    Ok(())
}

// turkish-on-purpose: Turkish articles and queries are what this test measures
/// For a single word, a whole match breaks a tie between titles or bodies.
#[tokio::test]
async fn a_whole_word_stands_before_the_beginning_of_one() -> Result<()> {
    for (lang, query, begun, whole) in [
        ("de", "Zahlung", "Zahlungsarten", "Zahlung"),
        ("en", "order", "Orderly work", "An order"),
        ("en", "orders", "Ordering supplies", "An order"),
        ("tr", "faturayı", "Faturalama", "Fatura"),
    ] {
        let library = titled(
            lang,
            &[
                ("a.text_begun", "Xyz", begun),
                ("b.text_whole", "Xyz", whole),
                ("c.title_begun", begun, "Xyz"),
                ("d.title_whole", whole, "Xyz"),
            ],
        )
        .await?;
        assert_eq!(
            found(&library, query, lang).await?,
            [
                "d.title_whole",
                "c.title_begun",
                "b.text_whole",
                "a.text_begun"
            ],
            "{lang} {query}"
        );
    }
    Ok(())
}

// turkish-on-purpose: Turkish articles and queries are what this test measures
/// **A shorter word that is enough of the asked one still finds its
/// article**: a suffix the search does not know, and a German compound.
#[tokio::test]
async fn a_shorter_word_that_is_enough_of_the_asked_one_is_found() -> Result<()> {
    for (lang, query, title) in [
        ("tr", "numunelerimizde", "Numune"),
        ("tr", "fatur", "Fatura"),
        ("tr", "fişe", "Fiş"),
        ("tr", "rafta", "Raf"),
        ("de", "Kundenauftrag", "Kunden"),
        ("de", "Kundenrechnung", "Kunden"),
        ("de", "Rechnungen", "Rechnung"),
        ("de", "Rechnung", "Rechnungsposition"),
        ("en", "signing", "Sign"),
        ("en", "invoices", "Invoice"),
    ] {
        let library = titled(lang, &[("a.b", title, "Xyz")]).await?;
        assert_eq!(found(&library, query, lang).await?, ["a.b"], "{query}");
    }
    Ok(())
}

#[tokio::test]
async fn an_article_is_read_in_the_language_asked_for_or_in_english() -> Result<()> {
    let library = library().await?;
    assert_eq!(
        library
            .article("sales.discount", "en")
            .map(|a| a.title.as_str()),
        Some("A discount on a quote")
    );
    assert_eq!(
        library
            .article("sales.discount", "de")
            .map(|a| a.lang.as_str()),
        Some("en")
    );
    let found = first_two(&library, "discount", "en").await?;
    assert_eq!(found, ["sales.discount"]);
    // A word that is nowhere finds nothing, and so does a query of noise.
    assert!(library.search("zebra", "tr").await?.is_empty());
    assert!(library.search("?? !! a", "tr").await?.is_empty());
    Ok(())
}

// turkish-on-purpose: Turkish sample title and body
#[tokio::test]
async fn an_article_written_twice_in_one_language_is_refused() {
    let one = article("a.b", "tr", "Bir", "Metin.");
    let refused = Library::open(&[one.as_str(), one.as_str()]).await;
    assert_eq!(refused.unwrap_err().code, "help.bad_article");
}

/// A help question is answered inside a deadline even when the workspace's
/// name index is large. The name-index read takes its
/// deadline from the caller, so this test gives it one far shorter than fifty
/// thousand rows take - or than any machine answers them - and proves the cut
/// is what the product does, not how fast the machine is. The library is loaded
/// and the article found before the timed part; the question is still covered
/// from the articles, without the names. The assistant turn starts through the
/// same index and keeps running the same way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_help_question_answers_inside_a_deadline_at_scale() -> Result<()> {
    use std::time::Duration;
    use xlarge_platform::agents::Level;
    use xlarge_platform::agents::guard::Run;
    use xlarge_platform::agents::provider::{Asked, Reply, Scripted};
    use xlarge_platform::db::{Db, TenantId};
    use xlarge_platform::error::AppError;
    use xlarge_platform::help;

    const NAMES: usize = 50_000;
    // Orders of magnitude shorter than reading the seed, so the read is cut
    // however fast the machine is; the outer bound only says the answer comes.
    const NAME_DEADLINE: Duration = Duration::from_millis(1);
    const ANSWER_BOUND: Duration = Duration::from_secs(60);

    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    handle
        .conn()
        .query("DEFINE TABLE name_scale SCHEMALESS;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    for from in (0..NAMES).step_by(10_000) {
        let stop = (from + 10_000).min(NAMES) - 1;
        handle
            .conn()
            .query(format!(
                "FOR $n IN {from}..={stop} {{
                     CREATE name_scale SET
                         name = string::concat('Scale ', <string> $n);
                 }};"
            ))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }

    // Only the name read is timed: the library and its search are ready first.
    let library = library().await?;
    // turkish-on-purpose: the question and answer use the Turkish article
    let found = library.search("fatura", "tr").await?;
    let model = Scripted::answering(vec![Box::new(|_: &Asked| {
        Reply::saying("Fatura kesilir [invoice.issue].")
    })]);
    let answered = tokio::time::timeout(
        ANSWER_BOUND,
        help::answer_within(&model, Some(&handle), "fatura", "tr", &found, NAME_DEADLINE),
    )
    .await
    .expect("a help question must answer inside its deadline")?;
    assert!(answered.covered, "the articles answer without the names");

    // The assistant's turn starts through the same name index. A cut read
    // leaves the run going with no names, and its patterns still guard a call.
    let run = Run::start_within(
        &handle,
        Level::Blind,
        true,
        chrono::Utc::now(),
        NAME_DEADLINE,
    )
    .await?;
    assert!(run.known_names().is_empty());
    assert!(run.hit("ada@example.com").is_some());
    Ok(())
}

/// **YerlyBot answers from the articles, and from nothing else** (spec 036):
/// the model is sent the question and the articles found for it; the answer
/// names the articles it used and shows them as links rather than ids;
/// "not covered" is said as such; and a question no article answers is never
/// sent at all.
#[tokio::test]
async fn yerlybot_answers_from_the_articles_and_names_them() -> Result<()> {
    use xlarge_platform::agents::provider::{Asked, Reply, Scripted};
    use xlarge_platform::help;
    let library = library().await?;
    // turkish-on-purpose: a Turkish question over Turkish articles is what is measured
    let found = library.search("faturayı nasıl keserim", "tr").await?;
    let model = Scripted::answering(vec![Box::new(|asked: &Asked| {
        let sent = serde_json::to_string(&asked.said).unwrap_or_default();
        assert!(sent.contains("[invoice.issue]"), "{sent}");
        Reply::saying("Onaylanan siparişten kesilir [invoice.issue].")
    })]);
    let answered = help::answer(&model, None, "faturayı nasıl keserim", "tr", &found).await?;
    assert!(answered.covered);
    assert_eq!(
        answered.text.as_deref(),
        Some("Onaylanan siparişten kesilir.")
    );
    assert_eq!(answered.used[0]["id"], "invoice.issue");
    let sent = model.sent().join("\n");
    assert!(
        sent.contains("faturayı nasıl keserim") && sent.contains("Answer in: Turkish"),
        "{sent}"
    );

    // turkish-on-purpose: a Turkish answer, as the model gives it
    // A model that thinks before it answers, and one that answers with the
    // article alone.
    let thinking = Scripted::new(vec![Reply::saying(
        "<think>The first article says it.</think> Siparişten kesilir. [invoice.issue]",
    )]);
    let answered = help::answer(&thinking, None, "fatura", "tr", &found).await?;
    assert_eq!(answered.text.as_deref(), Some("Siparişten kesilir."));
    let bare = Scripted::new(vec![Reply::saying("[invoice.issue]")]);
    let answered = help::answer(&bare, None, "fatura", "tr", &found).await?;
    assert!(answered.covered && answered.text.is_none());
    assert_eq!(answered.used[0]["id"], "invoice.issue");

    let not_covered = Scripted::new(vec![Reply::saying("NOT_COVERED")]);
    // turkish-on-purpose: ask the same Turkish question
    let answered = help::answer(&not_covered, None, "kalibrasyon", "tr", &found).await?;
    assert!(!answered.covered && answered.text.is_none());

    // Nothing found, nothing sent: a script with no lines fails if asked.
    let silent = Scripted::new(Vec::new());
    let answered = help::answer(&silent, None, "zebra", "tr", &[]).await?;
    assert!(!answered.covered);
    assert!(silent.sent().is_empty());
    Ok(())
}

/// Two articles that hold the same of the question: the one whose title has
/// the question's other word in another form comes first.
#[tokio::test]
async fn of_two_equal_articles_the_nearer_title_comes_first() -> Result<()> {
    let sources = [
        article(
            "bank.matching",
            "tr",
            "Banka ekstresini faturalarla eşleştirmek",
            "Nasıl yapılır: kesilen faturayı seçin.",
        ),
        article(
            "invoice.issue",
            "tr",
            "Fatura kesmek",
            "Nasıl yapılır: taslak kesilir.",
        ),
    ];
    let texts: Vec<&str> = sources.iter().map(String::as_str).collect();
    let library = Library::open(&texts).await?;
    // turkish-on-purpose: a Turkish question over Turkish articles is what is measured
    let found = library.search("faturayı nasıl keserim", "tr").await?;
    let ids: Vec<&str> = found.iter().map(|article| article.id.as_str()).collect();
    assert_eq!(ids, ["invoice.issue", "bank.matching"]);
    Ok(())
}
