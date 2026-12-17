use super::*;

// turkish-on-purpose: the search is made for Turkish, and these are the words it is measured on
const ARTICLE: &str = concat!(
    "+++\n",
    "id = \"partners.start\"\n",
    "module = \"partners\"\n",
    "lang = \"tr\"\n",
    "title = \"Müşteri kaydı\"\n",
    "screens = [\"partners.list\"]\n",
    "+++\n",
    "Bir müşteri **iki adımda** kaydedilir.\n",
    "Devamı aynı paragrafta.\n",
    "\n",
    "## Adımlar\n",
    "1. Listeyi açın.\n",
    "2. **Yeni** düğmesine basın.\n",
    "\n",
    "- Kod tekildir.\n",
    "- Ad zorunludur.\n",
);

// turkish-on-purpose: the search is made for Turkish, and these are the words it is measured on
#[test]
fn an_article_reads_as_blocks_with_its_bold_words_marked() {
    let article = parse(ARTICLE).expect("an article");
    assert_eq!(article.id, "partners.start");
    assert_eq!(article.screens, ["partners.list"]);
    assert_eq!(
        article.blocks,
        vec![
            Block::Paragraph {
                spans: vec![
                    Span {
                        text: "Bir müşteri ".into(),
                        strong: false
                    },
                    Span {
                        text: "iki adımda".into(),
                        strong: true
                    },
                    Span {
                        text: " kaydedilir. Devamı aynı paragrafta.".into(),
                        strong: false
                    },
                ]
            },
            Block::Heading {
                text: "Adımlar".into()
            },
            Block::Steps {
                items: vec![
                    vec![Span {
                        text: "Listeyi açın.".into(),
                        strong: false
                    }],
                    vec![
                        Span {
                            text: "Yeni".into(),
                            strong: true
                        },
                        Span {
                            text: " düğmesine basın.".into(),
                            strong: false
                        },
                    ],
                ]
            },
            Block::Points {
                items: vec![
                    vec![Span {
                        text: "Kod tekildir.".into(),
                        strong: false
                    }],
                    vec![Span {
                        text: "Ad zorunludur.".into(),
                        strong: false
                    }],
                ]
            },
        ]
    );
}

// turkish-on-purpose: the search is made for Turkish, and these are the words it is measured on
#[test]
fn an_article_without_its_front_matter_or_in_another_language_is_refused() {
    assert!(parse("Just text").is_err());
    assert!(parse(&ARTICLE.replace("lang = \"tr\"", "lang = \"fr\"")).is_err());
    assert!(parse(&ARTICLE.replace("title = \"Müşteri kaydı\"", "title = \" \"")).is_err());
    assert!(parse(&ARTICLE.replace("screens", "sreens")).is_err());
}

// turkish-on-purpose: the search is made for Turkish, and these are the words it is measured on
#[test]
fn turkish_is_lowered_the_turkish_way() {
    assert_eq!(lowered("tr", "İNDİRİM ISIRGAN"), "indirim ısırgan");
    assert_eq!(lowered("en", "INVOICE"), "invoice");
}

// turkish-on-purpose: the search is made for Turkish, and these are the words it is measured on
#[test]
fn a_query_is_its_words_each_once_and_a_few_at_most() {
    assert_eq!(
        words_of("tr", "Müşteri, müşteri ve İNDİRİM!"),
        ["müşteri", "indirim"]
    );
    assert_eq!(words_of("tr", &"kelime ".repeat(3)), ["kelime"]);
    let many: String = (0..20).map(|n| format!("word{n} ")).collect();
    assert_eq!(words_of("en", &many).len(), MOST_WORDS);
}

#[test]
fn a_numbered_step_is_not_a_number_in_a_sentence() {
    assert_eq!(step_of("3. Save."), Some("Save."));
    assert_eq!(step_of("3.5 kg is the limit"), None);
    assert_eq!(step_of("Step 3."), None);
}
