use super::{Answer, Status, crl, ocsp};
use crate::certificate::Certificate;
use crate::der;
use crate::mint::*;
use crate::mint::{crl as mint_crl, ocsp as mint_ocsp};

struct Office {
    issuer: Holder,
    ada: Certificate,
    responder: Holder,
}

fn issuer() -> Holder {
    Draft::new("Issuer", 2, vec![authority(None), usage(ISSUES)]).mint(Scheme::P256, None)
}

fn responder(extensions: Vec<Extension>, issuer: &Holder) -> Holder {
    Draft::new("Responder", 4, extensions).mint(Scheme::P384, Some(issuer))
}

fn read(holder: &Holder) -> Certificate {
    Certificate::read(&holder.der).expect("reads")
}

fn office() -> Office {
    let issuer = issuer();
    Office {
        ada: read(&person("Ada", NAMED, 3).mint(Scheme::P256, Some(&issuer))),
        responder: responder(vec![usage(SIGNS), purpose(false, &[ANSWERING])], &issuer),
        issuer,
    }
}

impl Office {
    fn ask(&self, bytes: &[u8]) -> Option<Answer> {
        ocsp(bytes, &self.ada, &read(&self.issuer), None)
    }

    fn look(&self, bytes: &[u8]) -> Option<Answer> {
        crl(bytes, &self.ada, &read(&self.issuer))
    }
}

#[test]
fn an_answer_counts_from_the_issuer_or_its_delegate() {
    let office = office();
    let said = Said::good(NOW);
    for signer in [&office.issuer, &office.responder] {
        let answer = office
            .ask(&mint_ocsp(&said, 3, &office.issuer, signer))
            .expect("an answer");
        assert_eq!(answer.status, Status::Good);
        assert!(answer.is_about(NOW, NOW));
    }
    let revoked = Said {
        revoked: Some((NOW - DAY, Some(1))),
        ..Said::good(NOW)
    };
    assert_eq!(
        office
            .ask(&mint_ocsp(&revoked, 3, &office.issuer, &office.responder))
            .expect("an answer")
            .status,
        Status::Revoked {
            at: NOW - DAY,
            reason: Some(1)
        }
    );
}

#[test]
fn an_answer_signed_by_a_stranger_is_no_answer() {
    let office = office();
    let said = Said::good(NOW);
    let elsewhere = issuer();
    let stranger = responder(vec![usage(SIGNS), purpose(false, &[ANSWERING])], &elsewhere);
    let not_told_to = responder(vec![usage(SIGNS)], &office.issuer);
    let ended = Draft {
        to: NOW - DAY,
        ..Draft::new("Responder", 4, vec![purpose(false, &[ANSWERING])])
    }
    .mint(Scheme::P256, Some(&office.issuer));
    for (who, signer) in [
        ("a responder of another issuer", &stranger),
        ("another issuer with the same name", &elsewhere),
        ("a certificate that is not a responder's", &not_told_to),
        ("a responder whose certificate ended", &ended),
    ] {
        assert_eq!(
            office.ask(&mint_ocsp(&said, 3, &office.issuer, signer)),
            None,
            "{who}"
        );
    }
}

#[test]
fn an_answer_about_another_certificate_or_time_is_no_answer() {
    let office = office();
    let ask = |said: &Said, serial| {
        office.ask(&mint_ocsp(said, serial, &office.issuer, &office.responder))
    };
    assert_eq!(ask(&Said::good(NOW), 5), None, "another number");
    let stale = ask(&Said::good(NOW - 3 * DAY), 3).expect("reads");
    assert!(!stale.is_about(NOW, NOW), "stale");
    assert!(stale.is_about(NOW - 3 * DAY, NOW), "it was in date then");
    let early = ask(&Said::good(NOW + DAY), 3).expect("reads");
    assert!(!early.is_about(NOW, NOW), "not there yet");
    let endless = ask(
        &Said {
            until: None,
            ..Said::good(NOW - 2 * DAY)
        },
        3,
    )
    .expect("reads");
    assert!(
        !endless.is_about(NOW, NOW),
        "an answer with no end is good for a day"
    );
    let forgotten = NOW + 3 * YEAR;
    let responder = Draft {
        to: NOW + 9 * YEAR,
        ..Draft::new("R", 4, vec![purpose(false, &[ANSWERING])])
    }
    .mint(Scheme::P256, Some(&office.issuer));
    assert_eq!(
        office.ask(&mint_ocsp(
            &Said::good(forgotten),
            3,
            &office.issuer,
            &responder
        )),
        None,
        "the certificate ended, and its issuer may have forgotten it"
    );
}

#[test]
fn a_nonce_that_is_not_ours_is_refused() {
    let office = office();
    let issuer = read(&office.issuer);
    let answer = |nonce: Option<Vec<u8>>| {
        let said = Said {
            nonce,
            ..Said::good(NOW)
        };
        let bytes = mint_ocsp(&said, 3, &office.issuer, &office.responder);
        ocsp(&bytes, &office.ada, &issuer, Some(b"ours")).is_some()
    };
    assert!(answer(Some(b"ours".to_vec())));
    assert!(answer(None), "a responder may leave it out");
    assert!(!answer(Some(b"another".to_vec())));
}

