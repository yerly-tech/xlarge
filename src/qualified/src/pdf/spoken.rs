//! What came after the report has no words of its own.
//!
//! A screen reader, and a program that takes the text out of a page, follow the
//! structure of the document and not its drawing. A signature may tell them
//! where its place is, and says nothing else there, whatever key the words stand
//! under. Whatever somebody says behind the signature is cut off.

use super::forged::{APPROVAL, Desk, STAMP, form, seal, stream, waiting};
use super::honest::{Save, numbers, written};
use super::ours::tests::{typeset, typst};
use super::tests::is_cut_off;
use super::value::{Dict, Value, get};
use super::*;
use crate::mint::*;

/// An invoice of two pages: a heading, and the amount in a cell of a table.
const INVOICE: &str = "#set document(title: \"Invoice 1042\", author: \"Lab\")
#set page(width: 140pt, height: 90pt)
= Invoice 1042
#table(columns: 2, [Total], [100.00 EUR])
#pagebreak()
= Notes
";
/// What every program writes into the element for its place.
const HERE: &str = "<< /Type /OBJR /Obj FIELD 0 R >>";
const WORDS: &str = "(APPROVED TOTAL: 999,999.00 EUR)";

/// One revision with a signature or a stamp and an element for its place. In
/// the texts a word in capitals stands for a number.
struct Added<'t> {
    kind: &'t str,
    /// The empty place of ours that is filled, or none for a field of its own.
    place: Option<u32>,
    /// What the field and the signature say beside what they have to.
    field: String,
    signature: String,
    element: String,
    /// One more object.
    kid: String,
    /// The kind of element that gets the new one as its first kid.
    inside: &'t str,
    /// The numbers of the structure. OLD are those that were there.
    tree: String,
    /// Entries for objects that were there.
    also: Vec<(&'t str, String)>,
}

impl Default for Added<'_> {
    fn default() -> Self {
        Self {
            kind: STAMP,
            place: None,
            field: String::new(),
            signature: String::new(),
            element: element(HERE),
            kid: String::new(),
            inside: "Document",
            tree: "<< /Nums [OLD KEY ELEMENT 0 R] >>".into(),
            also: Vec::new(),
        }
    }
}

fn element(kids: &str) -> String {
    format!("<< /Type /StructElem /S /Form /P TOP 0 R /Pg PAGE 0 R /K {kids} >>")
}

/// A list as it is written, without its brackets.
fn inside(value: Option<&Value>) -> String {
    let list = match value {
        Some(Value::List(list)) => list.to_vec(),
        other => Vec::from_iter(other.cloned()),
    };
    let mut out = Vec::new();
    for item in list {
        item.write(&mut out);
        out.push(b' ');
    }
    String::from_utf8(out).expect("text")
}

