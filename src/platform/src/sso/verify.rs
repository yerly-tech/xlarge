use chrono::{DateTime, Utc};
use jsonwebtoken::jwk::{AlgorithmParameters, EllipticCurve, Jwk, KeyAlgorithm, PublicKeyUse};
use jsonwebtoken::{Algorithm, DecodingKey, Validation};

use crate::egress::Egress;

use super::keys;
use super::provider::Row;
use super::sign_in::{Audience, Claims};
use super::*;

/// The algorithm a key signs with, taken from the key: RS256 for an RSA key,
/// ES256 for one on P-256, and nothing else. A key that names an algorithm
/// must name that one; a key for encryption signs nothing.
pub(super) fn algorithm_of(jwk: &Jwk) -> Option<Algorithm> {
    if matches!(
        jwk.common.public_key_use,
        Some(PublicKeyUse::Encryption | PublicKeyUse::Other(_))
    ) {
        return None;
    }
    let by_kind = match &jwk.algorithm {
        AlgorithmParameters::RSA(_) => Algorithm::RS256,
        AlgorithmParameters::EllipticCurve(ec) if ec.curve == EllipticCurve::P256 => {
            Algorithm::ES256
        }
        _ => return None,
    };
    match (jwk.common.key_algorithm, by_kind) {
        (None, by_kind) => Some(by_kind),
        (Some(KeyAlgorithm::RS256), Algorithm::RS256) => Some(Algorithm::RS256),
        (Some(KeyAlgorithm::ES256), Algorithm::ES256) => Some(Algorithm::ES256),
        _ => None,
    }
}

/// The ID token, checked; its claims, or which check refused it.
pub(super) async fn checked(
    egress: &Egress,
    row: &Row,
    token: &str,
    nonce: &str,
    now: DateTime<Utc>,
) -> std::result::Result<Claims, Refused> {
    // `alg: none`, or any algorithm this library does not know, is no header
    // at all here.
    let header = jsonwebtoken::decode_header(token).map_err(|_| refused("header"))?;
    if !matches!(header.alg, Algorithm::RS256 | Algorithm::ES256) {
        return Err(refused("algorithm"));
    }
    let kid = header.kid.ok_or_else(|| refused("no_key_id"))?;
    let jwk = keys::find(egress, &row.jwks_uri, &kid, now).await?;
    let algorithm = algorithm_of(&jwk).ok_or_else(|| refused("key_kind"))?;
    // The key decides the algorithm; a token that says another is refused,
    // whatever it says.
    if header.alg != algorithm {
        return Err(refused("algorithm"));
    }
    let key = DecodingKey::from_jwk(&jwk).map_err(|_| refused("key_kind"))?;
    // The signature here; every claim below, by hand against this server's
    // clock, so each refusal says which check it was.
    let mut validation = Validation::new(algorithm);
    validation.validate_exp = false;
    validation.validate_nbf = false;
    validation.validate_aud = false;
    validation.required_spec_claims.clear();
    let claims = jsonwebtoken::decode::<Claims>(token, &key, &validation)
        .map_err(|err| match err.kind() {
            jsonwebtoken::errors::ErrorKind::InvalidSignature => refused("signature"),
            jsonwebtoken::errors::ErrorKind::InvalidAlgorithm => refused("algorithm"),
            _ => refused("claims"),
        })?
        .claims;
    if claims.iss != row.issuer {
        return Err(refused("issuer"));
    }
    let audience_holds = match &claims.aud {
        Audience::One(one) => one == &row.client_id,
        // Several audiences: this client among them, and the token issued to
        // it (OpenID Connect Core 3.1.3.7).
        Audience::Many(many) => {
            many.iter().any(|aud| aud == &row.client_id)
                && (many.len() == 1 || claims.azp.as_deref() == Some(row.client_id.as_str()))
        }
    };
    if !audience_holds {
        return Err(refused("audience"));
    }
    if claims
        .azp
        .as_deref()
        .is_some_and(|azp| azp != row.client_id)
    {
        return Err(refused("audience"));
    }
    let seconds = now.timestamp();
    if claims.exp + LEEWAY_SECONDS <= seconds {
        return Err(refused("expired"));
    }
    if claims.iat - LEEWAY_SECONDS > seconds {
        return Err(refused("issued_later"));
    }
    if claims.nonce.as_deref() != Some(nonce) {
        return Err(refused("nonce"));
    }
    if claims.sub.is_empty() || claims.sub.len() > 255 {
        return Err(refused("subject"));
    }
    Ok(claims)
}
