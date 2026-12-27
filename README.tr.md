<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/yerly-xl-logo-dark.svg">
    <img src="docs/brand/yerly-xl-logo.svg" width="220" alt="Yerly XL">
  </picture>
</p>
<h3 align="center">İnsanların ve yapay zekâ ajanlarının yan yana çalıştığı açık kaynaklı ERP. Rust ile yazıldı.<br>Kendi sunucunuzda ücretsiz çalıştırın ya da barındırmayı bize bırakın.</h3>
<p align="center">
  <a href="https://xl.yerly.app">Web sitesi</a> ·
  <a href="docs/self-host.md">Kendi sunucunuzda</a> ·
  <a href="docs/apps.md">Modüller</a> ·
  <a href="CHANGELOG.md">Değişiklikler</a> ·
  <a href="README.md">English</a>
</p>
<p align="center">
  <img alt="CI" src="https://github.com/yerly-tech/xlarge/actions/workflows/ci.yml/badge.svg">
  <img alt="Lisans: FSL-1.1-ALv2" src="https://img.shields.io/badge/licence-FSL--1.1--ALv2-0b2a4a">
  <img alt="Rust" src="https://img.shields.io/badge/built%20with-Rust-b7410e">
  <a href="https://ratatui.rs/"><img alt="Built With Ratatui" src="https://img.shields.io/badge/Built_With_Ratatui-000?logo=ratatui&logoColor=fff"></a>
</p>

## Neden Yerly XL

- **Türkiye için yapıldı.** e-Fatura ve e-Arşiv belgeleri (UBL-TR), tekdüzen
  hesap planı, KDV ve bordro çekirdekte; Türkçe, İngilizce ve Almanca.
- **Tek program, sizin sunucunuz.** Rust, axum ve SurrealDB, SolidJS ile
  yazılmış bir web arayüzü; her çalışma alanının kendi veritabanı vardır.
  Kendi şirketiniz için ücretsiz.
- **64 modül.** Satış, stok, satış noktası, fatura, muhasebe defteri, üretim,
  kalite, projeler, destek masası, insan kaynakları ve bordro.
- **Size göre şekillenir.** Kendi kurallarınızı korumalı Rhai betikleriyle
  yazın; kurulum aracı MCP konuşur, yani bir yapay zekâ ajanı onu sizin için
  çalıştırabilir.

## Modüller

| Alan | İçinde ne var |
|---|---|
| Operasyon | Satış, satın alma, stok, satış noktası, kalite, e-imza, prosedürler, geri çağırma, araçlar, ziyaretçiler, kantar |
| Finans | Fatura, e-fatura ve e-belgeler, muhasebe, masraflar, ödemeler |
| Üretim | Üretim, iş emirleri, fason üretim, cihazlar ve kalibrasyon |
| Hizmet | Projeler, saha servisi, muayene, destek masası, randevular, web sitesi |
| İlişkiler | CRM, bayiler, kampanyalar, müşteri portalı |
| İnsan | İnsan kaynakları, bordro (beta), devam takibi, işe alım, eğitimler, İSG |

Her modül `src/modules/` altında bir klasör; [`docs/apps.md`](docs/apps.md)
onları alıcının gördüğü uygulamalara göre gruplar. Laboratuvar işleri bu depoda
değil: yalnız barındırılan hizmette çalışan, kapalı `xlarge-lims` dikeyindedir
(spec 207).

## Ne durumda

Henüz 0.1 aşamasında. Günlük işlerinde kullanan şirket, imzalı sürüm ve
bağımsız güvenlik denetimi henüz yok. Kodun çoğunu tek geliştiricinin
yönetiminde ajanlar yazdı. 4.900'den fazla test var. Bordro beta.
1.0'a kadar şema ve API değişebilir. Bkz. `CHANGELOG.md` ve `docs/adr/`.

## Deneyin