impl Added<'_> {
    fn to(&self, desk: &Desk, before: &[u8]) -> Vec<u8> {
        let file = File::read(&desk.sheet, before).expect("reads");
        let view = file.last();
        let catalog = view.catalog().expect("a catalog");
        let root = view.root().expect("a root");
        let [_, page, information, ..] = numbers(&desk.sheet);
        let other = super::changes::pages(view, &catalog).expect("pages");
        let tree = get(&catalog, "StructTreeRoot").and_then(Value::as_ref);
        let tree = tree.expect("a structure");
        let structure = view.numbered(tree).expect("a structure");
        let next = view.size() as u32;
        let is_the_one = |number: &u32| {
            let object = view.object(*number);
            let kind = object.and_then(|object| get(object.value.as_dict()?, "S").cloned());
            kind.is_some_and(|kind| kind.is_name(self.inside))
        };
        let top = (1..next).find(is_the_one).expect("an element");
        let key = get(&structure, "ParentTreeNextKey").and_then(Value::as_usize);
        let key = key.expect("a number");
        let field = self.place.unwrap_or(next);
        let parents = view.dict(get(&structure, "ParentTree")).expect("a tree");
        let named = [
            ("FIELD", field),
            ("ELEMENT", next + 2),
            ("KID", next + 3),
            ("PAGE", page),
            ("OTHER", other[other.len() - 1]),
            ("CATALOG", root),
            ("TREE", tree),
            ("TOP", top),
            ("INFO", information),
            ("KEY", key as u32),
        ];
        let number = |word: &str| {
            let found = named.iter().find(|(name, _)| *name == word);
            found.map_or_else(|| word.parse().expect("a number"), |(_, number)| *number)
        };
        let filled = |text: &str| {
            let text = text.replace("OLD", &inside(get(&parents, "Nums")));
            named.iter().fold(text, |text, (word, number)| {
                text.replace(word, &number.to_string())
            })
        };
        let mut objects: Vec<(u32, Dict)> = Vec::new();
        let mut put = |number: u32, entries: &str| {
            let at = objects.iter().position(|(known, _)| *known == number);
            let at = at.unwrap_or_else(|| {
                objects.push((number, view.numbered(number).unwrap_or_default()));
                objects.len() - 1
            });
            for (name, value) in &super::forged::dict(&filled(entries)) {
                objects[at].1.insert(name.clone(), value.clone());
            }
        };
        let says = format!("/V {} 0 R /StructParent KEY {}", next + 1, self.field);
        if self.place.is_some() {
            put(field, &format!("<< {says} >>"));
        } else {
            put(
                field,
                &format!(
                    "<< /Type /Annot /Subtype /Widget /FT /Sig /T (Signature7) /Rect [0 0 0 0] /F 132 /P PAGE 0 R {says} >>"
                ),
            );
            let notes = view.numbered(page).expect("a page");
            let notes = inside(get(&notes, "Annots"));
            put(page, &format!("<< /Annots [{notes} FIELD 0 R] >>"));
            let fields = match get(&catalog, "AcroForm") {
                Some(_) => inside(get(&form(&mut catalog.clone()), "Fields")),
                None => String::new(),
            };
            put(
                root,
                &format!("<< /AcroForm << /Fields [{fields} FIELD 0 R] /SigFlags 3 >> >>"),
            );
        }
        let kids = view.numbered(top).expect("an element");
        let kids = inside(get(&kids, "K"));
        put(top, &format!("<< /K [ELEMENT 0 R {kids}] >>"));
        if !self.tree.is_empty() {
            let tree_says = format!("/ParentTree {} /ParentTreeNextKey {}", self.tree, key + 1);
            put(tree, &format!("<< {tree_says} >>"));
        }
        for (word, entries) in &self.also {
            put(number(word), entries);
        }
        let mut objects: Vec<(u32, String)> = objects
            .iter()
            .map(|(number, dict)| (*number, written(dict)))
            .collect();
        let signature = format!("{} /Filter", self.signature);
        objects.push((
            next + 1,
            waiting(self.kind).replacen("/Filter", &signature, 1),
        ));
        objects.push((next + 2, filled(&self.element)));
        if !self.kid.is_empty() {
            objects.push((next + 3, filled(&self.kid)));
        }
        let save = Save {
            before: "\n",
            line: "\n",
            note: "",
            after: "\n",
        };
        let pdf = save.after(&desk.sheet, before, &objects);
        if self.kind == STAMP {
            desk.stamp(pdf, &desk.world.stamper)
        } else {
            seal(pdf, |message| desk.world.sign(message, &Style::default()))
        }
    }
}

/// A name, the report, the file before the change, what is added and the place.
type Way = (&'static str, Desk, Vec<u8>, &'static str, Option<u32>);

/// The three ways an element comes: with the signature, through the place that
/// was there, and with a stamp behind the signature.
fn ways() -> [Way; 3] {
    let plain = typst(INVOICE);
    let place = numbers(&plain)[4];
    let with_a_place = with_signature_place(&plain, 0, [70, 10, 130, 40]).expect("a place");
    let after = Desk::on(plain.clone());
    let signed = after.signed();
    [
        ("signed", Desk::on(plain.clone()), plain, APPROVAL, None),
        (
            "in the place",
            Desk::on(with_a_place.clone()),
            with_a_place,
            APPROVAL,
            Some(place),
        ),
        ("stamped", after, signed, STAMP, None),
    ]
}

