//! Everybody a signature needs, and the network between them, for the tests.

use std::cell::{Cell, RefCell};

use crate::algorithm::Hash;
use crate::check::Refusal;
use crate::der::{self, sequence, tlv};
use crate::evidence::Answers;
use crate::loaded::{Loaded, Trust};
use crate::mint::*;
use crate::pdf::{File, Kind, append_field};

/// A statement of the time, as a server may write it wrongly.
#[derive(Default, Clone)]
pub(crate) struct Clockwork {
    pub(crate) other_nonce: bool,
    pub(crate) other_message: bool,
    pub(crate) other_policy: bool,
    pub(crate) refuses: bool,
    /// Seconds the clock is off.
    pub(crate) off: i64,
}

/// Everybody the tests need, and the network between them.
pub(crate) struct World {
    pub(crate) root: Holder,
    pub(crate) middle: Holder,
    pub(crate) signer: Holder,
    pub(crate) responder: Holder,
    pub(crate) stamp_root: Holder,
    pub(crate) stamper: Holder,
    /// The clock the network answers by.
    pub(crate) clock: Cell<i64>,
    /// Number, time and reason.
    pub(crate) revoked: RefCell<Vec<(u64, i64, Option<u8>)>>,
    /// What every answer about a revoked certificate says beside that.
    pub(crate) beside: RefCell<Vec<Extension>>,
    pub(crate) ocsp_is_silent: Cell<bool>,
    pub(crate) crl_is_silent: Cell<bool>,
    pub(crate) stamping: RefCell<Clockwork>,
    pub(crate) asked: RefCell<Vec<String>>,
}

impl World {
    pub(crate) fn new(scheme: Scheme) -> Self {
        let root = Draft {
            to: NOW + 20 * YEAR,
            ..Draft::new("Test root", 1, vec![authority(None), usage(ISSUES)])
        }
        .mint(Scheme::P384, None);
        let middle = Draft {
            to: NOW + 10 * YEAR,
            ..Draft::new(
                "Test issuer",
                2,
                vec![
                    authority(Some(0)),
                    usage(ISSUES),
                    asks_ocsp(),
                    asks_crl("root"),
                ],
            )
        }
        .mint(Scheme::P256, Some(&root));
        let signer = person("Ada", NAMED, 3).mint(scheme, Some(&middle));
        let responder = Draft::new(
            "Test responder",
            4,
            vec![usage(SIGNS), purpose(false, &[ANSWERING])],
        )
        .mint(Scheme::P256, Some(&middle));
        let stamp_root = Draft {
            to: NOW + 30 * YEAR,
            ..Draft::new("Test stamp root", 5, vec![authority(None), usage(ISSUES)])
        }
        .mint(Scheme::P384, None);
        let stamper = stamper(&stamp_root, 6, NOW + 5 * YEAR);
        Self {
            root,
            middle,
            signer,
            responder,
            stamp_root,
            stamper,
            clock: Cell::new(NOW),
            revoked: RefCell::default(),
            beside: RefCell::default(),
            ocsp_is_silent: Cell::new(false),
            crl_is_silent: Cell::new(false),
            stamping: RefCell::default(),
            asked: RefCell::default(),
        }
    }

    /// The authority that answers for a number.
    fn issuer_of(&self, serial: u64) -> &Holder {
        match serial {
            2 => &self.root,
            6.. if serial < 20 => &self.stamp_root,
            _ => &self.middle,
        }
    }

    pub(crate) fn sign(&self, message: &[u8], style: &Style) -> Vec<u8> {
        cms(
            &self.signer,
            &[&self.middle.der],
            message,
            false,
            style,
            |_| None,
        )
    }

    /// Sign, and stamp the signature value as many programs do.
    pub(crate) fn sign_and_stamp(&self, message: &[u8]) -> Vec<u8> {
        cms(
            &self.signer,
            &[&self.middle.der],
            message,
            false,
            &Style::default(),
            |value| Some(self.token(value, &[1; 16])),
        )
    }

    /// A timestamp token over `message`.
    pub(crate) fn token(&self, message: &[u8], nonce: &[u8]) -> Vec<u8> {
        self.token_by(
            &self.stamper,
            &Hash::Sha256.of(message),
            nonce,
            &Style::default(),
        )
    }

    pub(crate) fn token_by(
        &self,
        stamper: &Holder,
        digest: &[u8],
        nonce: &[u8],
        style: &Style,
    ) -> Vec<u8> {
        let wrong = self.stamping.borrow().clone();
        let nonce = if wrong.other_nonce { &[9; 16] } else { nonce };
        let digest = if wrong.other_message {
            Hash::Sha256.of(b"something else")
        } else {
            digest.to_vec()
        };
        let policy = if wrong.other_policy {
            "1.2.3.4.9"
        } else {
            POLICY
        };
        let statement = sequence(&[
            &number(1),
            &name(policy),
            &sequence(&[&Hash::Sha256.identifier(), &octets(&digest)]),
            &number(77),
            &long_time(self.clock.get() + wrong.off),
            &tlv(der::INTEGER, nonce),
        ]);
        cms(stamper, &[], &statement, true, style, |_| None)
    }
}

