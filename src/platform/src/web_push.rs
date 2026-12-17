//! Web Push (spec 178, B47): a browser subscribes, and a notice for that person
//! is sent once. The body is RFC 8291 `aes128gcm`. The request is signed with
//! VAPID (RFC 8292), ES256 on P-256. WebRTC is not this: nothing in the spec
//! describes a call.
//!
//! The signing key is sealed (`push_secret`). A browser's auth secret is
//! sealed (`push_auth`). The endpoint and the browser's public key are the
//! subscription (`push_subscription`), and the signing public key is
//! `push_vapid`. Nothing of the private key is stored in the clear.

use aes_gcm::KeyInit;
use base64::Engine;
use p256::ecdsa::signature::Signer;
use p256::elliptic_curve::sec1::ToSec1Point;
use sha2::Sha256;

use crate::db::Handle;
use crate::egress::Answer;
use crate::error::{AppError, Result};
use crate::notify::Notification;

const RECORD: u32 = 4096;
const PUBLIC_LEN: usize = 65;
const AUTH_LEN: usize = 16;
const TTL: &str = "86400";

/// A browser's subscription keys, so a test can stand in for one and open
/// what was sent.
pub struct Device {
    secret: p256::SecretKey,
    /// Uncompressed P-256 public key, base64url, no padding.
    pub p256dh: String,
    /// Auth secret, base64url, no padding.
    pub auth: String,
    auth_bytes: [u8; AUTH_LEN],
}

impl Device {
    /// A fresh browser key pair and auth secret.
    pub fn generate() -> Self {
        let secret = random_secret();
        let mut auth_bytes = [0u8; AUTH_LEN];
        fill(&mut auth_bytes);
        Self {
            p256dh: b64(&public_of(&secret)),
            auth: b64(&auth_bytes),
            auth_bytes,
            secret,
        }
    }

    /// What this device would be shown, from a push body.
    pub fn open(&self, body: &[u8]) -> Result<Vec<u8>> {
        decrypt(body, &self.secret, &self.auth_bytes)
    }
}

/// The workspace's signing public key, creating it when this is the first ask.
pub async fn prepare(handle: &Handle) -> Result<serde_json::Value> {
    if let Some(public) = public_key(handle).await? {
        return Ok(serde_json::json!({ "publicKey": public }));
    }
    let secret = random_secret();
    let public = b64(&public_of(&secret));
    let key = sealing()?;
    let sealed = key.seal(secret.to_bytes().as_slice())?;
    handle
        .guarded(
            "UPSERT type::record('push_secret', 'the') SET
                 sealed = $sealed, key_id = $key_id, set_at = time::now();
             UPSERT type::record('push_vapid', 'the') SET
                 public = $public, set_at = time::now();",
        )
        .bind("sealed", sealed)
        .bind("key_id", key.id().to_string())
        .bind("public", public.clone())
        .run()
        .await?;
    Ok(serde_json::json!({ "publicKey": public }))
}

/// Remember this person's browser. The auth secret is sealed. An endpoint
/// that already belongs to somebody else is refused.
pub async fn subscribe(
    handle: &Handle,
    user: &str,
    endpoint: &str,
    p256dh: &str,
    auth: &str,
) -> Result<serde_json::Value> {
    let endpoint = endpoint_of(endpoint)?;
    let public = decode_key(p256dh, PUBLIC_LEN, "p256dh")?;
    if public.first() != Some(&0x04) {
        return Err(AppError::new("notify.push_bad_key").on_field("p256dh"));
    }
    p256::PublicKey::from_sec1_bytes(&public)
        .map_err(|_| AppError::new("notify.push_bad_key").on_field("p256dh"))?;
    let auth_bytes = decode_key(auth, AUTH_LEN, "auth")?;
    if public_key(handle).await?.is_none() {
        return Err(AppError::new("notify.push_no_key"));
    }
    let key = sealing()?;
    let sealed = key.seal(&auth_bytes)?;
    let p256dh = b64(&public);
    let taken = others(handle, user, &endpoint).await?;
    if taken {
        return Err(AppError::new("notify.push_taken").on_field("endpoint"));
    }
    handle
        .guarded(
            "DELETE push_subscription WHERE endpoint = $endpoint;
             DELETE push_auth WHERE endpoint = $endpoint;
             CREATE push_subscription SET
                 user = type::record('app_user', $user),
                 endpoint = $endpoint, p256dh = $p256dh, set_at = time::now();
             CREATE push_auth SET
                 endpoint = $endpoint, sealed = $sealed, key_id = $key_id, set_at = time::now();",
        )
        .bind("endpoint", endpoint.clone())
        .bind("user", user.to_string())
        .bind("p256dh", p256dh)
        .bind("sealed", sealed)
        .bind("key_id", key.id().to_string())
        .run()
        .await?;
    Ok(serde_json::json!({ "endpoint": endpoint, "subscribed": true }))
}