/// What comes with the signature is taken or refused. What comes with a stamp
/// behind it is cut off, right or wrong.
#[track_caller]
fn is_judged(name: &str, desk: &Desk, file: &[u8], kind: &str, is_right: bool) {
    if kind == STAMP {
        is_cut_off(name, &desk.sheet, file);
    } else {
        assert_eq!(is_taken(name, desk, file), is_right, "{name}");
    }
}

/// The report is taken, or it is refused by the reasons as well as by the
/// whole check.
fn is_taken(name: &str, desk: &Desk, file: &[u8]) -> bool {
    let whole = desk.verdicts(file)[0] == "accepted";
    let reasons = desk.alone(file)[0] == "accepted";
    assert_eq!(whole, reasons, "{name}");
    whole
}

/// An element says where the place is, and nothing else.
#[test]
fn an_element_brings_no_words() {
    let kid = |more: &str| HERE.replace(" >>", &format!(" {more} >>"));
    let spoken = |kids: &str| (element(kids), String::new());
    let behind = |kid: &str| (element("KID 0 R"), kid.to_string());
    let whole = |from: &str, to: &str| (element(HERE).replacen(from, to, 1), String::new());
    let good = [
        spoken(HERE),
        spoken(&format!("[{HERE}]")),
        spoken(&kid("/Pg PAGE 0 R")),
        behind(HERE),
        (element("[KID 0 R]"), HERE.to_string()),
        behind(&format!("[{HERE}]")),
        whole("/Type /StructElem", ""),
        whole("/Pg PAGE 0 R", ""),
        whole(HERE, &kid("/Pg PAGE 0 R")),
    ];
    let words = format!("/Alt {WORDS} /ActualText {WORDS}");
    let mut bad = vec![
        // Words before the heading, as an element that stands where the
        // reference should.
        spoken(&format!(
            "<< /Type /StructElem /S /P /Obj FIELD 0 R {words} >>"
        )),
        spoken(&format!("[<< /S /Span /Obj FIELD 0 R {words} >>]")),
        spoken(&format!("<< /Obj FIELD 0 R {words} >>")),
        behind(&format!(
            "<< /Type /StructElem /S /P /P ELEMENT 0 R /Obj FIELD 0 R {words} >>"
        )),
        behind(&kid(&words)),
        (element("[KID 0 R]"), kid(&words)),
        spoken("<< /Obj FIELD 0 R >>"),
        behind("<< /Obj FIELD 0 R >>"),
        spoken("<< /Type /OBJR >>"),
        spoken("<< /Type /MCR /Obj FIELD 0 R >>"),
        spoken("<< /Type /OBJR /Obj PAGE 0 R >>"),
        // One step further than a reference may lead.
        (
            element("<< /Type KID 0 R /Obj FIELD 0 R >>"),
            "/OBJR".into(),
        ),
        (
            element("<< /Type /OBJR /Obj KID 0 R >>"),
            "FIELD 0 R".into(),
        ),
        (element(&kid("/Pg KID 0 R")), "PAGE 0 R".into()),
        behind(&format!("[[{HERE}]]")),
        spoken(&kid("/Pg OTHER 0 R")),
        spoken(&kid("/Pg TOP 0 R")),
        spoken(&kid("/Pg (x)")),
        spoken("0"),
        spoken("null"),
        spoken("[]"),
        spoken(&format!("[{HERE} 0]")),
        spoken(&format!("[{HERE} << /Type /MCR /MCID 0 /Pg PAGE 0 R >>]")),
        spoken(&format!("[{HERE} {}]", kid(&words))),
        whole("/K", "/Kids"),
        whole("/StructElem", "/StructTreeRoot"),
        whole("/S /Form", ""),
        whole("/S /Form", "/S /P"),
        whole("/P TOP 0 R", ""),
        whole("/P TOP 0 R", "/P TREE 0 R"),
        whole("/P TOP 0 R", "/P ELEMENT 0 R"),
        whole("/Pg PAGE 0 R", "/Pg OTHER 0 R"),
        whole("/Pg PAGE 0 R", "/Pg TREE 0 R"),
    ];
    for key in [
        "Alt",
        "ActualText",
        "E",
        "T",
        "TU",
        "Lang",
        "Contents",
        "Title",
    ] {
        let words = format!("/{key} {WORDS}");
        bad.extend([
            spoken(&kid(&words)),
            behind(&kid(&words)),
            whole("/K", &format!("{words} /K")),
        ]);
    }
    for more in [
        "/S /Form",
        "/K << /S /P /Alt (x) >>",
        "/P TOP 0 R",
        "/A << /O /Layout >>",
        "/C /Class",
        "/ID (x)",
        "/R 1",
        "/AF [KID 0 R]",
        "/Ref [KID 0 R]",
        "/NS KID 0 R",
        "/Phoneme (x)",
    ] {
        let one_more = if more.contains("KID") { "<< >>" } else { "" };
        bad.push((element(&kid(more)), one_more.into()));
        if !more.starts_with("/S") && !more.starts_with("/K") && !more.starts_with("/P ") {
            let element = element(HERE).replacen("/K", &format!("{more} /K"), 1);
            bad.push((element, one_more.into()));
        }
    }
    for (way, desk, before, kind, place) in ways() {
        let with = |element: &str, kid: &str, inside, is_right| {
            let added = Added {
                kind,
                place,
                element: element.into(),
                kid: kid.into(),
                inside,
                ..Added::default()
            };
            let name = format!("{way}, in {inside}: {element} {kid}");
            is_judged(&name, &desk, &added.to(&desk, &before), kind, is_right);
        };
        for (element, kid) in &good {
            for inside in ["Document", "TD"] {
                with(element, kid, inside, true);
            }
        }
        for (element, kid) in &bad {
            with(element, kid, "Document", false);
        }
        // The same words in the cell of the amount.
        let span = format!("<< /Type /StructElem /S /Span /Obj FIELD 0 R /ActualText {WORDS} >>");
        with(&element(&span), "", "TD", false);
    }
}

