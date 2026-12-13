---
status: draft
date: 2026-12-13
---

# 235 — Crypto agility

## What

Every stored signature, sealed secret, and long-lived hash in xlarge carries the algorithm and key identifier that produced it, so xlarge can adopt a new algorithm or retire a weakened one without losing or invalidating existing customer data. New long-lived document signatures move to hybrid Ed25519 + ML-DSA-65 (FIPS 204), long-lived root keys plan for hash-based SLH-DSA (FIPS 205), sealed secrets support key rotation and AEAD migration without deleting enrolled authenticators, password hashes upgrade transparently at sign-in, and one rule with a static test keeps new code compliant.

## Why

Standards change and primitives weaken — including recent doubts around 256-bit curves such as Ed25519 for records that must remain verifiable for years (laboratory reports, Certificates of Analysis, calibration certificates, e-signatures). Retrofitting algorithm and key metadata onto append-only customer tables after production data exists is expensive and risky; the first LIMS customer is expected at the end of December, so `esign` must land first.

This belongs in the core (`xlarge-platform`, `esign`, `harbor`) rather than a vertical because every vertical signs documents, seals secrets, authenticates users, and takes backups through these shared mechanisms.

## Audit of current storage and ordered plan

No general algorithm plug-in framework: each of the five sites below uses a small, explicit `match` over supported algorithms and formats. Work is ordered by cost to change once customers hold data.

### 1. Document signatures (`src/modules/esign`) — first, before production data

**Confirmed in code:** `signing_key` holds one hardcoded row `signing_key:the` (`src/modules/esign/src/signing.rs:20`), `generate()` refuses a second key (`esign.key_exists`), and `Ed25519KeyPair` is fixed in code. `src/modules/esign/schema.surql` asserts `algorithm = 'ed25519'`, `public_key <= 200` chars, `private_sealed <= 500` chars, `sig <= 200` chars, and 64-hex `digest`/`chain`. `signature` has no `signing_key`, `algorithm`, or `digest_algorithm` field; `verify()` always reads `signing_key:the`. Both tables forbid `UPDATE` and `DELETE`, which also blocks KEK re-sealing of `signing_key.private_sealed`.