/// Stop telling this browser. Only the person who subscribed may.
pub async fn unsubscribe(handle: &Handle, user: &str, endpoint: &str) -> Result<serde_json::Value> {
    let endpoint = endpoint_of(endpoint)?;
    // The endpoint is unique, so deleting this person's row leaves the auth
    // secret only when somebody else still holds that endpoint.
    handle
        .guarded(
            "DELETE push_subscription
                 WHERE endpoint = $endpoint AND user = type::record('app_user', $user);
             DELETE push_auth WHERE endpoint = $endpoint
                 AND endpoint NOT IN (SELECT VALUE endpoint FROM push_subscription);",
        )
        .bind("endpoint", endpoint.clone())
        .bind("user", user.to_string())
        .run()
        .await?;
    Ok(serde_json::json!({ "endpoint": endpoint, "subscribed": false }))
}

/// Send `notice` once to each of this person's browsers. No subscription
/// means no call. A push service that answers 410 has forgotten the browser,
/// and so do we. Any other answer, including a failure to connect, is the
/// one attempt.
pub async fn deliver(handle: &Handle, notice: &Notification) -> Result<()> {
    let Some(user) = notice.user.as_deref() else {
        return Ok(());
    };
    let rows = subscriptions(handle, user).await?;
    if rows.is_empty() {
        return Ok(());
    }
    if !open_account(handle, user).await? {
        return Ok(());
    }
    // Only now: a process with no subscription must not take the egress.
    let egress = crate::egress::current();
    let signing = signing_key(handle).await?;
    let plaintext = plaintext(notice)?;
    for row in rows {
        let endpoint = match row.get("endpoint").and_then(|v| v.as_str()) {
            Some(endpoint) => endpoint.to_string(),
            None => continue,
        };
        let Some(body) = body_for(handle, &row, &plaintext).await? else {
            continue;
        };
        let headers = push_headers(&signing, &endpoint)?;
        if let Ok(Answer { status: 410, .. }) = egress.call("POST", &endpoint, headers, body).await
        {
            forget(handle, &endpoint).await?;
        }
    }
    Ok(())
}

/// The bell's actions for a person's own device.
pub fn definitions() -> Vec<crate::registry::ActionDef> {
    use crate::registry::{ActionDef, ActionKind};
    vec![
        ActionDef {
            name: "notify.prepare_push",
            permission: "notify.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Prepare Web Push for this workspace and return the signing public key",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { prepare(ctx.handle()).await }),
        },
        ActionDef {
            name: "notify.subscribe",
            permission: "notify.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Tell this person's browser when a notice is raised for them",
            personal: &["endpoint", "p256dh", "auth"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Asked = crate::wire::read(input)?;
                    subscribe(
                        ctx.handle(),
                        &ctx.principal().user,
                        &asked.endpoint,
                        &asked.p256dh,
                        &asked.auth,
                    )
                    .await
                })
            },
        },
        ActionDef {
            name: "notify.unsubscribe",
            permission: "notify.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Stop telling this person's browser",
            personal: &["endpoint"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: EndpointOnly = crate::wire::read(input)?;
                    unsubscribe(ctx.handle(), &ctx.principal().user, &asked.endpoint).await
                })
            },
        },
    ]
}

#[derive(serde::Deserialize)]
struct Asked {
    endpoint: String,
    p256dh: String,
    auth: String,
}

#[derive(serde::Deserialize)]
struct EndpointOnly {
    endpoint: String,
}

