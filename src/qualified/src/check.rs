//! The four checks against a certificate (spec 159).

use sha2::{Digest, Sha256};
use x509_parser::oid_registry::Oid;
use x509_parser::prelude::*;

use crate::messages;
use crate::signers::{DocumentKind, SignerList};

/// The qcStatements extension (RFC 3739 / ETSI EN 319 412-5).
const QC_STATEMENTS: &[u64] = &[1, 3, 6, 1, 5, 5, 7, 1, 3];
/// id-etsi-qcs-QcCompliance (0.4.0.1862.1.1), DER of the OBJECT IDENTIFIER.
const QC_COMPLIANCE: &[u8] = &[0x06, 0x06, 0x04, 0x00, 0x8e, 0x46, 0x01, 0x01];
/// Subject serialNumber (2.5.4.5), the field that carries the national id
/// in these fixtures. Fixed here until a provider's test certificate is
/// obtained (spec 159).
const SERIAL_NUMBER: &[u64] = &[2, 5, 4, 5];

/// Roots we treat as on BTK's list: SHA-256 of each root certificate.
#[derive(Debug, Clone, Default)]
pub struct Roots {
    fingerprints: Vec<[u8; 32]>,
}

impl Roots {
    /// Treat these root certificates as on the list.
    pub fn treating(ders: &[&[u8]]) -> Self {
        Self {
            fingerprints: ders.iter().copied().map(fingerprint).collect(),
        }
    }

    fn contains(&self, der: &[u8]) -> bool {
        let found = fingerprint(der);
        self.fingerprints.iter().any(|want| want == &found)
    }
}

fn fingerprint(der: &[u8]) -> [u8; 32] {
    Sha256::digest(der).into()
}

/// What a revocation source answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revoked {
    /// The certificate is not revoked.
    Good,
    /// The certificate is revoked.
    Revoked,
}

/// OCSP first, then the CRL. `None` means that source did not answer.
pub trait Revocation {
    /// Ask the OCSP responder.
    fn ocsp(&self, cert_der: &[u8]) -> Option<Revoked>;
    /// Ask the CRL.
    fn crl(&self, cert_der: &[u8]) -> Option<Revoked>;
    /// The OCSP response to embed when [`ocsp`](Self::ocsp) answered.
    fn ocsp_bytes(&self, _cert_der: &[u8]) -> Option<Vec<u8>> {
        None
    }
    /// The CRL to embed when [`crl`](Self::crl) answered.
    fn crl_bytes(&self, _cert_der: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

/// A certificate that passed the four checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    /// The national id the certificate carried.
    pub national_id: String,
}

/// Why a certificate was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    key: &'static str,
}

impl Refusal {
    pub(crate) fn new(key: &'static str) -> Self {
        Self { key }
    }

    /// The dictionary key.
    pub fn key(&self) -> &'static str {
        self.key
    }

    /// The plain sentence in `language` (`tr`, `en`, `de`).
    pub fn sentence(&self, language: &str) -> &'static str {
        messages::sentence(self.key, language)
    }
}

/// Run the four checks. `chain` is the issuer certificates, root last.
pub fn check(
    cert_der: &[u8],
    chain: &[&[u8]],
    roots: &Roots,
    signers: &SignerList,
    kind: DocumentKind,
    at: i64,
    revocation: &dyn Revocation,
) -> Result<Accepted, Refusal> {
    let leaf = parse(cert_der).ok_or_else(|| Refusal::new(messages::NOT_ON_THE_LIST))?;
    if !chains_to_list(&leaf, chain, roots) {
        return Err(Refusal::new(messages::NOT_ON_THE_LIST));
    }
    if !is_qualified(&leaf) {
        return Err(Refusal::new(messages::NOT_QUALIFIED));
    }
    let at = ASN1Time::from_timestamp(at).map_err(|_| Refusal::new(messages::OUTSIDE_DATES))?;
    if !leaf.validity().is_valid_at(at) {
        return Err(Refusal::new(messages::OUTSIDE_DATES));
    }
    match revocation_status(cert_der, revocation) {
        Ok(()) => {}
        Err(key) => return Err(Refusal::new(key)),
    }
    let national_id = national_id(&leaf).ok_or_else(|| Refusal::new(messages::NOT_SIGNER))?;
    if !signers.names(&national_id, kind) {
        return Err(Refusal::new(messages::NOT_SIGNER));
    }
    Ok(Accepted { national_id })
}

