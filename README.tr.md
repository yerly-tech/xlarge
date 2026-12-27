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

Destek: GitHub Issues, GitHub Discussions ve
[info@yerly.tech](mailto:info@yerly.tech). Laboratuvar dikeyi gibi ücretli
parçalar yalnız barındırılan hizmette çalışır.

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

Erken (0.1): bugün hiçbir şirket günlük işini bunun üzerinde yürütmüyor, ilk
imzalı sürüm daha çıkmadı ve bağımsız bir güvenlik denetiminden geçmedi. Kodun
büyük bölümünü, tek bir geliştiricinin yönetiminde yapay zekâ kodlama ajanları
yazdı; kod 4.900'ü aşkın test ve otomatik kontrollerle denetleniyor. Bir sorunu
nasıl bildireceğinizi [`SECURITY.md`](SECURITY.md) anlatıyor. Bordro modülü
beta olarak işaretli. 1.0'a kadar bir sürüm veritabanı yapısını ve API'yi
değiştirebilir; her sürümde neyin değiştiği `CHANGELOG.md` içinde yazılı;
alınan kararlar `docs/adr/` altında.

## Deneyin

Çalıştırmak için Docker (Compose v2 ile), OpenSSL ve 4 GB bellek yeterli.
Programı derlemek daha çok bellek ister: 12 GB, ya da 8 GB bellek ve 4 GB takas
alanı (ayrıntısı `docs/self-host.md` içinde). Deponun bir kopyasında:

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
printf 'E-posta: '
read -r owner
docker compose -f deploy/docker-compose.yml exec server \
  xlarge-server admin tenant create --tenant acme --name Acme --owner "${owner:?}"
)
```

Son komut e-posta adresinizi sorar, bütün topluluk modülleriyle bir çalışma
alanı açar ve bir giriş kodu yazar. Aynı makinede http://127.0.0.1:3001
adresini açın, "Kodum var" seçeneğine tıklayın
(tarayıcınız İngilizceyse "I have a code") ve e-posta adresinizle bu kodu
girin. Arayüzün dilini sonra menüden değiştirebilirsiniz. Sonrasını
[`docs/first-day.md`](docs/first-day.md), her satırın ne yaptığını
[`docs/self-host.md`](docs/self-host.md) anlatıyor.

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

Çekirdeği herkes kendi şirketi için, kendi sunucusunda ücretsiz
çalıştırabilir.
[`docs/self-host.md`](docs/self-host.md), boş bir makineden ilk yedeğe ve ilk
güncellemeye kadar yolu anlatır.

[`xlarge`](docs/installer.md) bu iş için yazılmış bir kurulum aracı: makineyi
denetler, programı Docker ile kurar; durumu, kayıtları, yedekleri ve
güncellemeleri gösterir. İmzalı ilk sürüm henüz çıkmadı. Çıkana kadar
`docs/self-host.md`'de anlatıldığı gibi kaynaktan kurun; araç, doğrulayamadığı
bir sürümü kurmayı reddeder.

## Barındırılan hizmet

Yerly Tech aynı kodu sizin için de çalıştırır: sunucu, yedek ve güncelleme
bizden, küçük bir abonelik karşılığında. Hukuki metinler yayımlanana kadar
kayıt kapalıdır ([`docs/plans.md`](docs/plans.md)). Bugün
[xl.yerly.app](https://xl.yerly.app) herkese açık demodur: ertesi gün silinen
bir laboratuvar deneme alanı, saklanacak bir çalışma alanı değil. Barındırılan
hizmet için [info@yerly.tech](mailto:info@yerly.tech) adresine yazın; daha
fazlası [xl.yerly.app](https://xl.yerly.app) sayfasında.

## Destek ve katkı

Soru ve hata bildirimleri için GitHub Issues ve GitHub Discussions'ı
kullanabilir ya da [info@yerly.tech](mailto:info@yerly.tech) adresine
yazabilirsiniz. Bir güvenlik açığını herkese açık bir kayıtla bildirmeyin;
[`SECURITY.md`](SECURITY.md)'deki yolu izleyin.

Katkı yapmak isterseniz [`CONTRIBUTING.md`](CONTRIBUTING.md) ile başlayın.
İlk pull request'iniz, Yerly XL Katkıcı Lisans Sözleşmesi'ni (`CLA.md`)
kabul ettiğinizde birleştirilir.
Geliştirici belgeleri İngilizcedir; bir çeviri katkısı da memnuniyetle
karşılanır.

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