fn plaintext(notice: &Notification) -> Result<Vec<u8>> {
    let pairs = string_params(notice.params.as_ref());
    let borrowed: Vec<(&str, &str)> = pairs
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let payload = serde_json::json!({
        "title": one_line("shell.push.title"),
        "body": crate::i18n::in_every_language(&notice.code, &borrowed),
        "screen": notice.link,
    });
    let bytes = serde_json::to_vec(&payload).unwrap_or_default();
    if bytes.is_empty() || bytes.len() > 4000 {
        return Err(AppError::new("notify.push_too_long"));
    }
    Ok(bytes)
}

fn string_params(value: Option<&serde_json::Value>) -> Vec<(String, String)> {
    let Some(serde_json::Value::Object(map)) = value else {
        return Vec::new();
    };
    map.iter()
        .filter_map(|(key, value)| match value {
            serde_json::Value::String(text) => Some((key.clone(), text.clone())),
            serde_json::Value::Number(number) => Some((key.clone(), number.to_string())),
            serde_json::Value::Bool(flag) => Some((key.clone(), flag.to_string())),
            _ => None,
        })
        .collect()
}

fn one_line(code: &str) -> String {
    ["tr", "en", "de"]
        .into_iter()
        .map(|language| crate::i18n::say(language, code, &[]))
        .collect::<Vec<_>>()
        .join(" · ")
}

async fn body_for(
    handle: &Handle,
    row: &serde_json::Value,
    plaintext: &[u8],
) -> Result<Option<Vec<u8>>> {
    let Some(p256dh) = row.get("p256dh").and_then(|value| value.as_str()) else {
        return Ok(None);
    };
    let Some(endpoint) = row.get("endpoint").and_then(|value| value.as_str()) else {
        return Ok(None);
    };
    let Some(auth) = auth_of(handle, endpoint).await? else {
        return Ok(None);
    };
    // A fresh key seals the body to the browser (RFC 8291). The VAPID key
    // signs the request and is not this key.
    let eph = random_secret();
    let as_public = public_of(&eph);
    encrypt(
        plaintext,
        &decode_key(p256dh, PUBLIC_LEN, "p256dh")?,
        &auth,
        &eph,
        &as_public,
    )
    .map(Some)
}

fn encrypt(
    plaintext: &[u8],
    ua_public: &[u8],
    auth: &[u8],
    eph: &p256::SecretKey,
    as_public: &[u8],
) -> Result<Vec<u8>> {
    let mut salt = [0u8; 16];
    fill(&mut salt);
    let (cek, nonce) = content_key(eph, ua_public, auth, &salt, ua_public, as_public)?;
    let mut padded = plaintext.to_vec();
    padded.push(0x02);
    let sealed = aes_seal(&cek, &nonce, &padded)?;
    if u32::try_from(sealed.len()).unwrap_or(u32::MAX) > RECORD {
        return Err(AppError::new("notify.push_too_long"));
    }
    let mut body = Vec::with_capacity(16 + 4 + 1 + as_public.len() + sealed.len());
    body.extend_from_slice(&salt);
    body.extend_from_slice(&RECORD.to_be_bytes());
    body.push(u8::try_from(as_public.len()).unwrap_or(0));
    body.extend_from_slice(as_public);
    body.extend_from_slice(&sealed);
    Ok(body)
}

fn decrypt(body: &[u8], ua_secret: &p256::SecretKey, auth: &[u8]) -> Result<Vec<u8>> {
    if body.len() < 16 + 4 + 1 {
        return Err(AppError::new("notify.push_bad_key"));
    }
    let salt: [u8; 16] = body[..16].try_into().unwrap_or([0; 16]);
    let idlen = usize::from(body[20]);
    let header = 21;
    if body.len() < header + idlen {
        return Err(AppError::new("notify.push_bad_key"));
    }
    let as_public = &body[header..header + idlen];
    let ua_public = public_of(ua_secret);
    let (cek, nonce) = content_key(ua_secret, as_public, auth, &salt, &ua_public, as_public)?;
    let opened = aes_open(&cek, &nonce, &body[header + idlen..])?;
    unpad(&opened)
}

