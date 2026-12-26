use super::*;

/// Objects from 1 on in the shape typst gives a file.
fn typeset(objects: &[&[u8]]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n\n".to_vec();
    let mut table = String::from("0000000000 65535 f\r\n");
    for (number, body) in (1..).zip(objects) {
        table.push_str(&format!("{:010} 00000 n\r\n", out.len()));
        out.extend(heading(number).into_bytes());
        out.extend(*body);
        out.extend(b"\nendobj\n");
    }
    let at = out.len();
    let count = objects.len() + 1;
    out.extend(
        format!("xref\n0 {count}\n{table}trailer\n<<\n  /Size {count}\n  /Root 1 0 R\n>>\nstartxref\n{at}\n%%EOF")
            .into_bytes(),
    );
    out
}

fn stream(entries: &str, data: &[u8]) -> Vec<u8> {
    let head = format!("<<\n  /Length {}{entries}\n>>\nstream\n", data.len());
    [head.as_bytes(), data, b"\nendstream"].concat()
}

/// What the page says instead of this object.
fn said(object: &[u8]) -> String {
    let page = without_words(typeset(&[b"<< /Type /Catalog >>", object, b"[7]"]));
    let layout = Layout::of(&page).expect("the same shape");
    assert_eq!(layout.places.len(), 3);
    let (from, to) = (layout.places[1] + heading(2).len(), layout.places[2]);
    let body = page[from..to].strip_suffix(b"\nendobj\n").expect("its end");
    String::from_utf8_lossy(body).into_owned()
}

fn is_quiet(page: &[u8]) -> bool {
    let layout = Layout::of(page).expect("the shape of typst");
    layout.noisy(page).is_empty()
}

#[test]
fn a_page_without_the_words_is_not_touched() {
    let picture = stream("\n  /Filter /DCTDecode", b"\xff\xd8 400 objects");
    for object in [
        &b"<< /Title (No objection to 5 objects) >>"[..],
        b"<< /Next 1 0 R >>",
        &picture,
    ] {
        let page = typeset(&[b"<< /Type /Catalog >>", object]);
        assert_eq!(without_words(page.clone()), page);
    }
    for other in [&b""[..], b"%PDF-1.4\n4 0 obj", b"startxref\n9\n%%EOF"] {
        assert_eq!(without_words(other.to_vec()), other);
    }
}

#[test]
fn a_text_says_the_same_in_digits() {
    assert_eq!(
        said(b"<<\n  /Title (4 0 obj \\(a\\) (b) \\\\\\n\\001)\n  /Count 2\n>>"),
        format!(
            "<<\n  /Title <{}>\n  /Count 2\n>>",
            String::from_utf8(hex(b"4 0 obj (a) (b) \\\n\x01")).expect("digits")
        )
    );
    assert_eq!(
        said(b"[(x) (trailer << >>) <41>]"),
        "[<78> <747261696c6572203c3c203e3e> <41>]"
    );
    assert_eq!(
        said(b"(/Root 1 0 R)"),
        "<2f526f6f7420312030 2052>".replace(' ', "")
    );
}

#[test]
fn a_picture_says_the_same_in_digits() {
    let digits = "20342030206f626a>";
    let page = |entries: &str| said(&stream(entries, b" 4 0 obj"));
    for (entries, filter) in [
        ("", "/Filter /ASCIIHexDecode"),
        (
            "\n  /Filter /DCTDecode",
            "/Filter [/ASCIIHexDecode /DCTDecode]",
        ),
        (
            "\n  /Filter [/A85 /DCTDecode]",
            "/Filter [/ASCIIHexDecode /A85 /DCTDecode]",
        ),
        (
            "\n  /Filter /X\n  /DecodeParms <<\n    /K -1\n  >>",
            "/DecodeParms [null <<\n    /K -1\n  >>]\n  /Filter [/ASCIIHexDecode /X]",
        ),
        (
            "\n  /Filter [/X]\n  /DecodeParms [<< /K 0 >>]",
            "/DecodeParms [null << /K 0 >>]\n  /Filter [/ASCIIHexDecode /X]",
        ),
    ] {
        assert_eq!(
            page(entries),
            format!("<<\n  {filter}\n  /Length 17\n>>\nstream\n{digits}\nendstream")
        );
    }
    // A filter that is somewhere else, and one that is not typst's to write.
    assert!(page("\n  /Filter 3 0 R").contains("4 0 obj"));
}