#[test]
fn one_changed_byte_spoils_an_answer_and_a_list() {
    let office = office();
    let answer = mint_ocsp(&Said::good(NOW), 3, &office.issuer, &office.issuer);
    let list = mint_crl(&office.issuer, &[(9, NOW - DAY, 1)], NOW, NOW + DAY, &[]);
    let certificate_at = answer.len() - office.issuer.der.len();
    for at in 0..answer.len() {
        let mut other = answer.clone();
        other[at] ^= 1;
        // The issuer's own certificate beside the answer is not needed.
        if at < certificate_at - 8 {
            assert_eq!(office.ask(&other), None, "byte {at}");
        } else {
            let _ = office.ask(&other);
        }
    }
    for at in 0..list.len() {
        let mut other = list.clone();
        other[at] ^= 1;
        assert_eq!(office.look(&other), None, "byte {at}");
    }
    for end in 0..answer.len() {
        assert_eq!(office.ask(&answer[..end]), None);
    }
    for end in 0..list.len() {
        assert_eq!(office.look(&list[..end]), None);
    }
}

#[test]
fn a_list_counts_when_it_is_whole_and_the_issuers() {
    let office = office();
    let list = |revoked: &[(u64, i64, u8)], more: &[Extension]| {
        office.look(&mint_crl(&office.issuer, revoked, NOW, NOW + DAY, more))
    };
    assert_eq!(
        list(&[(9, NOW, 1)], &[]).expect("a list").status,
        Status::Good
    );
    assert_eq!(list(&[], &[]).expect("an empty list").status, Status::Good);
    assert_eq!(
        list(&[(9, NOW, 1), (3, NOW - DAY, 4)], &[])
            .expect("a list")
            .status,
        Status::Revoked {
            at: NOW - DAY,
            reason: Some(4)
        }
    );
    let stranger = mint_crl(&issuer(), &[], NOW, NOW + DAY, &[]);
    assert_eq!(
        office.look(&stranger),
        None,
        "the same name with another key"
    );
    let old = mint_crl(&office.issuer, &[], NOW - 9 * DAY, NOW - 8 * DAY, &[]);
    assert!(!office.look(&old).expect("reads").is_about(NOW, NOW));

    for critical in [true, false] {
        let delta = ("2.5.29.27", critical, number(6));
        assert_eq!(list(&[], &[delta]), None, "only what changed");
    }
    let point = |fields: &[u8]| ("2.5.29.28", true, der::sequence(&[fields]));
    let at = |address: &str| der::tlv(0xa0, &der::tlv(0xa0, &der::tlv(0x86, address.as_bytes())));
    assert!(list(&[], &[point(&at("http://crl.test/issuer"))]).is_some());
    assert_eq!(list(&[], &[point(&at("http://crl.test/other-half"))]), None);
    assert!(
        list(&[], &[point(&[0x81, 1, 0xff])]).is_some(),
        "users only"
    );
    assert_eq!(
        list(&[], &[point(&[0x82, 1, 0xff])]),
        None,
        "authorities only"
    );
    assert_eq!(
        list(&[], &[point(&[0x84, 1, 0xff])]),
        None,
        "other issuers' too"
    );
}

#[test]
fn what_is_said_beside_a_revocation_is_read() {
    let office = office();
    let said = |status, beside| {
        let said = Said {
            revoked: status,
            beside,
            ..Said::good(NOW)
        };
        office
            .ask(&mint_ocsp(&said, 3, &office.issuer, &office.responder))
            .map(|answer| answer.status)
    };
    let listed = |serial, beside| {
        office
            .look(&crl_of(
                &office.issuer,
                &[(serial, NOW, beside)],
                NOW,
                NOW + DAY,
                &[],
            ))
            .map(|answer| answer.status)
    };
    let revoked = |at, reason| Some(Status::Revoked { at, reason });
    let stolen = NOW - 9 * DAY;
    let on_a_list = Some((NOW, Some(1)));
    assert_eq!(
        said(on_a_list, vec![invalid_since(stolen)]),
        revoked(stolen, Some(1))
    );
    assert_eq!(
        listed(3, vec![because(1), invalid_since(stolen)]),
        revoked(stolen, Some(1))
    );
    assert_eq!(
        said(on_a_list, vec![invalid_since(NOW + DAY)]),
        revoked(NOW, Some(1)),
        "the earlier one"
    );
    assert_eq!(
        listed(3, vec![invalid_since(NOW + DAY)]),
        revoked(NOW, None),
        "the earlier one"
    );
    let broken = ("2.5.29.24", false, number(7));
    for beside in [strange(), broken] {
        assert_eq!(said(on_a_list, vec![beside.clone()]), Some(Status::Unclear));
        assert_eq!(listed(3, vec![beside]), Some(Status::Unclear));
    }
    assert_eq!(
        said(None, vec![strange()]),
        Some(Status::Unclear),
        "good, but"
    );
    assert_eq!(
        listed(9, vec![strange()]),
        None,
        "a list that cannot be followed says nothing"
    );
    assert_eq!(listed(9, vec![because(1)]), Some(Status::Good));
}