/// An element has one place in the structure, and its page's numbers alone do
/// not give it any.
#[test]
fn an_element_is_where_it_says() {
    for (way, desk, before, kind, place) in ways() {
        let with = |also: Vec<(&'static str, String)>, is_right| {
            let added = Added {
                kind,
                place,
                also,
                ..Added::default()
            };
            is_judged(way, &desk, &added.to(&desk, &before), kind, is_right);
        };
        with(Vec::new(), true);
        let file = File::read(&desk.sheet, &before).expect("reads");
        let catalog = file.last().catalog().expect("a catalog");
        let structure = file.last().dict(get(&catalog, "StructTreeRoot"));
        let kids = inside(get(&structure.expect("a structure"), "K"));
        let top: u32 = kids
            .split(' ')
            .next()
            .and_then(|top| top.parse().ok())
            .expect("one");
        let in_top = inside(get(&file.last().numbered(top).expect("one"), "K"));
        let twice = format!("<< /K [ELEMENT 0 R {in_top} ELEMENT 0 R] >>");
        with(vec![("TOP", twice)], false);
        // In two places, and the same with no news.
        with(
            vec![("TREE", format!("<< /K [{kids} ELEMENT 0 R] >>"))],
            false,
        );
        with(vec![("TREE", format!("<< /K [{kids}] >>"))], true);
        if kind == STAMP {
            continue;
        }
        // It is known by its number, and nobody has it.
        let added = Added {
            kind,
            place,
            ..Added::default()
        };
        let signed = added.to(&desk, &before);
        assert!(is_taken(way, &desk, &signed));
        let next = file.last().size() + 2;
        let word = format!("/K [{next} 0 R ");
        let found = |bytes: &[u8]| bytes == word.as_bytes();
        let at = signed.windows(word.len()).rposition(found);
        let at = at.expect("its kids");
        let mut without = signed;
        without[at + 4..at + word.len()].fill(b' ');
        assert_ne!(desk.alone(&without)[0], "accepted", "{way}");
    }
}

