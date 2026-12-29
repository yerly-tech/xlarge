//! Real WebAuthn vectors for one fixed test key: what a browser answers when a
//! passkey is added, and when somebody signs in with it.

use std::collections::BTreeMap;

use base64::Engine as _;
use p256::ecdsa::{Signature, SigningKey, signature::Signer as _};
use serde_cbor_2::Value;
use sha2::{Digest, Sha256};
use webauthn_rs::prelude::{PublicKeyCredential, RegisterPublicKeyCredential};
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::identity::Opened;
use xlarge_platform::passkey::{
    self, AuthenticationStart, CanonicalOrigin, PasskeyMetadata, RegistrationStart,
};

pub(crate) const ORIGIN: &str = "https://acme.example.com";

pub(crate) fn origin() -> CanonicalOrigin {
    CanonicalOrigin::parse(ORIGIN).expect("the test origin is valid")
}

pub(crate) fn registration_vector(
    start: &RegistrationStart,
    credential_id: &[u8],
    client_origin: &str,
    authenticator_rp_id: &str,
) -> RegisterPublicKeyCredential {
    // The fixed P-256 generator point is a valid public key; no private key is
    // needed for a `none` attestation. COSE: EC2, ES256, P-256, x and y.
    let x = hex::decode("6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296")
        .expect("fixed x coordinate");
    let y = hex::decode("4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5")
        .expect("fixed y coordinate");
    let mut cose = BTreeMap::new();
    cose.insert(Value::Integer(1), Value::Integer(2));
    cose.insert(Value::Integer(3), Value::Integer(-7));
    cose.insert(Value::Integer(-1), Value::Integer(1));
    cose.insert(Value::Integer(-2), Value::Bytes(x));
    cose.insert(Value::Integer(-3), Value::Bytes(y));

    let mut auth_data = Sha256::digest(authenticator_rp_id.as_bytes()).to_vec();
    auth_data.push(0x45); // user presence, user verification and attested data
    auth_data.extend_from_slice(&0_u32.to_be_bytes());
    auth_data.extend_from_slice(&[0; 16]);
    auth_data.extend_from_slice(
        &u16::try_from(credential_id.len())
            .expect("test credential id fits")
            .to_be_bytes(),
    );
    auth_data.extend_from_slice(credential_id);
    auth_data.extend_from_slice(&serde_cbor_2::to_vec(&Value::Map(cose)).expect("COSE key"));

    let mut attestation = BTreeMap::new();
    attestation.insert(Value::Text("fmt".into()), Value::Text("none".into()));
    attestation.insert(Value::Text("attStmt".into()), Value::Map(BTreeMap::new()));
    attestation.insert(Value::Text("authData".into()), Value::Bytes(auth_data));
    let client_data = serde_json::to_vec(&serde_json::json!({
        "type": "webauthn.create",
        "challenge": base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(&start.options.public_key.challenge),
        "origin": client_origin,
        "crossOrigin": false,
    }))
    .expect("client data");
    let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(credential_id);
    serde_json::from_value(serde_json::json!({
        "id": id,
        "rawId": id,
        "response": {
            "attestationObject": base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(serde_cbor_2::to_vec(&Value::Map(attestation)).expect("attestation")),
            "clientDataJSON": base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(client_data),
            "transports": null,
        },
        "type": "public-key",
        "clientExtensionResults": {},
    }))
    .expect("a real registration response")
}

fn signing_key() -> SigningKey {
    let mut bytes = [0_u8; 32];
    bytes[31] = 1;
    SigningKey::from_bytes(&bytes.into()).expect("the fixed test key is valid")
}

pub(crate) fn authentication_vector(
    start: &AuthenticationStart,
    credential_id: &[u8],
    client_origin: &str,
    authenticator_rp_id: &str,
    counter: u32,
    user_verified: bool,
) -> PublicKeyCredential {
    let mut auth_data = Sha256::digest(authenticator_rp_id.as_bytes()).to_vec();
    auth_data.push(if user_verified { 0x05 } else { 0x01 });
    auth_data.extend_from_slice(&counter.to_be_bytes());
    let client_data = serde_json::to_vec(&serde_json::json!({
        "type": "webauthn.get",
        "challenge": base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(&start.options.public_key.challenge),
        "origin": client_origin,
        "crossOrigin": false,
    }))
    .expect("client data");
    let mut signed = auth_data.clone();
    signed.extend_from_slice(&Sha256::digest(&client_data));
    let signature: Signature = signing_key().sign(&signed);
    let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(credential_id);
    serde_json::from_value(serde_json::json!({
        "id": id,
        "rawId": id,
        "response": {
            "authenticatorData": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(auth_data),
            "clientDataJSON": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(client_data),
            "signature": base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(signature.to_der().as_bytes()),
            "userHandle": null,
        },
        "type": "public-key",
        "clientExtensionResults": {},
    }))
    .expect("a real authentication response")
}

pub(crate) async fn register_one(handle: &Handle, session: &str) -> Result<RegistrationStart> {
    passkey::start_registration(handle, session, &origin(), "MacBook").await
}

pub(crate) async fn register_finished(
    handle: &Handle,
    session: &str,
    credential_id: &[u8],
) -> Result<PasskeyMetadata> {
    let start = register_one(handle, session).await?;
    let response = registration_vector(&start, credential_id, ORIGIN, "acme.example.com");
    passkey::finish_registration(handle, session, &start.ceremony, &response, &origin()).await
}

pub(crate) fn opened_token(opened: Opened) -> String {
    match opened {
        Opened::Session(grant) => grant.token,
        Opened::Waiting(_) => panic!("a verified passkey must not wait for another factor"),
    }
}

pub(crate) async fn authenticate_with(
    handle: &Handle,
    credential: &[u8],
    counter: u32,
) -> Result<String> {
    let start = passkey::start_authentication(handle, &origin()).await?;
    let response = authentication_vector(
        &start,
        credential,
        ORIGIN,
        "acme.example.com",
        counter,
        true,
    );
    let opened =
        passkey::finish_authentication(handle, &start.ceremony, &response, &origin()).await?;
    Ok(opened_token(opened))
}