fn parse(der: &[u8]) -> Option<X509Certificate<'_>> {
    match X509Certificate::from_der(der) {
        Ok(([], cert)) => Some(cert),
        _ => None,
    }
}

fn chains_to_list(leaf: &X509Certificate<'_>, chain: &[&[u8]], roots: &Roots) -> bool {
    let Some(root_der) = chain.iter().copied().find(|der| roots.contains(der)) else {
        return false;
    };
    let Some(root) = parse(root_der) else {
        return false;
    };
    leaf.verify_signature(Some(root.public_key())).is_ok()
}

fn is_qualified(cert: &X509Certificate<'_>) -> bool {
    let Ok(oid) = Oid::from(QC_STATEMENTS) else {
        return false;
    };
    cert.iter_extensions().any(|ext| {
        ext.oid == oid
            && ext
                .value
                .windows(QC_COMPLIANCE.len())
                .any(|window| window == QC_COMPLIANCE)
    })
}

pub(crate) fn national_id(cert: &X509Certificate<'_>) -> Option<String> {
    let oid = Oid::from(SERIAL_NUMBER).ok()?;
    cert.subject()
        .iter_by_oid(&oid)
        .next()
        .and_then(|attr| attr.as_str().ok())
        .map(|written| person_number(written).to_string())
}