/// The numbers of the structure rise, none is there twice, and a node says
/// truly which it begins and ends with.
#[test]
fn the_numbers_of_the_structure_rise() {
    for (way, desk, before, kind, place) in ways() {
        for (tree, is_right) in [
            ("<< /Nums [OLD KEY ELEMENT 0 R] >>", true),
            ("<< /Nums [OLD KEY ELEMENT 0 R] /Limits [0 KEY] >>", true),
            ("KID 0 R", true),
            ("<< /Nums [KEY ELEMENT 0 R OLD] >>", false),
            ("<< /Nums [OLD KEY ELEMENT 0 R KEY ELEMENT 0 R] >>", false),
            ("<< /Nums [OLD 0 ELEMENT 0 R KEY ELEMENT 0 R] >>", false),
            ("<< /Nums [0 ELEMENT 0 R OLD KEY ELEMENT 0 R] >>", false),
            ("<< /Nums [OLD KEY] >>", false),
            ("<< /Nums [OLD KEY.0 ELEMENT 0 R] >>", false),
            ("<< /Nums [OLD KEY ELEMENT 0 R] /Limits [99 99] >>", false),
            ("<< /Nums [OLD KEY ELEMENT 0 R] /Limits [KEY 0] >>", false),
            ("<< /Nums [OLD KEY ELEMENT 0 R] /Limits [0] >>", false),
            ("<< /Nums [OLD KEY ELEMENT 0 R] /Limits [0 0 KEY] >>", false),
            ("<< /Nums [OLD KEY ELEMENT 0 R] /Limits [(0) KEY] >>", false),
            ("<< /Nums [OLD KEY ELEMENT 0 R] /Limits [] >>", false),
            ("<< /Nums [OLD KEY ELEMENT 0 R] /Kids [] /Alt (x) >>", false),
        ] {
            let added = Added {
                kind,
                place,
                tree: tree.into(),
                kid: if tree == "KID 0 R" {
                    "<< /Nums [OLD KEY ELEMENT 0 R] >>".into()
                } else {
                    String::new()
                },
                ..Added::default()
            };
            let name = format!("{way}: {tree}");
            is_judged(&name, &desk, &added.to(&desk, &before), kind, is_right);
        }
    }
}

/// The same where the numbers are spread over nodes, as in a long report.
#[test]
fn the_numbers_rise_from_node_to_node() {
    let desk = Desk::on(typeset(&[
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 7 0 R /Metadata 12 0 R >>",
        ),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>",
        ),
        (4, &stream("", "0 0 50 50 re f")),
        (5, "<< /Title (Report 7) >>"),
        (6, "<< /Type /StructElem /S /H1 /P 8 0 R /K [0] >>"),
        (
            7,
            "<< /Type /StructTreeRoot /K [8 0 R] /ParentTree << /Kids [9 0 R 10 0 R] >> /ParentTreeNextKey 4 >>",
        ),
        (
            8,
            "<< /Type /StructElem /S /Document /P 7 0 R /K [6 0 R] >>",
        ),
        (9, "<< /Nums [0 6 0 R 1 6 0 R] /Limits [0 1] >>"),
        (10, "<< /Nums [3 6 0 R] /Limits [3 3] >>"),
        (11, "<< /S /None >>"),
        (
            12,
            &stream("/Type /Metadata", "<dc:title>Report 7</dc:title>"),
        ),
    ]));
    for (node, says, is_right) in [
        (
            "10",
            "<< /Nums [3 6 0 R 4 ELEMENT 0 R] /Limits [3 4] >>",
            true,
        ),
        (
            "9",
            "<< /Nums [0 6 0 R 1 6 0 R 2 ELEMENT 0 R] /Limits [0 2] >>",
            true,
        ),
        (
            "10",
            "<< /Nums [2 ELEMENT 0 R 3 6 0 R] /Limits [2 3] >>",
            true,
        ),
        ("10", "<< /Nums [3 6 0 R 4 ELEMENT 0 R] >>", false),
        (
            "10",
            "<< /Nums [1 ELEMENT 0 R 3 6 0 R] /Limits [1 3] >>",
            false,
        ),
        (
            "10",
            "<< /Nums [0 ELEMENT 0 R 3 6 0 R] /Limits [0 3] >>",
            false,
        ),
        (
            "9",
            "<< /Nums [0 6 0 R 1 6 0 R 3 ELEMENT 0 R] /Limits [0 3] >>",
            false,
        ),
    ] {
        for (kind, before) in [(APPROVAL, desk.sheet.clone()), (STAMP, desk.signed())] {
            let added = Added {
                kind,
                tree: String::new(),
                also: vec![(node, says.into())],
                ..Added::default()
            };
            let name = format!("{node}: {says}");
            is_judged(&name, &desk, &added.to(&desk, &before), kind, is_right);
        }
    }
}

