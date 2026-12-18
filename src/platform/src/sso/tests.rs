use super::*;

#[test]
fn domains_are_written_loosely_and_kept_strictly() {
    assert_eq!(
        domains_of("Acme.com, @acme.co.uk;acme.com\nlab.acme.com").expect("domains"),
        vec!["acme.com", "acme.co.uk", "lab.acme.com"]
    );
    for wrong in [
        "acme",
        "-acme.com",
        "acme..com",
        "acme.com/x",
        "ac me.com,x",
    ] {
        assert!(domains_of(wrong).is_err(), "{wrong}");
    }
    assert_eq!(
        domains_of(" , ").expect_err("none").code,
        "identity.sso_no_domain"
    );
}

#[test]
fn the_key_decides_the_algorithm() {
    let rsa: Jwk = serde_json::from_value(serde_json::json!({
        "kty": "RSA", "kid": "r", "n": "sXch", "e": "AQAB"
    }))
    .expect("an RSA key");
    assert_eq!(algorithm_of(&rsa), Some(Algorithm::RS256));
    let p256: Jwk = serde_json::from_value(serde_json::json!({
        "kty": "EC", "kid": "e", "crv": "P-256", "x": "AA", "y": "AA"
    }))
    .expect("an EC key");
    assert_eq!(algorithm_of(&p256), Some(Algorithm::ES256));
    let named_otherwise: Jwk = serde_json::from_value(serde_json::json!({
        "kty": "RSA", "kid": "r", "alg": "RS512", "n": "sXch", "e": "AQAB"
    }))
    .expect("an RSA key naming RS512");
    assert_eq!(algorithm_of(&named_otherwise), None);
    let for_encryption: Jwk = serde_json::from_value(serde_json::json!({
        "kty": "RSA", "kid": "r", "use": "enc", "n": "sXch", "e": "AQAB"
    }))
    .expect("an RSA key for encryption");
    assert_eq!(algorithm_of(&for_encryption), None);
    let shared: Jwk = serde_json::from_value(serde_json::json!({
        "kty": "oct", "kid": "h", "k": "c2VjcmV0"
    }))
    .expect("a shared secret");
    assert_eq!(algorithm_of(&shared), None);
}