İlk kurulum için depoyu klonlayın. Kök dizinde Docker Compose v2 ve
OpenSSL gerekir. Çalıştırmak için 4 GB, derlemek için 12 GB bellek
(veya 8 GB ve 4 GB takas alanı) ayırın.

```sh
(
set -eu
umask 077
[ -e deploy/.env ] || {
  root=$(openssl rand -hex 32)
  sed '/^XLARGE_DB_PASSWORD=/d' deploy/.env.example > deploy/.env
  echo "XLARGE_DB_PASSWORD=$root" >> deploy/.env
}
mkdir -p deploy/secrets
chmod 700 deploy/secrets
[ -s deploy/secrets/db_password ] || openssl rand -hex 32 > deploy/secrets/db_password
printf "USE NS yerly;\nDEFINE USER OVERWRITE xlarge ON NAMESPACE PASSWORD '%s' ROLES OWNER;\n" \
  "$(cat deploy/secrets/db_password)" > deploy/secrets/namespace.surql
[ -e deploy/secrets/smtp_url ] || : > deploy/secrets/smtp_url
chmod 644 deploy/secrets/*
docker compose -f deploy/docker-compose.yml up -d --build
printf 'E-mail: '
read -r owner
docker compose -f deploy/docker-compose.yml exec server \
  xlarge-server admin tenant create --tenant acme --name Acme --owner "${owner:?}"
)
```

Tüm topluluk modülleri açılır. `/health` yanıtı `ok` olunca aynı makinede http://127.0.0.1:3001
adresinde **Kodum var** seçin. Girdiğiniz adresi ve ekrandaki tek
kullanımlık kodu yazın. [İlk gün](docs/first-day.md) · [Kurulum](docs/self-host.md)

## Buradan başlayın

| Siz | Okuyun |
|---|---|
| bir yapay zekâ ajanıysanız | [`AGENTS.md`](AGENTS.md) |
| Yerly XL'i bir makineye kuran bir yapay zekâ ajanıysanız | [`AGENTS-SELFHOST.md`](AGENTS-SELFHOST.md) |
| bir insansanız | [`docs/`](docs/) (İngilizce) |
| Claude Code ya da Gemini CLI kullanıyorsanız | [`CLAUDE.md`](CLAUDE.md) ve [`GEMINI.md`](GEMINI.md): ikisi de aracınızı yalnızca `AGENTS.md`'ye yönlendirir |
| bu klasörde çalışan bir ajansanız | [`.mcp.json`](.mcp.json): MCP sunucusunu (`xlarge-server mcp`) `cargo run` ile başlatır; `just db`'nin başlattığı geliştirme veritabanını (`XLARGE_DB`, varsayılanı `ws://127.0.0.1:8001`) ve `dev` kiracısını kullanır; `XLARGE_TOKEN`'ı `just agent-token` verir |
| VS Code kullanıyorsanız | [`.vscode/settings.json`](.vscode/settings.json): `.github`, `.gitignore` ve `graphify-out` gibi araç dosya ve klasörlerini dosya listesinden gizler; başka bir şey yapmaz |
| bir şey tasarlamak üzereyseniz | [`docs/adr/0007-cross-cutting-rules.md`](docs/adr/0007-cross-cutting-rules.md) |

## Kendi sunucunuzda, ücretsiz

İlk imzalı sürüme kadar [kaynaktan kurun](docs/self-host.md).
[`xlarge`](docs/installer.md) makineyi denetler, doğrulayamadığı sürümü
reddeder. Terminal arayüzü, `--json` ve MCP ile kurulum, durum, günlük,
yedek ve güncelleme sunar. `xlarge fleet` birden çok sunucuyu izler.

## Barındırılan hizmet