fn content_key(
    secret: &p256::SecretKey,
    peer_public: &[u8],
    auth: &[u8],
    salt: &[u8],
    ua_public: &[u8],
    as_public: &[u8],
) -> Result<([u8; 16], [u8; 12])> {
    let peer = p256::PublicKey::from_sec1_bytes(peer_public)
        .map_err(|_| AppError::new("notify.push_bad_key"))?;
    let shared = p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), peer.as_affine());
    let mut info = b"WebPush: info\0".to_vec();
    info.extend_from_slice(ua_public);
    info.extend_from_slice(as_public);
    let prk_key = hkdf::Hkdf::<Sha256>::new(Some(auth), shared.raw_secret_bytes());
    let ikm = expand::<32>(&prk_key, &info)?;
    let prk = hkdf::Hkdf::<Sha256>::new(Some(salt), &ikm);
    let cek = expand::<16>(&prk, b"Content-Encoding: aes128gcm\0")?;
    let nonce = expand::<12>(&prk, b"Content-Encoding: nonce\0")?;
    Ok((cek, nonce))
}

fn expand<const N: usize>(hk: &hkdf::Hkdf<Sha256>, info: &[u8]) -> Result<[u8; N]> {
    let mut out = [0u8; N];
    hk.expand(info, &mut out)
        .map_err(|_| AppError::new("notify.push_bad_key"))?;
    Ok(out)
}

fn aes_seal(cek: &[u8; 16], nonce: &[u8; 12], padded: &[u8]) -> Result<Vec<u8>> {
    use aes_gcm::aead::Aead;
    let cipher = aes_gcm::Aes128Gcm::new_from_slice(cek)
        .map_err(|_| AppError::new("notify.push_bad_key"))?;
    let nonce = aes_gcm::aead::Nonce::<aes_gcm::Aes128Gcm>::from(*nonce);
    cipher
        .encrypt(&nonce, padded)
        .map_err(|_| AppError::new("notify.push_bad_key"))
}

fn aes_open(cek: &[u8; 16], nonce: &[u8; 12], sealed: &[u8]) -> Result<Vec<u8>> {
    use aes_gcm::aead::Aead;
    let cipher = aes_gcm::Aes128Gcm::new_from_slice(cek)
        .map_err(|_| AppError::new("notify.push_bad_key"))?;
    let nonce = aes_gcm::aead::Nonce::<aes_gcm::Aes128Gcm>::from(*nonce);
    cipher
        .decrypt(&nonce, sealed)
        .map_err(|_| AppError::new("notify.push_bad_key"))
}

fn unpad(plain: &[u8]) -> Result<Vec<u8>> {
    let mut end = plain.len();
    while end > 0 && plain[end - 1] == 0 {
        end -= 1;
    }
    if end == 0 || plain[end - 1] != 0x02 {
        return Err(AppError::new("notify.push_bad_key"));
    }
    Ok(plain[..end - 1].to_vec())
}

fn push_headers(
    signing: &p256::ecdsa::SigningKey,
    endpoint: &str,
) -> Result<Vec<(String, String)>> {
    let origin = origin_of(endpoint)?;
    let exp = chrono::Utc::now().timestamp() + 12 * 60 * 60;
    let token = jwt(signing, &origin, exp);
    let secret = p256::SecretKey::from_slice(signing.to_bytes().as_slice())
        .map_err(|_| AppError::new("notify.push_no_key"))?;
    let public = b64(&public_of(&secret));
    Ok(vec![
        (
            "authorization".into(),
            format!("vapid t={token}, k={public}"),
        ),
        ("content-encoding".into(), "aes128gcm".into()),
        ("content-type".into(), "application/octet-stream".into()),
        ("ttl".into(), TTL.into()),
    ])
}