#[test]
fn metadata_stays_text() {
    let xml = "<t>14 0 obj, trailer <<, /Root 1 0 R, 4 0 o</t>";
    let found = said(&stream("\n  /Type /Metadata", xml.as_bytes()));
    let text = "<t>&#49;&#52; 0 obj, &#116;&#114;&#97;&#105;&#108;&#101;&#114; <<, &#47;&#82;&#111;&#111;&#116; 1 0 R, 4 0 o</t>";
    assert_eq!(
        found,
        format!(
            "<<\n  /Type /Metadata\n  /Length {}\n>>\nstream\n{text}\nendstream",
            text.len()
        )
    );
}

/// What cannot be said in other bytes stays, and everything beside it is said.
#[test]
fn a_name_stays() {
    let page = without_words(typeset(&[
        b"<< /Info 2 0 R /T (4 0 obj) >>",
        b"<< /T (4 0 obj) >>",
    ]));
    let layout = Layout::of(&page).expect("the same shape");
    assert_eq!(layout.noisy(&page), BTreeSet::from([0]));
    assert!(!page.windows(8).any(|text| text == b"(4 0 obj"));
}

#[test]
fn any_bytes_in_a_text_or_a_picture_are_quiet_and_nothing_panics() {
    const PARTS: [&[u8]; 16] = [
        b"4", b" ", b"0", b"obj", b"\n", b"%", b"trailer", b"<<", b"/Root", b"1 0 R", b"(", b"\\",
        b")", b"\0", b"/Info", b"\xff",
    ];
    let mut noise = 0x9e37_79b9_7f4a_7c15u64;
    let mut heard = 0;
    for _ in 0..20_000 {
        let mut data = Vec::new();
        for _ in 0..12 {
            noise ^= noise << 13;
            noise ^= noise >> 7;
            noise ^= noise << 17;
            data.extend(PARTS[noise as usize % PARTS.len()]);
        }
        let page = typeset(&[b"<< /Type /Catalog >>", &stream("", &data), b"<< >>"]);
        heard += u32::from(!is_quiet(&page));
        assert!(is_quiet(&without_words(page)), "{data:?}");
        // The same bytes where an object is expected.
        let page = typeset(&[b"<< /Type /Catalog >>", &data, b"<< >>"]);
        let _ = without_words(page);
    }
    assert!(heard > 1_000, "{heard}");
}

/// A packet with these words as typst writes one: no line end between the tags,
/// and five signs in the words as entities.
fn packet(words: [&str; 3]) -> String {
    let [title, author, keywords] = words.map(|words| {
        words
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\'', "&apos;")
            .replace('"', "&quot;")
    });
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"xmp-writer\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\"><dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{title}</rdf:li></rdf:Alt></dc:title><pdf:Keywords>{keywords}</pdf:Keywords><dc:creator><rdf:Seq><rdf:li>{author}</rdf:li></rdf:Seq></dc:creator></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"r\"?>"
    )
}

/// The title, the author and the keywords, read by a reader of XML. To XML a
/// carriage return is a line end like the other (XML 1.0, 2.11). This reader
/// forgets that in front of a number.
fn described(packet: &str) -> [String; 3] {
    let read = roxmltree::Document::parse(packet).expect("xml");
    ["title", "creator", "Keywords"].map(|name| {
        let mut found = read
            .descendants()
            .filter(|node| node.tag_name().name() == name);
        let one = found.next().expect("one");
        assert!(found.next().is_none());
        let texts = one
            .descendants()
            .filter(|node| node.is_text())
            .filter_map(|node| node.text());
        texts.collect::<String>().replace('\r', "\n")
    })
}