**Change:**
- **Multiple keys over time:** Replace singleton `signing_key:the` with ULID-keyed `signing_key` rows carrying `algorithm`, `public_key` (sized for PQ keys), `created_at`, and `status` (`active` | `retired`, at most one `active` per workspace). Move `private_sealed` + `kek_id` into a mutable sibling `signing_key_secret` table (or permit KEK-only re-seal) so `signing_key` stays immutable while server KEK rotation still works.
- **Self-describing signatures:** Add `signing_key`, `algorithm`, and `digest_algorithm` to `signature` (absent on legacy rows means `signing_key:the`, `ed25519`, `sha256`), and lift length limits (`public_key`, `sig` sized for hybrid ML-DSA-65 and future SLH-DSA, e.g. up to 100 KB). `verify()` looks up the signature's own `signing_key`, never the current active key, and `/verify/signature/<id>` displays key id and algorithms.
- **Hybrid Ed25519 + ML-DSA-65 (FIPS 204) for new signatures:** Each new active key holds both an Ed25519 key pair and an ML-DSA-65 key pair (`algorithm = 'ed25519+ml-dsa-65'`), storing both public keys and both signatures in one canonical structure (ML-DSA-65 public key: 1,952 B; signature: 3,309 B; PKCS#8 seed sealed under the KEK). Both halves are verified; keeping two independent families means one scheme can be withdrawn without invalidating records signed under the hybrid key.
- **SLH-DSA (FIPS 205, hash-based) for long-lived root keys:** Reserved for offline/long-lived root keys (workspace anchor keys; release keys remain in spec 234). Schema limits and algorithm identifiers accommodate `slh-dsa-*` now without another table rewrite.
- **Re-sealing a stored signature when one scheme is withdrawn:** Because `signature` is append-only and forbids `UPDATE`/`DELETE`, re-sealing appends a `signature_reseal` row referencing the original `signature` id and signing the canonical tuple `(signature_id, digest, digest_algorithm, original_sig, original_chain, at)` under the workspace's active hybrid (or post-withdrawal) key, linked to a new `audit_entry` hash (and optional RFC 3161 timestamp where configured). On verification after a scheme is withdrawn, a signature holds if either (a) a non-withdrawn scheme on the original signature still verifies, or (b) a valid `signature_reseal` recorded before the withdrawal cutoff verifies under a currently trusted scheme.

### 2. Audit chain hash tag (`src/platform/src/audit.rs`) — tiny, before long chains

`audit_entry` hardcodes SHA-256 (`prev_hash`, `hash`) with no algorithm field. Add optional `hash_algorithm` (`NONE` means legacy `sha256`). New rows write `sha256` today; future rows can switch to another digest while `verify()` links across the boundary using each row's recorded algorithm.

### 3. Sealed secrets and authenticator re-sealing (`src/platform/src/second_step.rs` + 17 tables)

**Confirmed in code:** `second_step::Key::seal` returns bare base64 `nonce || ciphertext || tag` with hardcoded `AES_256_GCM` and `Aad::empty()`, carrying no algorithm tag. Only one key is loaded from one file (`Key::from_file`). `after_restore` runs `DELETE authenticator WHERE key_id != $key_id RETURN BEFORE` (`second_step.rs:642`). The same `second_step::Key` seals 17 tables: 13 in `src/platform/schema/tenant.surql` (`authenticator`, `authenticator_setup`, `agent_key`, `sso_secret`, `mail_secret`, `mail_oauth`, `ldap_secret`, `push_secret`, `push_auth`, `automation_secret`, `mail_box_secret`, `person_oauth`, `signing_certificate_secret`) and 4 in modules (`esign.signing_key`, `payment_secret`, `crm_whatsapp_secret`, `sms_secret`), plus short-lived SSO flow cookies (`src/platform/src/sso.rs:537`). `src/qualified/src/account.rs` also has a separate untagged `HostKey` with no `key_id`.

**Can authenticators be re-sealed instead of deleted?** Yes, whenever the old key is available:
- **Versioned seal envelope:** `Key::seal` writes `v1:aes-256-gcm:<base64>` (AAD bound to version + algorithm). `Key::open` treats unprefixed base64 as legacy `aes-256-gcm`. Because all 16 non-esign `sealed` columns have no upper length cap in schema, this adds AEAD agility (e.g. `CHACHA20_POLY1305` or `AES_256_GCM_SIV`, both already in `aws-lc-rs`) with zero schema migrations.
- **Key ring + re-seal:** Accept one active sealing key plus optional retired read-only keys (e.g. `XLARGE_SEALING_KEY_OLD_FILE` or multi-line key file). Add an operator command (`xlarge-server admin reseal`) that opens rows across all sealed tables where `key_id != active.id()` or the envelope is legacy and re-seals them under the active key and current AEAD. Keep `after_restore`'s deletion strictly as the fallback when a backup is restored onto a different server without the source key (or accept `--old-sealing-key` on restore to re-seal instead).
- Version `qualified::account::HostKey` the same way (or share `second_step::Key`).

### 4. Password and PIN re-hashing (`src/platform/src/identity.rs`, `src/modules/pos`)

**Confirmed in code:** `identity.rs` stores passwords as self-describing PHC strings via `Argon2::default()` (`argon2 0.6.0`), and `verify_password()` passes them only to `Argon2::default().verify_password(...)`. Neither `identity/sign_in.rs:185-190` nor `identity.rs:687-694` re-hashes when parameters or algorithms change. Cashier PINs in `src/modules/pos/src/counter/sessions.rs:251,310` also store PHC `$argon2` strings via SurrealDB `crypto::argon2` with no re-hash on match.

**Change:** Pin explicit current Argon2id parameters in `identity.rs`, dispatch verification by PHC algorithm id, and on a successful password check where the parsed PHC algorithm/version/parameters do not match current policy, compute a fresh hash and update `app_user.password_hash` inside the sign-in flow. Apply the same check on POS PIN match when PIN parameters change.

### 5. Backup secret envelope (`src/harbor/src/secrets.rs`)

**Confirmed in code:** `Envelope` stores `version: u8` (`1`), `kdf: "pbkdf2-hmac-sha256"`, `iterations: u32` (`100_000`), `salt`, `nonce`, and `ciphertext`, with hardcoded `AES_256_GCM` and AAD `xlarge/backup-secrets/v1`.

**Is `version` + `kdf` enough?** `version: u8` **is** enough to add a second format (`version: 2`) while keeping `version: 1` readable indefinitely by inspecting `version` before deserializing. `kdf` inside `version: 1` alone is **not** enough because v1 omits the cipher/AEAD name and requires PBKDF2-specific `iterations: u32`. Lowest urgency: no existing backup is lost; add `version: 2` (with explicit `cipher`, `kdf`, KDF-specific params, and AAD `xlarge/backup-secrets/v2`) when upgrading the KDF.

## Crates (measured on `Cargo.lock` and `target/doc/aws_lc_rs`)

| Algorithm | Crate | Measured status in this workspace |
|---|---|---|
| Ed25519, ML-DSA-65 (FIPS 204), ML-DSA-87 | `aws-lc-rs 1.19.0` | **Already built.** Exposes `Ed25519KeyPair`, `PqdsaKeyPair`, `ML_DSA_65_SIGNING`/`ML_DSA_65`, `ML_DSA_87_SIGNING`/`ML_DSA_87` (`to_pkcs8v1` / `from_pkcs8` already proven in `src/release/src/release_sign.rs`). Zero new dependencies. |
| AES-256-GCM, AES-256-GCM-SIV, ChaCha20-Poly1305, PBKDF2, HMAC | `aws-lc-rs 1.19.0` | **Already built.** All three AEADs verified in `target/doc/aws_lc_rs/aead/`. |
| TLS hybrid `X25519MLKEM768` | `rustls 0.23.48` + `aws-lc-rs 1.19.0` | **Already built and tested** (`prefer-post-quantum` in `src/platform/Cargo.toml:86`, asserted in `src/platform/src/egress.rs:578-585`). |
| Argon2id (PHC) | `argon2 0.6.0` | **Already built** in `xlarge-platform`. |
| SLH-DSA (FIPS 205) | `aws-lc-rs` (when added) | **Not in `aws-lc-rs 1.19.0`** (measured: zero `SLH_DSA` / `SPHINCS` exports in `target/doc/aws_lc_rs`). Prefer waiting for `aws-lc-rs` (matching `src/harbor/src/signature.rs:31-32`); only evaluate a Rust crate (`slh-dsa` or `fips205`) against `deny.toml` and RustSec if root-key SLH-DSA is required before `aws-lc-rs` ships it. |

## Rule for new code and enforcement

**Rule:** Every stored cryptographic value (signature, sealed secret, long-lived hash/digest, or key record) must identify its algorithm — and, where keyed, its key id — either in sibling schema columns or inside a versioned self-describing envelope (PHC, COSE, `v<n>:<alg>:` seal). No reader or verifier may assume a single fixed algorithm or a single singleton key.

**Where it is written:**
1. `docs/adr/0007-cross-cutting-rules.md` — add a **Cryptography** section stating the rule.
2. `docs/review-checklist.md` — add one checkbox under **The database**.
3. `docs/module-contract.md` — cite the rule for modules storing signatures or secrets.

**Automated check:** Add a static test in `src/platform/tests/crypto_agility.rs` (same pattern as `src/platform/tests/table_permissions.rs`, which runs on every `just test-fast` / commit hook):
1. Scans every `.surql` file for crypto-shaped fields (`sig`, `signature`, `sealed`, `private_sealed`, `public_key`, `digest`, `password_hash`, `pin_hash`, `prev_hash`, `hash` on append-only tables) and fails unless the table defines sibling `algorithm`/`key_id` (or `signing_key`) columns or appears in an explicit allow-list with a stated reason (self-describing PHC/COSE/versioned-seal formats, or ephemeral revocable lookup digests like `session.token_hash` and `login_code.code_hash`).
2. Scans `src/` Rust files for raw `aws_lc_rs::aead::UnboundKey::new` or `Ed25519KeyPair` outside the designated platform/esign/harbor/qualified wrappers so new code cannot silently introduce a second unversioned seal or fixed-algorithm signer.

## Not doing

- Release binary/manifest signatures (covered by spec 234: Ed25519 + ML-DSA-87 with standby keys).
- The cryptography inventory page (separate task).
- A generic runtime crypto plug-in or provider trait layer.
- Changing external wire standards whose algorithms are already self-describing (`passkey.credential` COSE JSON, `sso.rs` OIDC JWK/JWT, `qualified/` CMS/PAdES/RFC 3161) or ephemeral lookup digests (`session.token_hash`, `login_code.code_hash`).

## Questions

1. **Hybrid key shape in `esign`:** Store Ed25519 and ML-DSA-65 inside one logical `signing_key` row (e.g. `algorithm = 'ed25519+ml-dsa-65'`, JSON/structured public key and sealed seeds) or as two separate `signing_key` rows linked by a group id?
   *Suggested answer:* One logical `signing_key` row per generation with a JSON map keyed by scheme (`{"ed25519": "...", "ml-dsa-65": "..."}`) for public keys, sealed seeds, and signatures. Rotation stays a single operation, and adding a third scheme (`slh-dsa-*`) later needs no schema change.
2. **SLH-DSA crate timing:** Wait for `aws-lc-rs` to ship SLH-DSA (keeping one audited C/Rust crypto library, as spec 234 chose for releases), or bring in a Rust FIPS 205 crate (`slh-dsa` or `fips205`) now for long-lived workspace root keys?
   *Suggested answer:* Wait for `aws-lc-rs` while sizing `esign` columns and algorithm names for SLH-DSA today; only add a separate crate if a customer contract requires hash-based root keys before `aws-lc-rs` supports FIPS 205.
3. **KEK rotation for `signing_key.private_sealed`:** Move `private_sealed` + `kek_id` into a mutable sibling table `signing_key_secret` so `signing_key` remains strictly `UPDATE`/`DELETE`-forbidden, or relax `signing_key_is_not_rewritten` to allow updating only `private_sealed` and `key_id`?
   *Suggested answer:* Sibling `signing_key_secret` table. The public verification table `signing_key` stays 100% append-only and immutable, and `admin reseal` can rotate KEKs cleanly.
4. **Harbor backup `version: 2` KDF:** Use `argon2id` (already in the workspace via `argon2 0.6.0`) or stay inside `aws-lc-rs` with PBKDF2-HMAC-SHA256 at 600,000 iterations?
   *Suggested answer:* `argon2id` in `version: 2` alongside explicit `cipher: "aes-256-gcm"`, since `argon2 0.6.0` is already locked in the workspace and resists GPU/ASIC cracking on stolen backup files far better than PBKDF2.
5. **Publishing the README section:** Add the draft "Security and cryptography" section to `README.md` now (stating today's measured state and the planned hybrid e-signature move), or wait until Task 1 (`esign` hybrid signing) merges?
   *Suggested answer:* Publish it now with today's measured facts only, and update the single e-signature line in the same commit that lands Task 1.

## Acceptance

- [ ] `esign` supports multiple `signing_key` generations, signs new documents with hybrid `ed25519+ml-dsa-65` via `aws-lc-rs`, stores `signing_key`, `algorithm`, and `digest_algorithm` on every `signature`, verifies old `ed25519` signatures with their original key, and supports append-only `signature_reseal` when a scheme is withdrawn.
- [ ] `audit_entry` records `hash_algorithm` (`NONE` verified as `sha256`), and `audit::verify` validates a chain that transitions algorithms mid-chain.
- [ ] `second_step::Key` writes `v1:aes-256-gcm:<base64>`, opens legacy raw base64, supports a key ring of active + retired keys, and `xlarge-server admin reseal` re-seals `authenticator` and all other sealed tables without deleting enrolled authenticators when the old key is present; `after_restore` only deletes authenticators whose key is absent.
- [ ] `identity` re-hashes a user's password on sign-in when its PHC algorithm or parameters differ from current policy, with a test proving upgrade from weaker parameters.
- [ ] `harbor::secrets` reads both `version: 1` and `version: 2` envelopes (tested with a frozen v1 fixture).
- [ ] `docs/adr/0007-cross-cutting-rules.md`, `docs/review-checklist.md`, `docs/module-contract.md`, and `src/platform/tests/crypto_agility.rs` enforce the rule on every `just test-fast`.
- [ ] `README.md` (and `README.tr.md`) carries the "Security and cryptography" section matching the code at the time it lands.

## Tasks

- [ ] 1. `esign` multi-key, hybrid Ed25519 + ML-DSA-65 (`aws-lc-rs`), `signing_key_secret`, `signature_reseal`, public `/verify` updates, and `just schema-versions` bump.
- [ ] 2. Rule documentation (ADR 0007, `docs/review-checklist.md`, `docs/module-contract.md`) and `src/platform/tests/crypto_agility.rs` static check.
- [ ] 3. `audit_entry.hash_algorithm` optional column and mixed-algorithm chain verification test.
- [ ] 4. `second_step::Key` versioned envelope (`v1:aes-256-gcm:`), key ring, `admin reseal` across all sealed tables, `after_restore` fallback, and `qualified::account::HostKey` versioning.
- [ ] 5. `identity.rs` explicit Argon2id parameters, PHC algorithm dispatch, and transparent re-hash on sign-in (plus POS PIN re-hash).
- [ ] 6. `harbor/src/secrets.rs` `version: 2` envelope (`argon2id` + explicit `cipher`) with frozen v1 compatibility test.
- [ ] 7. Add the "Security and cryptography" section below to `README.md` and `README.tr.md`.

---

## Draft section for `README.md`

```markdown
## Security and cryptography

Yerly XL is built to run on your own server or ours without locking your data into yesterday's algorithms. Everything below is measured in the current tree; report vulnerabilities privately through [`SECURITY.md`](SECURITY.md).

- **Transport (TLS).** Outgoing server connections (webhooks, single sign-on, mail, LDAP and model providers) use `rustls` on `aws-lc-rs` with `prefer-post-quantum`, offering hybrid `X25519MLKEM768` first (verified in `src/platform/src/egress.rs`). In the Harbor self-host stack, incoming browser HTTPS is terminated by Caddy in front of the server.
- **Signed releases.** The `xlarge` installer checks every release artefact (`release.json`, `xlarge`, `xlarge.exe`) against two independent signatures — Ed25519 (Minisign `.sig`) and post-quantum ML-DSA-87 (FIPS 204 `.mldsa`, via `aws-lc-rs`) — and accepts a release only when both match keys compiled into the binary, with a standby key on each side (`src/harbor/src/signature.rs`). Until the first signed release is cut, those key slots stay empty and updates are refused.
- **Passwords and sign-in.** Account passwords are stored as self-describing Argon2id PHC hashes (`src/platform/src/identity.rs`), and session tokens, e-mailed login codes and reset tokens are stored only as SHA-256 digests. Passkeys store WebAuthn COSE credentials (`src/platform/src/passkey.rs`), and optional second-step authenticator apps use TOTP (RFC 6238) whose secrets are sealed at rest.
- **Secrets at rest and backups.** Stored credentials, authenticator secrets and workspace signing keys are sealed with AES-256-GCM using a server sealing key read from the secrets folder rather than the database (`src/platform/src/second_step.rs`). Harbor backup secret bundles are sealed with AES-256-GCM under a passphrase stretched with PBKDF2-HMAC-SHA256 in a versioned envelope (`src/harbor/src/secrets.rs`).
- **Audit chain and document signatures.** Every workspace lives in its own database, and every write through the server door appends to a SHA-256 hash-linked audit chain whose table refuses updates and deletes (`src/platform/src/audit.rs`). Document e-signatures currently sign document bytes with a per-workspace Ed25519 key (`aws-lc-rs`) anchored to the audit chain (`src/modules/esign/src/signing.rs`); qualified PDF signatures use PKCS#11 hardware tokens with PAdES/CMS and RFC 3161 timestamps (`src/qualified/`).
- **Moving to new algorithms.** Release verification already combines a classical and a post-quantum signature with standby keys and room for a hash-based scheme (SLH-DSA, FIPS 205) once `aws-lc-rs` ships it. Passwords (PHC), passkeys (COSE) and backup bundles (versioned envelopes) already carry their format metadata on disk; workspace e-signatures, sealed-secret envelopes and audit hashes are being updated so every stored cryptographic value names its algorithm and key, new document signatures use hybrid Ed25519 + ML-DSA-65, and old records stay verifiable or can be re-sealed without losing history.
```
