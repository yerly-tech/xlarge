//! Files with a second document in them, for a viewer that stumbles.
//!
//! Somebody writes something our reading takes and a viewer does not. The
//! viewer then rebuilds the file from the objects it finds, and finds some we
//! never looked at. Each file here is built from a good one by appending
//! bytes. The rules that refuse it are asked together and one by one.

use super::forged::{APPROVAL, Desk, dict, form, is_refused, seal, stream, viewed, waiting};
use super::tests::{certificate, cover, deflate, last_xref, refusal, update};
use super::value::Value;
use super::*;
use crate::messages;
use crate::mint::*;

/// One more revision with a compressed cross-reference, as somebody writes it.
#[derive(Clone)]
pub(super) struct Appended {
    pub(super) objects: Vec<(u32, Vec<u8>)>,
    pub(super) widths: [usize; 3],
    /// Rows for numbers nobody uses: the number, and its two numbers.
    pub(super) free: Vec<(u32, u64, u64)>,
    /// What the cross-reference says beside what it has to.
    pub(super) more: String,
    /// What becomes of its rows before they are written.
    pub(super) pack: fn(&[u8]) -> Vec<u8>,
}

impl Appended {
    pub(super) fn new(objects: Vec<(u32, Vec<u8>)>) -> Self {
        Self {
            objects,
            widths: [1, 4, 0],
            free: Vec::new(),
            more: String::new(),
            pack: <[u8]>::to_vec,
        }
    }

    pub(super) fn after(&self, before: &[u8]) -> Vec<u8> {
        let mut out = before.to_vec();
        let mut rows: Vec<(u32, [u64; 3])> = self
            .free
            .iter()
            .map(|(number, one, two)| (*number, [0, *one, *two]))
            .collect();
        for (number, body) in &self.objects {
            rows.push((*number, [1, out.len() as u64, 0]));
            out.extend(format!("{number} 0 obj\n").into_bytes());
            out.extend(body);
            out.extend(b"\nendobj\n");
        }
        let own = rows.iter().map(|(number, _)| *number).max().unwrap_or(8) + 1;
        let own = own.max(90);
        let at = out.len();
        rows.push((own, [1, at as u64, 0]));
        rows.sort_unstable();
        let index: String = rows
            .iter()
            .map(|(number, _)| format!("{number} 1 "))
            .collect();
        let mut data = Vec::new();
        for (_, row) in &rows {
            for (value, width) in row.iter().zip(self.widths) {
                data.extend_from_slice(&value.to_be_bytes()[8 - width..]);
            }
        }
        let data = (self.pack)(&data);
        let [kind, one, two] = self.widths;
        out.extend(
            format!(
                "{own} 0 obj\n<< /Type /XRef /Size {} /Root 1 0 R /Prev {} /W [{kind} {one} {two}] /Index [{index}] {} /Length {} >>\nstream\n",
                own + 1,
                last_xref(before),
                self.more,
                data.len()
            )
            .into_bytes(),
        );
        out.extend(data);
        out.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").into_bytes());
        out
    }
}

/// The page again, with another drawing, packed where only a viewer that
/// rebuilds the file finds it.
fn another_page(entries: &str) -> Vec<u8> {
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 81 0 R /Resources << /Font << /F1 6 0 R >> >> >>";
    let packed = deflate(format!("3 0 {page}").as_bytes());
    let mut body = format!(
        "<< {entries} /N 1 /First 4 /Filter /FlateDecode /Length {} >>\nstream\n",
        packed.len()
    )
    .into_bytes();
    body.extend(packed);
    body.extend(b"\nendstream");
    body
}

fn another_drawing() -> Vec<u8> {
    stream("", "BT /F1 14 Tf 10 150 Td (FORGED BY REPAIR) Tj ET").into_bytes()
}

/// A store that also leads to the hidden page.
fn store_with(desk: &Desk, good: &[u8]) -> Vec<u8> {
    desk.catalog(good, |catalog| {
        let file = File::read(&desk.sheet, good).expect("reads");
        let mut store = file
            .last()
            .dict(super::value::get(catalog, "DSS"))
            .expect("a store");
        store.insert(
            b"VRI".to_vec(),
            Value::Dict(dict("<< /A 80 0 R /B 81 0 R >>")),
        );
        catalog.insert(b"DSS".to_vec(), Value::Dict(store));
    })
    .into_bytes()
}