Aboneliğe işletim, yedek ve güncelleme dahildir. [Kayıt kapalı](docs/plans.md).
[Laboratuvar demosu](https://xl.yerly.app) ertesi gün silinir.
İşletim ve sektörel eklentiler kapalı kaynaklıdır ve hizmete özeldir.
İstisna, kendi sunucunuzdaki e-belge eklentisidir (spec 184).

## Destek ve katkı

Destek için GitHub Issues, Discussions veya Lisans bölümündeki adresi kullanın. Açıkları `SECURITY.md`
uyarınca özel olarak bildirin. İlk katkı için `CLA.md` kabulü gerekir.

## Derleme ve test

Git, kararlı Rust (rustfmt ve clippy), C derleyicisi, Node.js 22.12+ ve
just gerekir. Tek modül için `just module check uom`, tam denetim için
`just contributor-check` (120 GB boş disk). Testler bellekte çalışır.
[Ayrıntılar](CONTRIBUTING.md).

## Teşekkürler

Yerly XL bu projelerin emeği üzerine kurulu. Teşekkürler.

- [SurrealDB](https://surrealdb.com): veritabanı.
- [Solid](https://www.solidjs.com): web arayüzü.
- [A2UI](https://a2ui.org): ekran protokolü.
- [Rust](https://www.rust-lang.org), [Tokio](https://tokio.rs) ve [axum](https://github.com/tokio-rs/axum): sunucu.
- [Typst](https://typst.app): faturalar, raporlar ve basılan her belge.
- [Ratatui](https://ratatui.rs/): `xlarge` kurulum aracının ekranı.
- [Rhai](https://rhai.rs): kullanıcıların yazdığı betikler.
- [candle](https://github.com/huggingface/candle): kendi makinenizde çalışan yapay zekâ modelleri.
- [Vite](https://vite.dev), [Tailwind CSS](https://tailwindcss.com) ve [Playwright](https://playwright.dev): web uygulamasını derlemek ve test etmek.

## Lisans

Yerly XL © 2026 Yerly Tech. Kaynak kodu herkese açıktır ve Functional Source License 1.1,
Apache 2.0 gelecek lisansı (`FSL-1.1-ALv2`, `LICENSE` içinde) ile
lisanslanmıştır: kendi şirketinizde kullanabilir, değiştirebilir ve
çalıştırabilir, onunla eğitim ve araştırma yapabilir, kullanıcılarına hizmet
verebilirsiniz; onu ya da aynı işi gören bir ürünü başkalarına ticari bir ürün
ya da hizmet olarak sunamazsınız. Her sürüm, yayımlanmasından iki yıl sonra
Apache Lisansı 2.0 ile de kullanılabilir hâle gelir (metni
`LICENSES/Apache-2.0.txt` içinde). Yerly XL'i başkalarına barındırılan hizmet
olarak sunmak için ticari lisans ya da partner programı hakkında
[info@yerly.tech](mailto:info@yerly.tech) adresine yazın. Bağlayıcı olan İngilizce lisans metnidir.

Katkılar Yerly XL CLA'sıyla (`CLA.md`) kabul edilir; ayrıntısı
`CONTRIBUTING.md` içinde. Ad ve logoların kullanım sınırları `TRADEMARKS.md`
içindedir; programın neyle yapıldığını `NOTICE` söyler.

Bu ürün SurrealDB ile yapılmıştır. SurrealDB, Business Source License 1.1 ile
lisanslanmıştır; SurrealDB'yi bu lisansta tanımlandığı anlamda bir veritabanı
hizmeti (Database Service) olarak sunamazsınız.

Bir derlemedeki her üçüncü taraf bileşen lisansıyla birlikte
`THIRD-PARTY-LICENSES.txt` içinde listelenir; SurrealDB'nin lisansının tam
metni `SurrealDB-BUSL-1.1.txt` içindedir. Bir sürüm ikisini dosyalarının
yanında (`just release-licences <etiket>`), konteyner imajı `/licenses`
altında taşır; `just third-party-licences` ikisini bir çalışma kopyası için
yazar. `just licences` her crate'in lisansını `deny.toml`'a göre, `just
advisories` aynı crate'leri RustSec güvenlik duyuruları veritabanına göre
denetler; CI da aynısını yapar.
