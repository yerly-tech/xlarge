//! Certificates, answers, lists, stamps and signatures for the tests.
//!
//! Everything here is written byte by byte with keys made on the spot, so a
//! test can also write the wrong one. No real person's or provider's
//! certificate is used. OpenSSL reads the good ones in `openssl_tests`.

use std::sync::OnceLock;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::KeySize;
use aws_lc_rs::signature::{self, EcdsaKeyPair, KeyPair, RsaKeyPair};

use crate::algorithm::{Hash, SHA1, sha1_name};
use crate::der::{self, oid, sequence, tlv};

/// 2027-01-15, the day the tests happen on.
pub(crate) const NOW: i64 = 1_800_000_000;
pub(crate) const DAY: i64 = 86_400;
pub(crate) const YEAR: i64 = 365 * DAY;
pub(crate) const NAMED: &str = "10000000146";
pub(crate) const POLICY: &str = "1.2.3.4.1";

pub(crate) fn name(dotted: &str) -> Vec<u8> {
    tlv(der::OID, &oid(dotted).expect("a dotted number"))
}

pub(crate) fn octets(bytes: &[u8]) -> Vec<u8> {
    tlv(der::OCTETS, bytes)
}

fn bits(bytes: &[u8]) -> Vec<u8> {
    tlv(der::BITS, &[&[0], bytes].concat())
}

pub(crate) fn number(value: u64) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let skip = bytes.iter().take_while(|byte| **byte == 0).count().min(7);
    let mut body = bytes[skip..].to_vec();
    if body[0] & 0x80 != 0 {
        body.insert(0, 0);
    }
    tlv(der::INTEGER, &body)
}

fn digits(at: i64) -> String {
    // Howard Hinnant's civil_from_days.
    let (days, clock) = (at.div_euclid(DAY) + 719_468, at.rem_euclid(DAY));
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}{:02}{:02}{:02}Z",
        clock / 3600,
        clock % 3600 / 60,
        clock % 60
    )
}

pub(crate) fn long_time(at: i64) -> Vec<u8> {
    tlv(der::TIME, digits(at).as_bytes())
}