/// A person's number as the laboratory writes it.
///
/// ETSI EN 319 412-1, 5.1.3, puts what kind of number it is and whose country
/// in front: PNO for a personal number, IDC for an identity card, then TR. The
/// eleven digits of a Turkish number are the same with and without that.
/// Another country's number keeps its front, because the same digits may be
/// somebody else there.
pub(crate) fn person_number(written: &str) -> &str {
    let digits = ["PNOTR-", "IDCTR-"]
        .iter()
        .find_map(|front| written.strip_prefix(front));
    digits
        .filter(|digits| digits.len() == 11 && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .unwrap_or(written)
}

fn revocation_status(cert_der: &[u8], revocation: &dyn Revocation) -> Result<(), &'static str> {
    match revocation.ocsp(cert_der) {
        Some(Revoked::Good) => Ok(()),
        Some(Revoked::Revoked) => Err(messages::REVOKED),
        None => match revocation.crl(cert_der) {
            Some(Revoked::Good) => Ok(()),
            Some(Revoked::Revoked) => Err(messages::REVOKED),
            None => Err(messages::REVOCATION_UNKNOWN),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signers::Signer;
    use rcgen::{
        BasicConstraints, CertificateParams, CertifiedIssuer, CustomExtension, DnType, IsCa,
        KeyPair, KeyUsagePurpose,
    };

    const NAMED: &str = "10000000146";
    const OTHER: &str = "10000000147";
    const QC_STATEMENTS_DER: &[u8] = &[
        0x30, 0x0a, 0x30, 0x08, 0x06, 0x06, 0x04, 0x00, 0x8e, 0x46, 0x01, 0x01,
    ];

    struct Kit {
        roots: Roots,
        signers: SignerList,
        root: Vec<u8>,
        good: Vec<u8>,
        wrong_person: Vec<u8>,
        not_qualified: Vec<u8>,
        other_root_leaf: Vec<u8>,
        now: i64,
    }

    struct Ocsp {
        answer: Option<Revoked>,
        crl: Option<Revoked>,
    }

    impl Revocation for Ocsp {
        fn ocsp(&self, _cert_der: &[u8]) -> Option<Revoked> {
            self.answer
        }
        fn crl(&self, _cert_der: &[u8]) -> Option<Revoked> {
            self.crl
        }
    }

    fn leaf_params(national_id: &str, qualified: bool) -> CertificateParams {
        let mut params = CertificateParams::default();
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(DnType::CommonName, "fixture signer");
        params
            .distinguished_name
            .push(DnType::CustomDnType(SERIAL_NUMBER.to_vec()), national_id);
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        if qualified {
            params
                .custom_extensions
                .push(CustomExtension::from_oid_content(
                    QC_STATEMENTS,
                    QC_STATEMENTS_DER.to_vec(),
                ));
        }
        params
    }

    fn ca_params(common: &str) -> CertificateParams {
        let mut params = CertificateParams::default();
        params.distinguished_name = rcgen::DistinguishedName::new();
        params.distinguished_name.push(DnType::CommonName, common);
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        params
    }

    fn kit() -> Kit {
        let root_key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a root key");
        let issuer =
            CertifiedIssuer::self_signed(ca_params("fixture BTK root"), root_key).expect("a root");
        let root = issuer.der().to_vec();
        let sign = |national_id: &str, qualified: bool| {
            let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a leaf key");
            leaf_params(national_id, qualified)
                .signed_by(&key, &issuer)
                .expect("a leaf")
                .der()
                .to_vec()
        };
        let other_key =
            KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("another root key");
        let other =
            CertifiedIssuer::self_signed(ca_params("other root"), other_key).expect("another root");
        let other_leaf_key =
            KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("another leaf key");
        let other_root_leaf = leaf_params(NAMED, true)
            .signed_by(&other_leaf_key, &other)
            .expect("a foreign leaf")
            .der()
            .to_vec();
        Kit {
            roots: Roots::treating(&[&root]),
            signers: SignerList::new(vec![Signer {
                person: "Ada".into(),
                national_id: NAMED.into(),
                kind: DocumentKind::Report,
            }]),
            good: sign(NAMED, true),
            wrong_person: sign(OTHER, true),
            not_qualified: sign(NAMED, false),
            other_root_leaf,
            root,
            now: 1_700_000_000,
        }
    }

    fn good_revocation() -> Ocsp {
        Ocsp {
            answer: Some(Revoked::Good),
            crl: None,
        }
    }

    #[test]
    fn a_good_certificate_is_accepted() {
        let kit = kit();
        let accepted = check(
            &kit.good,
            &[&kit.root],
            &kit.roots,
            &kit.signers,
            DocumentKind::Report,
            kit.now,
            &good_revocation(),
        )
        .expect("accepted");
        assert_eq!(accepted.national_id, NAMED);
    }

    #[test]
    fn a_revoked_certificate_is_refused() {
        let kit = kit();
        let revocation = Ocsp {
            answer: Some(Revoked::Revoked),
            crl: None,
        };
        let refusal = check(
            &kit.good,
            &[&kit.root],
            &kit.roots,
            &kit.signers,
            DocumentKind::Report,
            kit.now,
            &revocation,
        )
        .expect_err("revoked");
        assert_eq!(refusal.key(), messages::REVOKED);
        // turkish-on-purpose: spec 159 names the Turkish refusal; the test measures it.
        assert_eq!(
            refusal.sentence("tr"),
            "Bu sertifika iptal edilmiş. İmza alınmadı."
        );
        assert_eq!(
            refusal.sentence("en"),
            "This certificate has been revoked. The signature was not taken."
        );
        assert_eq!(
            refusal.sentence("de"),
            "Dieses Zertifikat wurde widerrufen. Die Signatur wurde nicht angenommen."
        );
    }

    #[test]
    fn missing_ocsp_falls_back_to_the_crl() {
        let kit = kit();
        let revocation = Ocsp {
            answer: None,
            crl: Some(Revoked::Good),
        };
        check(
            &kit.good,
            &[&kit.root],
            &kit.roots,
            &kit.signers,
            DocumentKind::Report,
            kit.now,
            &revocation,
        )
        .expect("the CRL answered");
    }

    #[test]
    fn neither_revocation_source_is_refused() {
        let kit = kit();
        let revocation = Ocsp {
            answer: None,
            crl: None,
        };
        let refusal = check(
            &kit.good,
            &[&kit.root],
            &kit.roots,
            &kit.signers,
            DocumentKind::Report,
            kit.now,
            &revocation,
        )
        .expect_err("unknown");
        assert_eq!(refusal.key(), messages::REVOCATION_UNKNOWN);
        // turkish-on-purpose: spec 159 names the Turkish refusal; the test measures it.
        assert_eq!(
            refusal.sentence("tr"),
            "İptal durumu kontrol edilemedi. İmza alınmadı."
        );
        assert_eq!(
            refusal.sentence("en"),
            "Revocation could not be checked. The signature was not taken."
        );
        assert_eq!(
            refusal.sentence("de"),
            "Der Widerruf konnte nicht geprüft werden. Die Signatur wurde nicht angenommen."
        );
    }

    #[test]
    fn a_wrong_person_is_refused() {
        let kit = kit();
        let refusal = check(
            &kit.wrong_person,
            &[&kit.root],
            &kit.roots,
            &kit.signers,
            DocumentKind::Report,
            kit.now,
            &good_revocation(),
        )
        .expect_err("wrong person");
        assert_eq!(refusal.key(), messages::NOT_SIGNER);
        // turkish-on-purpose: spec 159 names the Turkish refusal; the test measures it.
        assert_eq!(
            refusal.sentence("tr"),
            "Bu kişi bu belge için imzacı değil. İmza alınmadı."
        );
        assert_eq!(
            refusal.sentence("en"),
            "This person is not a signer for this document. The signature was not taken."
        );
        assert_eq!(
            refusal.sentence("de"),
            "Diese Person ist für dieses Dokument kein Unterzeichner. Die Signatur wurde nicht angenommen."
        );
    }

    #[test]
    fn a_chain_that_does_not_end_on_the_list_is_refused() {
        let kit = kit();
        let refusal = check(
            &kit.other_root_leaf,
            &[&kit.root],
            &kit.roots,
            &kit.signers,
            DocumentKind::Report,
            kit.now,
            &good_revocation(),
        )
        .expect_err("foreign root");
        assert_eq!(refusal.key(), messages::NOT_ON_THE_LIST);
        // turkish-on-purpose: spec 159 names the Turkish refusal; the test measures it.
        assert_eq!(
            refusal.sentence("tr"),
            "Bu sertifika yetkili bir kökene bağlanmıyor. İmza alınmadı."
        );
        assert_eq!(
            refusal.sentence("en"),
            "This certificate does not chain to an authorised root. The signature was not taken."
        );
        assert_eq!(
            refusal.sentence("de"),
            "Dieses Zertifikat endet nicht bei einer zugelassenen Wurzel. Die Signatur wurde nicht angenommen."
        );
    }

    #[test]
    fn a_certificate_that_is_not_qualified_is_refused() {
        let kit = kit();
        let refusal = check(
            &kit.not_qualified,
            &[&kit.root],
            &kit.roots,
            &kit.signers,
            DocumentKind::Report,
            kit.now,
            &good_revocation(),
        )
        .expect_err("not qualified");
        assert_eq!(refusal.key(), messages::NOT_QUALIFIED);
        // turkish-on-purpose: spec 159 names the Turkish refusal; the test measures it.
        assert_eq!(
            refusal.sentence("tr"),
            "Bu sertifika nitelikli elektronik sertifika değil. İmza alınmadı."
        );
        assert_eq!(
            refusal.sentence("en"),
            "This certificate is not a qualified electronic certificate. The signature was not taken."
        );
        assert_eq!(
            refusal.sentence("de"),
            "Dieses Zertifikat ist kein qualifiziertes elektronisches Zertifikat. Die Signatur wurde nicht angenommen."
        );
    }
}
