use super::*;

fn sample(lang: &str, phrase: &str) -> SpokenDecl {
    SpokenDecl {
        action: "test.show".into(),
        screen: "test.result".into(),
        fields: Default::default(),
        phrases: [(lang.into(), vec![phrase.into()])].into(),
    }
}

#[test]
fn whole_sentences_keep_original_byte_ranges() {
    // turkish-on-purpose: composed and dotted letters change byte lengths.
    let entry = sample("tr", "ışık {id} göster");
    let s = "  IŞIK\t I\u{307}zmir  42 GO\u{308}STER ";
    let Reading::One(hit) = read(s, "tr", [&entry]) else {
        panic!()
    };
    let value = &hit.fields["id"];
    assert_eq!(value.words, "I\u{307}zmir  42");
    assert_eq!(&s[value.span.clone()], value.words);
    for bad in [
        "isik x goster",
        "ışık göster",
        "x ışık y göster",
        "ışık x göster y",
    ] {
        assert!(matches!(read(bad, "tr", [&entry]), Reading::None));
    }
    assert!(matches!(read(s, "en", [&entry]), Reading::None));
}

#[test]
fn keep_distinct_splits_without_backtracking() {
    let entry = sample("en", "find {x} in {y}");
    let Reading::Ambiguous(hits) = read("find a in b in c", "en", [&entry]) else {
        panic!()
    };
    assert_eq!(hits.len(), 2);
    let long = format!("find {} in b", "a".repeat(MAX_BYTES));
    assert!(matches!(read(&long, "en", [&entry]), Reading::None));
    let entry = sample("en", "find {x} {y} {z} {a} {b} end");
    assert!(matches!(
        read(&format!("find {}", "a ".repeat(400)), "en", [&entry]),
        Reading::None
    ));
}

#[test]
fn two_slots_cannot_become_one_invented_field() {
    let entry = sample("en", "find {first}{second}");
    assert!(matches!(read("find Ada", "en", [&entry]), Reading::None));
}