fn jwt(signing: &p256::ecdsa::SigningKey, origin: &str, exp: i64) -> String {
    let header = b64(br#"{"typ":"JWT","alg":"ES256"}"#);
    let payload = b64(format!(r#"{{"aud":"{origin}","exp":{exp}}}"#).as_bytes());
    let input = format!("{header}.{payload}");
    let signature: p256::ecdsa::Signature = signing.sign(input.as_bytes());
    format!("{input}.{}", b64(signature.to_bytes().as_slice()))
}

async fn signing_key(handle: &Handle) -> Result<p256::ecdsa::SigningKey> {
    let sealed = secret_row(handle).await?;
    let key = sealing()?;
    let bytes = key.open(&sealed)?;
    p256::ecdsa::SigningKey::from_slice(&bytes).map_err(|_| AppError::new("notify.push_no_key"))
}

async fn secret_row(handle: &Handle) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT sealed FROM push_secret ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .and_then(|row| {
            row.get("sealed")
                .and_then(|value| value.as_str())
                .map(str::to_string)
        })
        .ok_or_else(|| AppError::new("notify.push_no_key"))
}

async fn public_key(handle: &Handle) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT public FROM push_vapid ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().and_then(|row| {
        row.get("public")
            .and_then(|value| value.as_str())
            .map(str::to_string)
    }))
}

/// Whether this account may still be told: a closed one may not, and its
/// subscription is kept so opening it again resumes its browser.
async fn open_account(handle: &Handle, user: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE state FROM type::record('app_user', $user)")
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let states: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(states
        .first()
        .is_some_and(|state| !matches!(state.as_str(), "disabled" | "deleted")))
}

async fn subscriptions(handle: &Handle, user: &str) -> Result<Vec<serde_json::Value>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT endpoint, p256dh FROM push_subscription
             WHERE user = type::record('app_user', $user)",
        )
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn auth_of(handle: &Handle, endpoint: &str) -> Result<Option<Vec<u8>>> {
    let mut response = handle
        .conn()
        .query("SELECT sealed FROM push_auth WHERE endpoint = $endpoint LIMIT 1")
        .bind(("endpoint", endpoint.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let Some(sealed) = rows.into_iter().next().and_then(|row| {
        row.get("sealed")
            .and_then(|value| value.as_str())
            .map(str::to_string)
    }) else {
        return Ok(None);
    };
    Ok(Some(sealing()?.open(&sealed)?))
}

async fn others(handle: &Handle, user: &str, endpoint: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "SELECT * FROM push_subscription
             WHERE endpoint = $endpoint AND user != type::record('app_user', $user) LIMIT 1",
        )
        .bind(("endpoint", endpoint.to_string()))
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

async fn forget(handle: &Handle, endpoint: &str) -> Result<()> {
    handle
        .guarded(
            "DELETE push_subscription WHERE endpoint = $endpoint;
             DELETE push_auth WHERE endpoint = $endpoint;",
        )
        .bind("endpoint", endpoint.to_string())
        .run()
        .await?;
    Ok(())
}

fn endpoint_of(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2000 {
        return Err(AppError::new("notify.push_bad_endpoint").on_field("endpoint"));
    }
    crate::egress::check_https(trimmed)
        .map_err(|_| AppError::new("notify.push_bad_endpoint").on_field("endpoint"))?;
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| AppError::new("notify.push_bad_endpoint").on_field("endpoint"))?;
    Ok(parsed.to_string())
}

fn origin_of(endpoint: &str) -> Result<String> {
    let parsed = reqwest::Url::parse(endpoint)
        .map_err(|_| AppError::new("notify.push_bad_endpoint").on_field("endpoint"))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| AppError::new("notify.push_bad_endpoint").on_field("endpoint"))?;
    Ok(format!("{}://{host}", parsed.scheme()))
}

fn decode_key(raw: &str, len: usize, field: &str) -> Result<Vec<u8>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 200 {
        return Err(AppError::new("notify.push_bad_key").on_field(field));
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(trimmed)
        .map_err(|_| AppError::new("notify.push_bad_key").on_field(field))?;
    if bytes.len() != len {
        return Err(AppError::new("notify.push_bad_key").on_field(field));
    }
    Ok(bytes)
}

fn public_of(secret: &p256::SecretKey) -> Vec<u8> {
    secret.public_key().to_sec1_point(false).as_bytes().to_vec()
}

fn random_secret() -> p256::SecretKey {
    for _ in 0..8 {
        let mut bytes = [0u8; 32];
        fill(&mut bytes);
        if let Ok(secret) = p256::SecretKey::from_slice(&bytes) {
            return secret;
        }
    }
    // Eight draws all landing outside the curve order does not happen. A
    // fixed scalar in range keeps the type total if it ever did.
    p256::SecretKey::from_slice(&[1u8; 32]).expect("a scalar of one is on the curve")
}

