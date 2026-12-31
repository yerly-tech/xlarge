# Report: a document is signed two ways

Paths are under `src/modules/esign/`; `walks` is `src/apps/server/src/signature_walks.rs`, `two_ways` is `tests/two_ways.rs`.

1. **Two ways.** ECDSA P-384 (SHA-384) and ML-DSA-65 over the same text; both must hold. `src/halves.rs:82`, `:98`. Tests: `halves::a_signature_holds_only_when_both_halves_do`, `two_ways:99`.
2. **Names.** A signature names its key, algorithms and digest. Both halves sign one JSON line with those names, the digest and what is said of the document (`src/signing.rs:159`). A key's id is the SHA-256 of its public half. Checked with its own key (`:443`). Tests: `two_ways:99`, `:191`.
3. **Keys.** One row, `signing_key_in_use:the`, says which signs (`schema.surql:42`, `src/keys.rs:186`). Only the seal may change (`schema.surql:27`). `xlarge-server admin tenant reseal-signing-keys --tenant --from --to`. Tests: `two_ways:301`, `:328`, `walks:214`.
4. **What was there.** The upgrade writes to no signature or key, twice too. **The first signature after it makes the new key by itself**, written in the chain as the signer's act (`src/keys.rs:135`). Then the database refuses an old-style signature or key (`schema.surql:33`, `:89`). Test: `two_ways:227`.
5. **Whoever checks.** The public page says it in words, algorithms in small print; one that does not hold answers 409. The list and its CSV, spreadsheet and PDF have both columns. A takeout carries all keys sealed; the copy checks old and new and signs on. Tests: `walks:102`, `walks:158`.
6. **Room.** Key 20,000 characters, signature 100,000. A third algorithm is a new name in two field rules and in `halves.rs`; no new table.

## Size and time

Signature 3,405 bytes (4,569 characters; was 88). Public key 2,049 bytes (2,765 characters). Debug build, this Mac: make a key 0.06 ms, sign 0.17 ms, check 0.13 ms. A list row carries the signature, so 50 rows are about 230 KB.

## What a caller must change

`sign`, `sign_bytes`, `verify`, `digest` keep their form. The digest stays SHA-256.

- `signature` and `publicKey` are `name:base64 name:base64`, no longer one base64. A check without the server is over `statement`, not the document's bytes. Use `published::check(ctx, id, bytes)`: it takes old ones too.
- New fields: `Signature` (`key`, `algorithm`, `digest_algorithm`, `ways`), `Checked` (those and `statement`), `Published` (`id`). Code that builds these types by hand must fill them.
- `verify` can refuse with `esign.does_not_hold`; signing with `esign.key_elsewhere` or `esign.key_changed`.
- A test that reads `signing_key:the` must ask for the key's id. A vertical that prints its own proof adds the sentence itself (`esign.page.two`).

## New Turkish sentences

- Bu belge iki ayrı yöntemle imzalandı. İmza ancak ikisi de doğru çıkarsa geçerlidir.
- Bu belge tek yöntemle imzalandı. O tarihte imzalar böyle atılıyordu.
- Bu imza doğrulanamadı. Bu imzaya güvenmeyin.
- Bu sunucu, çalışma alanının imza anahtarını açamıyor. Bir yönetici "Anahtarı üret" düğmesine basıp yenisini üretebilir. Atılmış imzalar olduğu gibi kalır.
- İmza anahtarı az önce değişti. Hiçbir şey imzalanmadı. Yeniden imzalayın.
- Labels: Nasıl imzalandı, İki yöntemle, Tek yöntemle, İmza anahtarı, İmzalanan metin, Özet algoritması, Algoritma. One help paragraph.

## Left

- Sealing old signatures again: an append-only table with a new signature over the old one, and a cut-off date.
- Audit chain labels: an optional algorithm column, absent meaning SHA-256.
- Other sealed secrets: a label in the sealed text, a ring of server keys, one command for every table.
- Password hashes: hash again at sign-in when the settings changed.
- The public page does not check an old signature: it needs the document. `check` does.
- There is no separate printed proof here: the page and the list's PDF are what is printed. The annual report's PDF is made before it is signed, so it cannot say so.
- The web guide was not read: its command starts with `env`, which is refused here.