impl Answers for World {
    fn ocsp(&self, address: &str, question: &[u8]) -> Option<Vec<u8>> {
        self.asked.borrow_mut().push(address.to_string());
        if self.ocsp_is_silent.get() {
            return None;
        }
        let mut request = der::whole(question, der::SEQUENCE)
            .and_then(|request| request.inside().take(der::SEQUENCE))
            .expect("a request")
            .inside();
        let list = request.take(der::SEQUENCE).expect("a list");
        let nonce = request.take(0xa2).expect("a nonce").body;
        let id = list
            .inside()
            .take(der::SEQUENCE)
            .and_then(|request| request.inside().take(der::SEQUENCE))
            .expect("a certificate id");
        let serial = id
            .inside()
            .all_any()
            .last()
            .expect("a number")
            .number()
            .ok()?;
        let nonce = nonce[nonce.len() - 16..].to_vec();
        let now = self.clock.get();
        let issuer = self.issuer_of(serial);
        let revoked = self
            .revoked
            .borrow()
            .iter()
            .find(|(number, at, _)| *number == serial && *at <= now)
            .map(|(_, at, reason)| (*at, *reason));
        let said = Said {
            beside: match revoked {
                Some(_) => self.beside.borrow().clone(),
                None => Vec::new(),
            },
            revoked,
            nonce: Some(nonce),
            ..Said::good(now - 60)
        };
        // The issuer of the signers delegates, the roots answer themselves.
        let responder = if std::ptr::eq(issuer, &self.middle) {
            &self.responder
        } else {
            issuer
        };
        Some(ocsp(&said, serial, issuer, responder))
    }

    fn crl(&self, address: &str) -> Option<Vec<u8>> {
        self.asked.borrow_mut().push(address.to_string());
        if self.crl_is_silent.get() {
            return None;
        }
        let issuer = match address.rsplit('/').next() {
            Some("root") => &self.root,
            Some("stamps") => &self.stamp_root,
            _ => &self.middle,
        };
        let now = self.clock.get();
        let beside = self.beside.borrow().clone();
        let revoked: Vec<Entry> = self
            .revoked
            .borrow()
            .iter()
            .filter(|(number, at, _)| *at <= now && std::ptr::eq(self.issuer_of(*number), issuer))
            .map(|(number, at, reason)| {
                let reason = reason.map(because);
                (
                    *number,
                    *at,
                    reason.into_iter().chain(beside.clone()).collect(),
                )
            })
            .collect();
        Some(crl_of(issuer, &revoked, now - 60, now + DAY, &[]))
    }
}

/// A one-page PDF.
pub(crate) fn paper() -> Vec<u8> {
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut table = String::from("0000000000 65535 f \n");
    for (index, body) in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>",
        "<< /Length 28 >>\nstream\n0 0 50 50 re f % pH is 6.5 \nendstream",
    ]
    .iter()
    .enumerate()
    {
        table.push_str(&format!("{:010} 00000 n \n", pdf.len()));
        pdf.extend(format!("{} 0 obj\n{body}\nendobj\n", index + 1).into_bytes());
    }
    let at = pdf.len();
    pdf.extend(
        format!("xref\n0 5\n{table}trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n")
            .into_bytes(),
    );
    pdf
}

impl World {
    /// The paper, signed the way a program on somebody's computer does.
    pub(crate) fn load(&self, sign: impl FnOnce(&[u8]) -> Vec<u8>) -> Vec<u8> {
        self.load_on(&paper(), sign)
    }

    /// The same on another paper.
    pub(crate) fn load_on(&self, paper: &[u8], sign: impl FnOnce(&[u8]) -> Vec<u8>) -> Vec<u8> {
        let file = File::read(paper, paper).expect("reads");
        let prepared = append_field(&file, &[], Kind::Approval, 12 * 1024).expect("a field");
        let signature = sign(&prepared.covered());
        prepared.embed(&signature).expect("fits")
    }

    /// Ask something about a loaded file at `now`, with this world's roots.
    pub(crate) fn about<T>(
        &self,
        file: &[u8],
        now: i64,
        ask: impl FnOnce(&Loaded<'_>) -> Result<T, Refusal>,
    ) -> Result<T, &'static str> {
        self.about_on(&paper(), file, now, ask)
    }

    /// The same about a file that began as another paper.
    pub(crate) fn about_on<T>(
        &self,
        original: &[u8],
        file: &[u8],
        now: i64,
        ask: impl FnOnce(&Loaded<'_>) -> Result<T, Refusal>,
    ) -> Result<T, &'static str> {
        self.clock.set(now);
        ask(&Loaded {
            original,
            file,
            named: &[NAMED],
            trust: Trust {
                signer_roots: &[&self.root.der],
                stamp_roots: &[&self.stamp_root.der],
                intermediates: &[],
                stamp_policies: &[POLICY],
            },
            now,
        })
        .map_err(|refusal| refusal.key())
    }
}