fn is_the_same_without_the_words(words: [&str; 3]) {
    let packet = packet(words);
    let written = String::from_utf8(in_numbers(packet.as_bytes())).expect("text");
    assert!(
        !Rebuilt::finds_any(written.as_bytes()),
        "{words:?}: {written}"
    );
    assert_eq!(described(&written), described(&packet), "{words:?}");
}

/// A sign that is an entity is one letter, and a tag is none.
#[test]
fn the_metadata_says_the_same_in_numbers() {
    is_the_same_without_the_words(["4%<\n0 obj", "Lab", "waste"]);
    is_the_same_without_the_words(["4%", "Lab", "\n0 obj"]);
    is_the_same_without_the_words(["Lot 4 0 objects & more", "/Root 1 0 R", "/Info 2 0 R"]);
    let numbers = |xml: &str| String::from_utf8(in_numbers(xml.as_bytes())).expect("text");
    assert_eq!(
        numbers("<t>4%&lt;\n0 obj</t>"),
        "<t>&#52;&#37;&#60;\n0 obj</t>"
    );
    assert_eq!(
        numbers("<t>4%</t><u>\n0 obj</u>"),
        "<t>&#52;%</t><u>\n0 obj</u>".replace('%', "&#37;")
    );
}

/// Where the words begin inside a tag they are broken in the text behind it.
#[test]
fn a_tag_stays_as_it_is() {
    for (xml, written) in [
        (
            "<t a=\"4%>\">x y\n 0 obj</t>",
            "<t a=\"4%>\">x y\n &#48; obj</t>",
        ),
        (
            "<t a='4%'><u/>x\r% y\n0 obj</t>",
            "<t a='4%'><u/>x\r&#37; y\n0 obj</t>",
        ),
        // Nothing beside it is part of the words, so they stay.
        ("<t a=\"4 0 obj\">x 5</t>", "<t a=\"4 0 obj\">x 5</t>"),
        ("<?t 4 0 obj ?><t>x</t>", "<?t 4 0 obj ?><t>x</t>"),
    ] {
        let found = String::from_utf8(in_numbers(xml.as_bytes())).expect("text");
        assert_eq!(found, written);
        let read = |xml: &str| {
            let read = roxmltree::Document::parse(xml).expect("xml");
            let root = read.root_element();
            let texts = root.descendants().filter_map(|node| node.text());
            (
                root.attribute("a").map(str::to_string),
                texts.collect::<String>().replace('\r', "\n"),
            )
        };
        assert_eq!(read(&found), read(xml));
    }
}

#[test]
fn any_title_says_the_same_in_the_metadata() {
    const PARTS: [&str; 20] = [
        "4", " ", "0", "obj", "\n", "\r", "%", "trailer", "<<", "/Root", "1 0 R", "<", ">", "&",
        "/Info", "'", "\"", "&lt;", "ı", "x",
    ];
    let mut noise = 0x9e37_79b9_7f4a_7c15u64;
    let mut heard = 0;
    for _ in 0..20_000 {
        let words: [String; 3] = std::array::from_fn(|_| {
            let mut words = String::new();
            for _ in 0..8 {
                noise ^= noise << 13;
                noise ^= noise >> 7;
                noise ^= noise << 17;
                words.push_str(PARTS[noise as usize % PARTS.len()]);
            }
            words
        });
        let words = [&*words[0], &*words[1], &*words[2]];
        heard += u32::from(Rebuilt::finds_any(packet(words).as_bytes()));
        is_the_same_without_the_words(words);
    }
    assert!(heard > 300, "{heard}");
}