fn sealing() -> Result<&'static crate::second_step::Key> {
    crate::second_step::key().ok_or_else(|| AppError::new("notify.push_no_key"))
}

fn fill(bytes: &mut [u8]) {
    getrandom::fill(bytes).expect("the operating system has a random source");
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::signature::Verifier;

    #[test]
    fn a_stored_secret_keeps_its_public_key() {
        let secret = p256::SecretKey::from_slice(&[1u8; 32]).expect("stored secret");
        assert_eq!(
            b64(&public_of(&secret)),
            "BG_wO5SSQc4drdQ1GeaWDgqFtBppoFwygQOqK84VlMoWPE91OlW_AdxT9sCwx-7ni0DG_30lqW4igrmJzvccFEo"
        );
    }

    #[test]
    fn a_notice_round_trips_and_a_changed_byte_does_not() {
        let device = Device::generate();
        let eph = random_secret();
        let as_public = public_of(&eph);
        let ua_public = decode_key(&device.p256dh, PUBLIC_LEN, "p256dh").expect("public");
        let body =
            encrypt(b"hello", &ua_public, &device.auth_bytes, &eph, &as_public).expect("seal");
        assert_eq!(body[20], 65);
        assert_eq!(&body[21..21 + 65], as_public.as_slice());
        assert_eq!(device.open(&body).expect("open"), b"hello");
        let mut tampered = body.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(device.open(&tampered).is_err());
    }

    #[test]
    fn rfc8291_encryption_example_derives_its_key_and_opens() {
        // Source: RFC 8291 Section 5 and Appendix A, https://www.rfc-editor.org/rfc/rfc8291.txt
        let ua_private = "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94";
        let ua_public = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
        let as_private = "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw";
        let as_public = "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8";
        let auth = "BTBZMqHH6r4Tts7J_aSIgg";
        let salt = "DGv6ra1nlYgDCS1FRnbzlw";
        let body = "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN";
        let decode = |text: &str| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(text)
                .expect("RFC 8291 base64url")
        };
        let ua_secret = p256::SecretKey::from_slice(&decode(ua_private)).expect("UA private key");
        let as_secret = p256::SecretKey::from_slice(&decode(as_private)).expect("AS private key");
        let ua_public = decode(ua_public);
        let as_public = decode(as_public);
        let auth = decode(auth);
        let salt = decode(salt);
        assert_eq!(public_of(&ua_secret), ua_public);
        assert_eq!(public_of(&as_secret), as_public);
        let (cek, nonce) =
            content_key(&as_secret, &ua_public, &auth, &salt, &ua_public, &as_public)
                .expect("content key");
        assert_eq!(b64(&cek), "oIhVW04MRdy2XN9CiKLxTg");
        assert_eq!(b64(&nonce), "4h_95klXJ5E_qnoN");
        let body = decode(body);
        assert_eq!(body.len(), 144);
        let opened = decrypt(&body, &ua_secret, &auth).expect("decrypt RFC 8291 body");
        assert_eq!(opened, b"When I grow up, I want to be a watermelon");
    }

    #[test]
    fn a_vapid_token_verifies_for_the_push_origin() {
        let secret = random_secret();
        let signing =
            p256::ecdsa::SigningKey::from_slice(secret.to_bytes().as_slice()).expect("sign");
        let token = jwt(&signing, "https://push.example.com", 1_900_000_000);
        let mut parts = token.split('.');
        let header = parts.next().expect("header");
        let payload = parts.next().expect("payload");
        let signature = parts.next().expect("signature");
        assert!(parts.next().is_none());
        let signed = format!("{header}.{payload}");
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(signature)
            .expect("signature bytes");
        let signature = p256::ecdsa::Signature::from_slice(&bytes).expect("signature");
        let verifying = p256::ecdsa::VerifyingKey::from(&signing);
        verifying
            .verify(signed.as_bytes(), &signature)
            .expect("verifies");
        let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .expect("claims");
        let claims = String::from_utf8(claims).expect("text");
        assert!(claims.contains("https://push.example.com"), "{claims}");
        assert!(claims.contains("1900000000"), "{claims}");
    }
}