/// The form certificates and lists use: two digits of the year until 2050.
fn time(at: i64) -> Vec<u8> {
    let digits = digits(at);
    if digits.as_str() < "2050" {
        tlv(der::UTC_TIME, &digits.as_bytes()[2..])
    } else {
        long_time(at)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scheme {
    Pkcs1(Hash),
    Pss(Hash),
    P256,
    P384,
}

pub(crate) const EVERY_SCHEME: [Scheme; 8] = [
    Scheme::Pkcs1(Hash::Sha256),
    Scheme::Pkcs1(Hash::Sha384),
    Scheme::Pkcs1(Hash::Sha512),
    Scheme::Pss(Hash::Sha256),
    Scheme::Pss(Hash::Sha384),
    Scheme::Pss(Hash::Sha512),
    Scheme::P256,
    Scheme::P384,
];

enum Secret {
    Rsa(&'static RsaKeyPair),
    Ec(EcdsaKeyPair),
}

pub(crate) struct Key {
    pub(crate) scheme: Scheme,
    secret: Secret,
}

/// One RSA key for all tests: making one takes longer than the test.
fn rsa_key() -> &'static RsaKeyPair {
    static KEY: OnceLock<RsaKeyPair> = OnceLock::new();
    KEY.get_or_init(|| RsaKeyPair::generate(KeySize::Rsa2048).expect("an rsa key"))
}

impl Key {
    pub(crate) fn new(scheme: Scheme) -> Self {
        let secret = match scheme {
            Scheme::Pkcs1(_) | Scheme::Pss(_) => Secret::Rsa(rsa_key()),
            Scheme::P256 => Secret::Ec(
                EcdsaKeyPair::generate(&signature::ECDSA_P256_SHA256_ASN1_SIGNING).expect("a key"),
            ),
            Scheme::P384 => Secret::Ec(
                EcdsaKeyPair::generate(&signature::ECDSA_P384_SHA384_ASN1_SIGNING).expect("a key"),
            ),
        };
        Self { scheme, secret }
    }

    /// An RSA key of 4096 bits, as authorities have them.
    pub(crate) fn long() -> Self {
        static KEY: OnceLock<RsaKeyPair> = OnceLock::new();
        let pair = KEY.get_or_init(|| RsaKeyPair::generate(KeySize::Rsa4096).expect("an rsa key"));
        Self {
            scheme: Scheme::Pkcs1(Hash::Sha256),
            secret: Secret::Rsa(pair),
        }
    }

    pub(crate) fn hash(&self) -> Hash {
        match self.scheme {
            Scheme::Pkcs1(hash) | Scheme::Pss(hash) => hash,
            Scheme::P256 => Hash::Sha256,
            Scheme::P384 => Hash::Sha384,
        }
    }

    pub(crate) fn bits(&self) -> Vec<u8> {
        match &self.secret {
            Secret::Rsa(pair) => pair.public_key().as_ref().to_vec(),
            Secret::Ec(pair) => pair.public_key().as_ref().to_vec(),
        }
    }

    pub(crate) fn info(&self) -> Vec<u8> {
        let algorithm = match self.scheme {
            Scheme::Pkcs1(_) | Scheme::Pss(_) => {
                sequence(&[&name("1.2.840.113549.1.1.1"), &[der::NULL, 0]])
            }
            Scheme::P256 => sequence(&[&name("1.2.840.10045.2.1"), &name("1.2.840.10045.3.1.7")]),
            Scheme::P384 => sequence(&[&name("1.2.840.10045.2.1"), &name("1.3.132.0.34")]),
        };
        sequence(&[&algorithm, &bits(&self.bits())])
    }

    /// The same key, for PSS only and with this hash and salt.
    pub(crate) fn info_for_pss(&self, hash: Hash, salt: u64) -> Vec<u8> {
        sequence(&[&pss_algorithm(hash, salt), &bits(&self.bits())])
    }

    /// The AlgorithmIdentifier beside a signature.
    pub(crate) fn algorithm(&self) -> Vec<u8> {
        match self.scheme {
            Scheme::Pkcs1(hash) => {
                let last = match hash {
                    Hash::Sha256 => 11,
                    Hash::Sha384 => 12,
                    Hash::Sha512 => 13,
                };
                sequence(&[
                    &name(&format!("1.2.840.113549.1.1.{last}")),
                    &[der::NULL, 0],
                ])
            }
            Scheme::Pss(hash) => pss_algorithm(hash, hash.of(b"").len() as u64),
            Scheme::P256 => sequence(&[&name("1.2.840.10045.4.3.2")]),
            Scheme::P384 => sequence(&[&name("1.2.840.10045.4.3.3")]),
        }
    }

    pub(crate) fn sign(&self, message: &[u8]) -> Vec<u8> {
        let random = SystemRandom::new();
        match &self.secret {
            Secret::Rsa(pair) => {
                let encoding: &'static dyn signature::RsaEncoding = match self.scheme {
                    Scheme::Pkcs1(Hash::Sha256) => &signature::RSA_PKCS1_SHA256,
                    Scheme::Pkcs1(Hash::Sha384) => &signature::RSA_PKCS1_SHA384,
                    Scheme::Pkcs1(Hash::Sha512) => &signature::RSA_PKCS1_SHA512,
                    Scheme::Pss(Hash::Sha256) => &signature::RSA_PSS_SHA256,
                    Scheme::Pss(Hash::Sha384) => &signature::RSA_PSS_SHA384,
                    _ => &signature::RSA_PSS_SHA512,
                };
                let mut out = vec![0; pair.public_modulus_len()];
                pair.sign(encoding, &random, message, &mut out)
                    .expect("signs");
                out
            }
            Secret::Ec(pair) => pair
                .sign(&random, message)
                .expect("signs")
                .as_ref()
                .to_vec(),
        }
    }
}

pub(crate) fn pss_algorithm(hash: Hash, salt: u64) -> Vec<u8> {
    let mask = sequence(&[&name("1.2.840.113549.1.1.8"), &hash.identifier()]);
    let parameters = sequence(&[
        &tlv(0xa0, &hash.identifier()),
        &tlv(0xa1, &mask),
        &tlv(0xa2, &number(salt)),
    ]);
    sequence(&[&name("1.2.840.113549.1.1.10"), &parameters])
}

pub(crate) type Extension = (&'static str, bool, Vec<u8>);

fn extensions(list: &[Extension]) -> Vec<u8> {
    let written: Vec<u8> = list
        .iter()
        .flat_map(|(dotted, critical, value)| {
            let flag = tlv(der::BOOLEAN, &[0xff]);
            sequence(&[
                &name(dotted),
                if *critical { &flag } else { &[] },
                &octets(value),
            ])
        })
        .collect();
    sequence(&[&written])
}

pub(crate) fn usage(flags: u8) -> Extension {
    let unused = flags.trailing_zeros() as u8;
    ("2.5.29.15", true, tlv(der::BITS, &[unused, flags]))
}

pub(crate) const SIGNS: u8 = 0b1100_0000;
pub(crate) const ISSUES: u8 = 0b0000_0110;

pub(crate) fn authority(limit: Option<u64>) -> Extension {
    let limit = limit.map(number).unwrap_or_default();
    let value = sequence(&[&tlv(der::BOOLEAN, &[0xff]), &limit]);
    ("2.5.29.19", true, value)
}

pub(crate) fn purpose(critical: bool, dotted: &[&str]) -> Extension {
    let purposes: Vec<u8> = dotted.iter().flat_map(|purpose| name(purpose)).collect();
    ("2.5.29.37", critical, sequence(&[&purposes]))
}

pub(crate) const STAMPING: &str = "1.3.6.1.5.5.7.3.8";
pub(crate) const ANSWERING: &str = "1.3.6.1.5.5.7.3.9";

/// The statement that the certificate is qualified, for this kind of use.
pub(crate) fn qualified(kind: &str) -> Extension {
    let complies = sequence(&[&name("0.4.0.1862.1.1")]);
    let kind = sequence(&[&name("0.4.0.1862.1.6"), &sequence(&[&name(kind)])]);
    ("1.3.6.1.5.5.7.1.3", false, sequence(&[&complies, &kind]))
}

pub(crate) const FOR_SIGNATURES: &str = "0.4.0.1862.1.6.1";
pub(crate) const FOR_SEALS: &str = "0.4.0.1862.1.6.2";

fn address(text: &str) -> Vec<u8> {
    tlv(0x86, text.as_bytes())
}

pub(crate) fn asks_ocsp() -> Extension {
    let access = sequence(&[&name("1.3.6.1.5.5.7.48.1"), &address("http://ocsp.test/")]);
    ("1.3.6.1.5.5.7.1.1", false, sequence(&[&access]))
}

/// The list of one issuer: "root", "issuer" or "stamps".
pub(crate) fn asks_crl(whose: &str) -> Extension {
    let point = tlv(
        0xa0,
        &tlv(0xa0, &address(&format!("http://crl.test/{whose}"))),
    );
    ("2.5.29.31", false, sequence(&[&sequence(&[&point])]))
}

/// A name with a common name, and a serial number when it is a person's.
pub(crate) fn subject(common: &str, id: Option<&str>) -> Vec<u8> {
    let part = |dotted, tag, text: &str| {
        tlv(
            der::SET,
            &sequence(&[&name(dotted), &tlv(tag, text.as_bytes())]),
        )
    };
    let id = id.map(|id| part("2.5.4.5", 0x13, id)).unwrap_or_default();
    sequence(&[&part("2.5.4.3", 0x0c, common), &id])
}

/// A key with its certificate.
pub(crate) struct Holder {
    pub(crate) key: Key,
    pub(crate) subject: Vec<u8>,
    pub(crate) serial: u64,
    pub(crate) der: Vec<u8>,
}

pub(crate) struct Draft {
    pub(crate) subject: Vec<u8>,
    pub(crate) serial: u64,
    pub(crate) from: i64,
    pub(crate) to: i64,
    pub(crate) extensions: Vec<Extension>,
    /// Another algorithm written beside the signature.
    pub(crate) algorithm: Option<Vec<u8>>,
    /// Another key written into the certificate.
    pub(crate) info: Option<Vec<u8>>,
    /// The key it is for, when it is not a new one.
    pub(crate) key: Option<Key>,
}

impl Draft {
    pub(crate) fn new(common: &str, serial: u64, extensions: Vec<Extension>) -> Self {
        Self {
            subject: subject(common, None),
            serial,
            from: NOW - YEAR,
            to: NOW + 2 * YEAR,
            extensions,
            algorithm: None,
            info: None,
            key: None,
        }
    }

    /// Sign with the issuer's key, or with its own when there is none.
    pub(crate) fn mint(self, scheme: Scheme, issuer: Option<&Holder>) -> Holder {
        let key = self.key.unwrap_or_else(|| Key::new(scheme));
        let signing = issuer.map_or(&key, |issuer| &issuer.key);
        let algorithm = self.algorithm.unwrap_or_else(|| signing.algorithm());
        let signed = sequence(&[
            &tlv(0xa0, &number(2)),
            &number(self.serial),
            &algorithm,
            issuer.map_or(&self.subject, |issuer| &issuer.subject),
            &sequence(&[&time(self.from), &time(self.to)]),
            &self.subject,
            &self.info.unwrap_or_else(|| key.info()),
            &tlv(0xa3, &extensions(&self.extensions)),
        ]);
        let der = sequence(&[&signed, &algorithm, &bits(&signing.sign(&signed))]);
        Holder {
            key,
            subject: self.subject,
            serial: self.serial,
            der,
        }
    }
}

/// What an OCSP answer says.
pub(crate) struct Said {
    /// Nothing for good, a time and a reason for revoked.
    pub(crate) revoked: Option<(i64, Option<u8>)>,
    pub(crate) from: i64,
    pub(crate) until: Option<i64>,
    pub(crate) produced: i64,
    pub(crate) nonce: Option<Vec<u8>>,
    /// Extensions beside the answer about this certificate.
    pub(crate) beside: Vec<Extension>,
}

/// The moment the key was no longer its holder's.
pub(crate) fn invalid_since(at: i64) -> Extension {
    ("2.5.29.24", false, long_time(at))
}

/// An extension nobody knows, that has to be understood.
pub(crate) fn strange() -> Extension {
    ("1.2.3.4.5", true, number(1))
}

impl Said {
    pub(crate) fn good(at: i64) -> Self {
        Self {
            revoked: None,
            from: at,
            until: Some(at + DAY),
            produced: at,
            nonce: None,
            beside: Vec::new(),
        }
    }
}

/// An OCSP answer about `serial`, signed by `responder`.
pub(crate) fn ocsp(said: &Said, serial: u64, issuer: &Holder, responder: &Holder) -> Vec<u8> {
    ocsp_beside(said, &[serial], issuer, responder, &responder.der)
}

/// The same about many numbers, with these certificates beside it.
pub(crate) fn ocsp_beside(
    said: &Said,
    serials: &[u64],
    issuer: &Holder,
    responder: &Holder,
    beside_it: &[u8],
) -> Vec<u8> {
    let id = |serial: u64| {
        sequence(&[
            &sequence(&[&tlv(der::OID, SHA1), &[der::NULL, 0]]),
            &octets(&sha1_name(&issuer.subject)),
            &octets(&sha1_name(&issuer.key.bits())),
            &number(serial),
        ])
    };
    let status = match said.revoked {
        None => vec![0x80, 0],
        Some((at, reason)) => {
            let reason = reason
                .map(|reason| tlv(0xa0, &tlv(der::ENUMERATED, &[reason])))
                .unwrap_or_default();
            tlv(0xa1, &[long_time(at), reason].concat())
        }
    };
    let until = said
        .until
        .map(|until| tlv(0xa0, &long_time(until)))
        .unwrap_or_default();
    let beside = if said.beside.is_empty() {
        Vec::new()
    } else {
        tlv(0xa1, &extensions(&said.beside))
    };
    let singles: Vec<u8> = serials
        .iter()
        .flat_map(|serial| {
            sequence(&[
                &id(*serial),
                &status,
                &long_time(said.from),
                &until,
                &beside,
            ])
        })
        .collect();
    let nonce = said
        .nonce
        .as_ref()
        .map(|nonce| {
            let value = octets(&octets(nonce));
            let extension = sequence(&[&name("1.3.6.1.5.5.7.48.1.2"), &value]);
            tlv(0xa1, &sequence(&[&extension]))
        })
        .unwrap_or_default();
    let signed = sequence(&[
        &tlv(0xa2, &octets(&sha1_name(&responder.key.bits()))),
        &long_time(said.produced),
        &sequence(&[&singles]),
        &nonce,
    ]);
    let basic = sequence(&[
        &signed,
        &responder.key.algorithm(),
        &bits(&responder.key.sign(&signed)),
        &tlv(0xa0, &sequence(&[beside_it])),
    ]);
    let body = sequence(&[&name("1.3.6.1.5.5.7.48.1.1"), &octets(&basic)]);
    sequence(&[&tlv(der::ENUMERATED, &[0]), &tlv(0xa0, &body)])
}

/// A CRL of `issuer` with these numbers on it.
pub(crate) fn crl(
    issuer: &Holder,
    revoked: &[(u64, i64, u8)],
    from: i64,
    until: i64,
    more: &[Extension],
) -> Vec<u8> {
    let revoked: Vec<Entry> = revoked
        .iter()
        .map(|(serial, at, reason)| (*serial, *at, vec![because(*reason)]))
        .collect();
    crl_of(issuer, &revoked, from, until, more)
}

pub(crate) fn because(reason: u8) -> Extension {
    ("2.5.29.21", false, tlv(der::ENUMERATED, &[reason]))
}

/// A number on a list, the time it got there and what is said beside it.
pub(crate) type Entry = (u64, i64, Vec<Extension>);

pub(crate) fn crl_of(
    issuer: &Holder,
    revoked: &[Entry],
    from: i64,
    until: i64,
    more: &[Extension],
) -> Vec<u8> {
    let entries: Vec<u8> = revoked
        .iter()
        .flat_map(|(serial, at, beside)| {
            let beside = if beside.is_empty() {
                Vec::new()
            } else {
                extensions(beside)
            };
            sequence(&[&number(*serial), &time(*at), &beside])
        })
        .collect();
    let entries = if entries.is_empty() {
        Vec::new()
    } else {
        sequence(&[&entries])
    };
    let mut list = vec![("2.5.29.20", false, number(7))];
    list.extend_from_slice(more);
    let signed = sequence(&[
        &number(1),
        &issuer.key.algorithm(),
        &issuer.subject,
        &time(from),
        &time(until),
        &entries,
        &tlv(0xa0, &extensions(&list)),
    ]);
    sequence(&[
        &signed,
        &issuer.key.algorithm(),
        &bits(&issuer.key.sign(&signed)),
    ])
}

/// How a signature is written. `Default` is the right way.
#[derive(Default, Clone)]
pub(crate) struct Style {
    /// Leave out the certificate's digest, or name it the older way.
    pub(crate) unnamed: bool,
    pub(crate) named_by_sha1: bool,
    /// Put another certificate's digest there.
    pub(crate) names: Option<Vec<u8>>,
    /// Write SHA-1 as the digest algorithm.
    pub(crate) sha1: bool,
    /// Write the outer layers with open lengths.
    pub(crate) open: bool,
    /// Put this beside the signature instead of the key's own algorithm.
    pub(crate) algorithm: Option<Vec<u8>>,
    /// A second copy of the signer.
    pub(crate) twice: bool,
}

const DATA: &str = "1.2.840.113549.1.7.1";
const STATEMENT: &str = "1.2.840.113549.1.9.16.1.4";

/// A CMS signature over `message`, which is inside when it is a statement.
pub(crate) fn cms(
    holder: &Holder,
    beside: &[&[u8]],
    message: &[u8],
    is_statement: bool,
    style: &Style,
    stamp: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
) -> Vec<u8> {
    let hash = holder.key.hash();
    let kind = name(if is_statement { STATEMENT } else { DATA });
    let attribute = |dotted: &str, value: &[u8]| sequence(&[&name(dotted), &tlv(der::SET, value)]);
    let mut attributes = vec![
        attribute("1.2.840.113549.1.9.3", &kind),
        attribute("1.2.840.113549.1.9.4", &octets(&hash.of(message))),
    ];
    let named = style.names.as_ref().unwrap_or(&holder.der);
    if style.named_by_sha1 {
        let id = sequence(&[&sequence(&[&sequence(&[&octets(&sha1_name(named))])])]);
        attributes.push(attribute("1.2.840.113549.1.9.16.2.12", &id));
    } else if !style.unnamed {
        let algorithm = match hash {
            Hash::Sha256 => Vec::new(),
            hash => hash.identifier(),
        };
        let id = sequence(&[&sequence(&[&sequence(&[
            &algorithm,
            &octets(&hash.of(named)),
        ])])]);
        attributes.push(attribute("1.2.840.113549.1.9.16.2.47", &id));
    }
    attributes.sort();
    let attributes = attributes.concat();
    let value = holder.key.sign(&tlv(der::SET, &attributes));
    let unsigned = stamp(&value)
        .map(|token| tlv(0xa1, &attribute("1.2.840.113549.1.9.16.2.14", &token)))
        .unwrap_or_default();
    let digest = if style.sha1 {
        sequence(&[&tlv(der::OID, SHA1)])
    } else {
        hash.identifier()
    };
    let issuer = crate::certificate::Certificate::read(&holder.der)
        .expect("a certificate")
        .issuer;
    let info = sequence(&[
        &number(1),
        &sequence(&[&issuer, &number(holder.serial)]),
        &digest,
        &tlv(0xa0, &attributes),
        &style
            .algorithm
            .clone()
            .unwrap_or_else(|| holder.key.algorithm()),
        &octets(&value),
        &unsigned,
    ]);
    let layer = |tag: u8, body: &[u8]| {
        if style.open {
            [&[tag, 0x80], body, &[0, 0]].concat()
        } else {
            tlv(tag, body)
        }
    };
    let held = if is_statement {
        layer(0xa0, &octets(message))
    } else {
        Vec::new()
    };
    let infos = if style.twice {
        [&info[..], &info].concat()
    } else {
        info
    };
    let mut certificates = holder.der.clone();
    beside.iter().for_each(|other| certificates.extend(*other));
    let data = [
        number(if is_statement { 3 } else { 1 }),
        tlv(der::SET, &digest),
        layer(der::SEQUENCE, &[kind, held].concat()),
        layer(0xa0, &certificates),
        tlv(der::SET, &infos),
    ]
    .concat();
    let explicit = layer(0xa0, &layer(der::SEQUENCE, &data));
    layer(
        der::SEQUENCE,
        &[name("1.2.840.113549.1.7.2"), explicit].concat(),
    )
}

impl<'a> der::Reader<'a> {
    /// Every value that is left, for the stand-ins.
    pub(crate) fn all_any(mut self) -> Vec<der::Item<'a>> {
        let mut items = Vec::new();
        while !self.done() {
            items.push(self.any().expect("a value"));
        }
        items
    }
}

pub(crate) fn person(common: &str, id: &str, serial: u64) -> Draft {
    let mut draft = Draft::new(
        common,
        serial,
        vec![
            usage(SIGNS),
            qualified(FOR_SIGNATURES),
            asks_ocsp(),
            asks_crl("issuer"),
        ],
    );
    draft.subject = subject(common, Some(id));
    draft
}

pub(crate) fn stamper(root: &Holder, serial: u64, to: i64) -> Holder {
    Draft {
        to,
        ..Draft::new(
            "Test stamps",
            serial,
            vec![
                usage(SIGNS),
                purpose(true, &[STAMPING]),
                asks_ocsp(),
                asks_crl("stamps"),
            ],
        )
    }
    .mint(Scheme::P256, Some(root))
}