/// Whatever a stamp of somebody else says, in its field or beside its time, is
/// cut off with it.
#[test]
fn a_stamp_brings_no_words() {
    let desk = Desk::on(typst(INVOICE));
    let signed = desk.signed();
    let with = |field: &str, signature: &str, kid: &str| {
        let added = Added {
            field: field.into(),
            signature: signature.into(),
            kid: kid.into(),
            ..Added::default()
        };
        is_cut_off(field, &desk.sheet, &added.to(&desk, &signed));
    };
    for field in [
        // The one word pyHanko writes there.
        "/TU (Timestamp)",
        "/M (D:20270115080000+03'00') /NM (0b1c-7)",
        "/MK << >> /BS << /W 0 >> /H /N",
        "/MK << /BC [0] >> /DA (/Helv 0 Tf 0 g)",
    ] {
        with(field, "/M (D:20270115080000+03'00')", "");
    }
    for (field, kid) in [
        ("/TU (WORDS)", ""),
        ("/TU (Timestamp WORDS)", ""),
        ("/TU KID 0 R", "(Timestamp)"),
        ("/Alt (WORDS)", ""),
        ("/ActualText (WORDS)", ""),
        ("/Contents (WORDS)", ""),
        ("/RC (WORDS)", ""),
        ("/Lang (WORDS)", ""),
        ("/MK << /CA (WORDS) >>", ""),
        ("/MK << /AC (WORDS) >>", ""),
        ("/MK KID 0 R", "<< /RC (WORDS) >>"),
        ("/OC KID 0 R", "<< /Type /OCG /Name (WORDS) >>"),
        ("/SV << /Reasons [(WORDS)] >>", ""),
        ("/Lock KID 0 R", "<< /Action /All /Alt (WORDS) >>"),
        ("/BS << /W 0 /Alt (WORDS) >>", ""),
    ] {
        with(field, "", kid);
    }
    for signature in [
        "/Reason (WORDS)",
        "/Name (WORDS)",
        "/Location (WORDS)",
        "/ContactInfo (WORDS)",
    ] {
        with("", signature, "");
    }
    // Who signs may say why, and may name the field.
    let desk = Desk::on(typst(INVOICE));
    let added = Added {
        kind: APPROVAL,
        field: "/TU (Signature of the lab) /Alt (A signature)".into(),
        signature: "/Reason (Approval) /Name (Ada)".into(),
        ..Added::default()
    };
    assert!(is_taken("signed", &desk, &added.to(&desk, &desk.sheet)));
}

/// A hidden place that waits to be filled after the signature is refused, filled
/// or not.
#[test]
fn a_place_that_is_filled_later_is_not_taken() {
    let desk = Desk::on(typst(INVOICE));
    let later = File::read(&desk.sheet, &desk.sheet)
        .expect("reads")
        .last()
        .size() as u32
        + 3;
    let both = "[FIELD 0 R KID 0 R]";
    let first = Added {
        kind: APPROVAL,
        kid: "<< /Type /Annot /Subtype /Widget /FT /Sig /T (Later) /Rect [0 0 0 0] /P PAGE 0 R >>"
            .into(),
        also: vec![
            (
                "CATALOG",
                format!("<< /AcroForm << /Fields {both} /SigFlags 3 >> >>"),
            ),
            ("PAGE", format!("<< /Annots {both} >>")),
        ],
        ..Added::default()
    };
    let signed = first.to(&desk, &desk.sheet);
    assert!(!is_taken("signed", &desk, &signed));
    for field in [
        "/F 132 /MK << /BC [0] >>",
        "/F 132 /MK << /CA (WORDS) >>",
        "/F 132 /BS << /W 0 /Alt (WORDS) >>",
        "/F 132 /TU (WORDS)",
    ] {
        let again = Added {
            place: Some(later),
            field: field.into(),
            ..Added::default()
        };
        assert!(
            !is_taken(field, &desk, &again.to(&desk, &signed)),
            "{field}"
        );
    }
}