/// A name, the desk, the forged file and the good one.
pub(super) type Hidden = (&'static str, Desk, Vec<u8>, Vec<u8>);

fn after_the_signature() -> Vec<Hidden> {
    let mut found: Vec<Hidden> = Vec::new();
    let mut add = |name, change: &dyn Fn(&mut Appended)| {
        let desk = Desk::new("");
        let good = desk.lasting(&desk.signed());
        let mut appended = Appended::new(vec![
            (1, store_with(&desk, &good)),
            (80, another_page("/Type /ObjStm")),
            (81, another_drawing()),
        ]);
        change(&mut appended);
        let forged = appended.after(&good);
        found.push((name, desk, forged, good));
    };
    add("a filter that is nothing", &|appended| {
        appended.more = "/Filter [ null ]".into();
    });
    add("a free row past every file", &|appended| {
        appended.widths = [1, 8, 0];
        appended.free = vec![(79, u64::MAX, 0)];
    });
    found
}

/// The same inside the signed revision, beside the signature.
fn in_the_signed_revision() -> Hidden {
    let desk = Desk::new("");
    let signature =
        waiting(APPROVAL).replace("/Filter /Adobe", "/A 80 0 R /B 81 0 R /Filter /Adobe");
    let appended = Appended {
        more: "/Filter [ null ]".into(),
        ..Appended::new(vec![
            (1, "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [21 0 R] /SigFlags 3 >> >>".into()),
            (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 6 0 R >> >> /Annots [21 0 R] >>".into()),
            (21, "<< /FT /Sig /T (S) /V 22 0 R /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /F 132 /P 3 0 R >>".into()),
            (22, signature.into_bytes()),
            (80, another_page("/Type /ObjStm")),
            (81, another_drawing()),
        ])
    };
    let good = desk.signed();
    let forged = seal(appended.after(&desk.sheet), |message| {
        desk.world.sign(message, &Style::default())
    });
    ("beside the signature", desk, forged, good)
}

/// Free text on a report without a form, and a form that brings its font.
fn in_another_font() -> Hidden {
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 6 0 R >> >> /Annots [8 0 R] >>";
    let note = "<< /Type /Annot /Subtype /FreeText /Rect [20 40 180 90] /Contents (Approved: 100 EUR) /DA (/Evil 18 Tf 0 g) /F 4 >>";
    let desk = Desk::on(update(&Desk::new("").sheet, &[(3, page), (8, note)], ""));
    let good = desk.signed();
    let catalog = desk.catalog(&good, |catalog| {
        let mut form = form(catalog);
        form.insert(
            b"DR".to_vec(),
            Value::Dict(dict("<< /Font << /Evil 40 0 R >> >>")),
        );
        form.insert(
            b"Fields".to_vec(),
            Value::List(vec![Value::Ref(21, 0)].into()),
        );
        catalog.insert(b"AcroForm".to_vec(), Value::Dict(form));
    });
    let objects = [
        (1, catalog.as_str()),
        (3, &page.replace("[8 0 R]", "[8 0 R 21 0 R]")),
        (
            21,
            "<< /FT /Sig /T (S) /V 22 0 R /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /F 132 /P 3 0 R >>",
        ),
        (22, &waiting(APPROVAL)),
        (
            40,
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /zero 41 0 R /one 41 0 R >> /Encoding << /Type /Encoding /Differences [48 /zero /one] >> /FirstChar 48 /LastChar 49 /Widths [1000 1000] /Resources << >> >>",
        ),
        (
            41,
            &stream("", "1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f"),
        ),
    ];
    let forged = seal(update(&desk.sheet, &objects, ""), |message| {
        desk.world.sign(message, &Style::default())
    });
    ("a font for free text", desk, forged, good)
}

/// Each file as it was sent, and made to last where it was only signed.
pub(super) fn all() -> Vec<Hidden> {
    let mut all = after_the_signature();
    all.extend([in_the_signed_revision(), in_another_font()]);
    all
}

#[test]
fn a_document_hidden_for_a_viewer_that_stumbles_is_refused() {
    for (name, desk, forged, good) in all() {
        is_refused(name, &desk, &forged);
        assert_eq!(desk.verdicts(&good)[0], "accepted", "{name}");
    }
}

/// A name, and what it does to a revision.
type Way<'w> = (&'w str, &'w dyn Fn(&mut Appended));

/// The first lock by itself: these hide nothing.
#[test]
fn a_cross_reference_a_viewer_may_not_read_is_refused() {
    let desk = Desk::new("");
    let good = desk.signed();
    let catalog = desk.catalog(&good, |_| {}).into_bytes();
    let with = |change: &dyn Fn(&mut Appended)| {
        let mut appended = Appended::new(vec![(1, catalog.clone())]);
        change(&mut appended);
        refusal(&desk.sheet, &appended.after(&good))
    };
    let flate = "/Filter /FlateDecode";
    let taken: [Way; 7] = [
        ("as it is", &|_| {}),
        ("the widths of iText", &|appended| {
            appended.widths = [1, 5, 2];
            appended.free = vec![(0, 0, 65_535)];
        }),
        ("a free number leads to the next", &|appended| {
            appended.free = vec![(79, 91, 0)];
        }),
        ("a filter", &|appended| {
            appended.more = flate.into();
            appended.pack = deflate;
        }),
        ("a list of one filter", &|appended| {
            appended.more = "/Filter [/FlateDecode]".into();
            appended.pack = deflate;
        }),
        ("a filter that is null", &|appended| {
            appended.more = "/Filter null".into();
        }),
        ("parameters that say nothing", &|appended| {
            appended.more = format!("{flate} /DecodeParms << /Predictor 1 >>");
            appended.pack = deflate;
        }),
    ];
    for (name, change) in taken {
        assert_eq!(with(change), "accepted", "{name}");
    }
    let refused: [Way; 9] = [
        ("a list of nothing", &|appended| {
            appended.more = "/Filter []".into();
        }),
        ("a list of null", &|appended| {
            appended.more = "/Filter [ null ]".into();
        }),
        ("a filter and null", &|appended| {
            appended.more = "/Filter [/FlateDecode null]".into();
            appended.pack = deflate;
        }),
        ("two filters", &|appended| {
            appended.more = "/Filter [/FlateDecode /FlateDecode]".into();
            appended.pack = |rows| deflate(&deflate(rows));
        }),
        ("parameters that are a list of null", &|appended| {
            appended.more = format!("{flate} /DecodeParms [null]");
            appended.pack = deflate;
        }),
        ("a wide middle", &|appended| appended.widths = [1, 6, 0]),
        ("a wide end", &|appended| appended.widths = [1, 4, 3]),
        ("a free number past the file", &|appended| {
            appended.free = vec![(79, 1000, 0)];
        }),
        ("a free number past any viewer", &|appended| {
            appended.widths = [1, 5, 0];
            appended.free = vec![(79, 0xff_ffff_ffff, 0)];
        }),
    ];
    for (name, change) in refused {
        assert_eq!(with(change), messages::UNREADABLE, "{name}");
    }
}

/// The second lock by itself: the cross-reference is as it should be, and
/// what somebody else would take for part of the file has a reason.
#[test]
fn an_object_that_poses_as_what_holds_a_file_together_is_refused() {
    let desk = Desk::new("");
    let good = desk.lasting(&desk.signed());
    let with = |body: Vec<u8>| {
        let objects = vec![
            (1, store_with(&desk, &good)),
            (80, body),
            (81, b"(nothing)".to_vec()),
        ];
        let forged = Appended::new(objects).after(&good);
        refusal(&desk.sheet, &forged)
    };
    assert_eq!(with(b"<< /N 1 /First 4 >>".to_vec()), "accepted");
    for body in [
        another_page("/Type /ObjStm"),
        another_page("/Type /Obj#53tm"),
        another_page(""),
        stream("/W [1 2 1] /Index [3 1]", "abcd").into_bytes(),
        b"<< /Type /XRef /Size 9 >>".to_vec(),
        b"<< /Type /XRef /Root 81 0 R >>".to_vec(),
        b"<< /Root (x) >>".to_vec(),
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"[ 1 << /Root 1 0 R >> ]".to_vec(),
        b"[ 1 << /Info 5 0 R >> ]".to_vec(),
    ] {
        let text = String::from_utf8_lossy(&body).into_owned();
        assert_eq!(with(body), messages::UNREADABLE, "{text}");
    }
}

/// The third lock by itself: no viewer takes these for more than they are,
/// and still nobody has said what they are.
#[test]
fn a_stream_is_what_its_place_says() {
    let desk = Desk::new("");
    let good = desk.lasting(&desk.signed());
    let whole = certificate("x");
    let with = |store: &str, body: &str| {
        let catalog = desk.catalog(&good, |catalog| {
            catalog.insert(b"DSS".to_vec(), Value::Dict(dict(store)));
        });
        refusal(
            &desk.sheet,
            &update(&good, &[(1, &catalog), (80, body)], ""),
        )
    };
    let plain = stream("", &whole);
    for store in [
        "<< /Certs [80 0 R] >>",
        "<< /Certs [80 0 R] /VRI << /A << /Cert [80 0 R] >> >> >>",
    ] {
        assert_eq!(with(store, &plain), "accepted", "{store}");
    }
    for (store, body) in [
        ("<< /VRI << /A 80 0 R >> >>", plain.clone()),
        ("<< /VRI << /A << /TS 80 0 R >> >> >>", plain.clone()),
        ("<< /VRI << /A << /Cert [80 0 R] >> >> >>", plain.clone()),
        ("<< /CRLs [80 0 R] >>", plain.clone()),
        ("<< /OCSPs [80 0 R] >>", plain.clone()),
        ("<< /Certs [80 0 R] >>", stream("", &format!("{whole} "))),
        (
            "<< /Certs [80 0 R] >>",
            stream("", &whole[..whole.len() - 1]),
        ),
        ("<< /Certs [80 0 R] >>", stream("/Type /XObject", &whole)),
        ("<< /Certs [80 0 R] >>", stream("/Type /Metadata", &whole)),
    ] {
        assert_ne!(with(store, &body), "accepted", "{store} {body:?}");
    }
    // The same beside the signature, under a key nobody knows, and in a form.
    let sign = |more: &str, in_form: &str, body: &str| {
        let objects = [
            (
                1,
                &*format!(
                    "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [21 0 R] /SigFlags 3 {in_form} >> >>"
                ),
            ),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 6 0 R >> >> /Annots [21 0 R] >>",
            ),
            (
                21,
                "<< /FT /Sig /T (S) /V 22 0 R /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /F 132 /P 3 0 R /AP << /N 24 0 R >> >>",
            ),
            (
                22,
                &waiting(APPROVAL).replace("/Filter /Adobe", &format!("{more} /Filter /Adobe")),
            ),
            (24, body),
            (80, &stream("", "x")),
        ];
        let objects =
            &objects[..objects.len() - usize::from(more.is_empty() && in_form.is_empty())];
        desk.alone(&cover(update(&desk.sheet, objects, "")))[0]
    };
    let picture = stream("/Type /XObject /Subtype /Form /BBox [0 0 0 0]", "");
    assert_eq!(sign("", "", &picture), "accepted");
    for (more, in_form, body) in [
        ("/A 80 0 R", "", &picture),
        ("/Prop_Build << /App << /X 80 0 R >> >>", "", &picture),
        ("", "/DR << /XObject << /X 80 0 R >> >>", &picture),
        ("", "", &stream("/Type /Metadata", "")),
        ("", "", &stream("/Type /EmbeddedFile", "")),
    ] {
        assert_eq!(
            sign(more, in_form, body),
            messages::SOMETHING_ADDED,
            "{more}{in_form} {body}"
        );
    }
}

/// A title in our own bytes is somebody's text too.
#[test]
fn what_we_handed_out_is_one_document_as_well() {
    let titled = |number: u32, title: &str| {
        let information = format!("<< /Title ({title}) /Producer (ours) >>");
        let sheet = update(&Desk::new("").sheet, &[(number, &information)], "");
        File::read(&sheet, &sheet).map_or_else(|refusal| refusal.key(), |_| "accepted")
    };
    assert_eq!(titled(5, "Report 7"), "accepted");
    assert_eq!(titled(5, "The waste stream, obj 4 0, trailer"), "accepted");
    assert_eq!(titled(5, "\n5 0 obj"), messages::UNREADABLE);
    assert_eq!(titled(5, "\n4 0 obj [ ]"), messages::UNREADABLE);
    assert_eq!(titled(5, "\n99 0 obj [ ]"), messages::UNREADABLE);
    assert_eq!(titled(5, "<< /Type /ObjStm"), messages::UNREADABLE);
    // The trailer behind it has the last word.
    assert_eq!(titled(5, "<< /Root 4 0 R"), "accepted");
}

/// Each of the two checks says it: free text listens to a form that was not
/// there before.
#[test]
fn a_form_that_comes_with_the_signature_changes_no_free_text() {
    let (name, desk, forged, _) = in_another_font();
    assert_eq!(
        desk.alone(&forged),
        [messages::CONTENT_CHANGED; 2],
        "{name}"
    );
}

#[test]
#[ignore = "needs pdftotext and pdftoppm; prints what a viewer shows for each file"]
fn what_a_viewer_shows_for_the_hidden_documents() {
    for (name, desk, forged, good) in all() {
        let (text, picture) = viewed(name, &forged);
        let (honest, honest_picture) = viewed("good", &good);
        println!(
            "{name}: {:?}, alone {:?}",
            desk.verdicts(&forged),
            desk.alone(&forged)
        );
        println!(
            "  {text:?} for {honest:?}, picture the same: {}",
            picture == honest_picture
        );
    }
}