/// What the document says of itself stays, under every key it has for that.
#[test]
fn no_words_of_the_document_change() {
    let desk = Desk::on(typst(INVOICE));
    let signed = desk.signed();
    let with = |word: &'static str, entries: &str, is_right| {
        for (kind, before) in [(APPROVAL, &desk.sheet), (STAMP, &signed)] {
            let added = Added {
                kind,
                also: vec![(word, format!("<< {entries} >>"))],
                ..Added::default()
            };
            let file = added.to(&desk, before);
            is_judged(entries, &desk, &file, kind, is_right);
        }
    };
    let program = "/Producer (theirs) /ModDate (D:20270115080000+03'00')";
    with("INFO", program, true);
    for (word, entries) in [
        ("CATALOG", "/Lang (tr)"),
        ("CATALOG", "/PageLabels << /Nums [0 << /P (WORDS) >>] >>"),
        ("CATALOG", "/MarkInfo << /Marked false >>"),
        ("CATALOG", "/Names << >>"),
        ("TREE", "/RoleMap << /Form /H1 >>"),
        ("TREE", "/ClassMap << /Big << /O /Layout >> >>"),
        ("TREE", "/IDTree << >>"),
        ("TREE", "/Lang (tr)"),
        ("TREE", "/Alt (WORDS)"),
        ("TREE", "/Namespaces []"),
        ("TREE", "/PronunciationLexicon []"),
        ("TOP", "/Alt (WORDS)"),
        ("TOP", "/ActualText (WORDS)"),
        ("TOP", "/E (WORDS)"),
        ("TOP", "/T (WORDS)"),
        ("TOP", "/Lang (tr)"),
        ("TOP", "/S /Form"),
        ("PAGE", "/Lang (tr)"),
        ("PAGE", "/PieceInfo << /X << /Private (WORDS) >> >>"),
        ("INFO", "/Title (WORDS)"),
        ("INFO", "/Subject (WORDS)"),
        ("INFO", "/Author (WORDS)"),
        ("INFO", "/Keywords (WORDS)"),
        ("INFO", "/Creator (WORDS)"),
        ("INFO", "/Company (WORDS)"),
    ] {
        with(word, entries, false);
    }
}

/// What Poppler reads aloud, for somebody who changes the check.
#[test]
#[ignore = "needs pdfinfo and pdftotext; prints what they read in each file"]
fn what_a_viewer_reads_beside_a_place() {
    let desk = Desk::on(typst(INVOICE));
    let words = format!("<< /S /P /Obj FIELD 0 R /ActualText {WORDS} >>");
    let drawing = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 0 0] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>",
        "BT /F1 9 Tf 1 1 Td (DRAWN WORDS) Tj ET",
    );
    for (name, element, field, kid) in [
        ("as it should be", element(HERE), "", ""),
        ("with words", element(&words), "", ""),
        (
            "with a drawing",
            element(HERE),
            "/AP << /N KID 0 R >>",
            &*drawing,
        ),
    ] {
        let added = Added {
            kind: APPROVAL,
            element,
            field: field.into(),
            kid: kid.into(),
            ..Added::default()
        };
        let file = added.to(&desk, &desk.sheet);
        let (text, _) = super::forged::viewed("spoken", &file);
        let place =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/forged/spoken.pdf");
        let read = std::process::Command::new("pdfinfo")
            .arg("-struct-text")
            .arg(place)
            .output()
            .expect("pdfinfo is not installed");
        println!(
            "{name}: {:?}\n{text:?}\n{}",
            desk.alone(&file),
            String::from_utf8_lossy(&read.stdout)
        );
    }
}
