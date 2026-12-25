//! The measurement of search by meaning (spec 148, part E): one model, the
//! thirty frozen Turkish help questions, and a hundred record searches over a
//! seeded set of the demo's four kinds, with the numbers an ADR needs.
//!
//! It is a subcommand of the same binary, so it runs inside the image on the
//! box: `xlarge-server meaning-bench --model <folder> [--dimension N] --out <json>`.
//! The records are made here, deterministically, not read from a database; a
//! fixture holds the hundred queries and the record each should find.
//!
//! What is measured:
//!
//! - recall@5 and MRR over the help questions, through the same list the
//!   product shows (words and meaning merged, ADR 0034), and over the record
//!   queries by cosine, which is what `.similar` ranks by;
//! - one query's latency, 200 runs after warm-up, p50 and p95;
//! - the time to index ten thousand records in batches of thirty-two;
//! - peak resident memory, read from the operating system;
//! - the model's own load time.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use xlarge_platform::error::{AppError, Result};
use xlarge_platform::help::{Embedder, Library};

use crate::modules;

/// The records made per kind in a full run: two thousand in all.
const FULL_PER_KIND: usize = 500;
/// The records made per kind with `--quick`: five hundred in all.
const QUICK_PER_KIND: usize = 125;
/// One query's timed runs, after warm-up.
const FULL_QUERY_RUNS: usize = 200;
const QUICK_QUERY_RUNS: usize = 20;
/// How many of the frozen pairs a quick run asks, from each set.
const QUICK_PAIRS: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    id: String,
    text: String,
}

#[derive(Debug, serde::Deserialize)]
struct Frozen {
    pairs: Vec<Pair>,
}

#[derive(Debug, serde::Deserialize)]
struct Pair {
    query: String,
    record: String,
}

fn help_pairs() -> Vec<(String, String)> {
    #[derive(serde::Deserialize)]
    struct Pair {
        article: String,
        query: String,
    }
    #[derive(serde::Deserialize)]
    struct Pairs {
        pairs: Vec<Pair>,
    }
    let read: Pairs = toml::from_str(include_str!("../tests/fixtures/meaning-pairs.toml"))
        .expect("the frozen pairs");
    read.pairs
        .into_iter()
        .map(|pair| (pair.query, pair.article))
        .collect()
}

fn record_pairs() -> Vec<Pair> {
    let read: Frozen = toml::from_str(include_str!("../tests/fixtures/meaning-records.toml"))
        .expect("the record pairs");
    read.pairs
}

// turkish-on-purpose: the records are the demo's Turkish kinds, and these are the names their queries are written against
/// The partners the record queries are written against, twenty-five of the
/// five hundred. The rest are filler with the same shape.
const PARTNER_TARGETS: [(&str, &str, &str); 25] = [
    (
        "Mavi Deniz Gıda",
        "İzmir",
        "un, şeker ve sıvı yağ toptan satışı",
    ),
    (
        "Güneş Tekstil",
        "Bursa",
        "organik pamuk ipliği ve kumaş dokuma",
    ),
    ("Kaya Makine", "Konya", "CNC işleme ve metal parça üretimi"),
    ("Yıldız Kimya", "İzmir", "endüstriyel temizlik kimyasalları"),
    (
        "Anadolu Lojistik",
        "Ankara",
        "soğuk zincir ilaç taşımacılığı",
    ),
    (
        "Ege İnşaat",
        "İzmir",
        "prefabrik yapı ve çelik konstrüksiyon",
    ),
    ("Akdeniz Mobilya", "Antalya", "otel ve ofis mobilyası"),
    (
        "Marmara Elektrik",
        "Bursa",
        "güneş paneli kurulumu ve bakımı",
    ),
    ("Altın Otomotiv", "Kayseri", "ağır vasıta yedek parça"),
    ("Gümüş Ambalaj", "Gaziantep", "cam şişe ve kavanoz üretimi"),
    ("Yeşil İlaç", "İstanbul", "veteriner ilaçları dağıtımı"),
    ("Beyaz Kozmetik", "Ankara", "doğal kozmetik hammaddesi"),
    ("Kırmızı Tarım", "Adana", "damla sulama sistemleri"),
    ("Umut Enerji", "Trabzon", "rüzgar türbini bakımı"),
    ("Bereket Metal", "Konya", "paslanmaz çelik boru"),
    ("Zeytin Plastik", "Gaziantep", "plastik enjeksiyon kalıbı"),
    ("Pamuk Cam", "İzmir", "seramik fayans ve vitrifiye"),
    ("İpek Deri", "İstanbul", "el yapımı deri çanta"),
    ("Sedef Kağıt", "Ankara", "oluklu mukavva kutu"),
    ("Lale Süt", "Bursa", "süt ve yoğurt üretimi"),
    ("Sümbül Gıda", "Adana", "dondurulmuş sebze"),
    ("Menekşe Baharat", "Gaziantep", "baharat ve kuru gıda"),
    ("Kardelen Kimya", "Kayseri", "havuz bakım kimyasalları"),
    ("Çınar Mobilya", "Antalya", "bahçe mobilyası"),
    (
        "Mavi Otomotiv",
        "İstanbul",
        "elektrikli araç şarj istasyonu",
    ),
];

// turkish-on-purpose: the records are the demo's Turkish kinds, and these are the names their queries are written against
/// The products the record queries are written against.
const PRODUCT_TARGETS: [(&str, &str, &str); 25] = [
    (
        "Erken Hasat Zeytinyağı",
        "ZEY-0001",
        "Soğuk sıkım; 5 litrelik teneke",
    ),
    (
        "Tam Buğday Unu",
        "UN-0002",
        "25 kilogramlık çuval; ekmek için",
    ),
    (
        "Koyun Sütü Yoğurt",
        "SUT-0003",
        "Günlük mayalanmış; 5 kg kova",
    ),
    ("Trabzon Tereyağı", "SUT-0004", "Tuzsuz; 1 kg kalıp"),
    ("Kırık Pirinç", "GID-0005", "10 kg; pilav için"),
    ("Kırmızı Mercimek", "GID-0006", "25 kg; çorba için"),
    ("Ayçiçek Yağı", "YAG-0007", "5 litre; yemeklik"),
    ("Sızma Zeytinyağı", "ZEY-0008", "1 litre; salata için"),
    ("Fındık Ezmesi", "GID-0009", "500 gram; şekersiz"),
    ("Çam Balı", "GID-0010", "850 gram kavanoz"),
    ("Kekik", "BAH-0011", "100 gram; Ege kekiği"),
    ("Pul Biber", "BAH-0012", "250 gram; acı"),
    ("Üzüm Sirkesi", "SRK-0013", "5 litre; doğal fermantasyon"),
    ("Nar Ekşisi", "SRK-0014", "1 litre; sos için"),
    ("Kaşar Peyniri", "SUT-0015", "2 kg; olgunlaştırılmış"),
    ("Beyaz Peynir", "SUT-0016", "5 kg; salamura"),
    ("Domates Salçası", "GID-0017", "5 kg; geleneksel"),
    ("Biber Salçası", "GID-0018", "5 kg; acı"),
    ("Bulgur", "GID-0019", "10 kg; pilavlık"),
    ("Nohut", "GID-0020", "25 kg; iri taneli"),
    ("Kuru Fasulye", "GID-0021", "25 kg; dermason"),
    ("Yeşil Zeytin", "ZEY-0022", "5 kg; kırma"),
    ("Siyah Zeytin", "ZEY-0023", "5 kg; sele"),
    ("Ceviz İçi", "GID-0024", "1 kg; dörtlü"),
    ("Kestane", "GID-0025", "2 kg; taze"),
];

// turkish-on-purpose: the records are the demo's Turkish kinds, and these are the names their queries are written against
/// The samples the record queries are written against.
const SAMPLE_TARGETS: [(&str, &str, &str); 25] = [
    ("Atık Su Numunesi", "pH ve iletkenlik", "giriş atık suyu"),
    ("İçme Suyu Numunesi", "klor ve bulanıklık", "şebeke suyu"),
    ("Toprak Numunesi", "ağır metal analizi", "tarım alanı"),
    ("Gıda Numunesi", "mikrobiyolojik analiz", "süt ürünü"),
    ("Bal Numunesi", "nem ve şeker oranı", "çiçek balı"),
    ("Zeytinyağı Numunesi", "asitlik ve peroksit", "sızma yağ"),
    ("Hava Numunesi", "partikül ölçümü", "fabrika bacası"),
    ("Gürültü Numunesi", "desibel ölçümü", "okul bahçesi"),
    ("Atık Yağ Numunesi", "yoğunluk ve kükürt", "mutfak yağı"),
    ("Deniz Suyu Numunesi", "tuzluluk ve oksijen", "kıyı suları"),
    ("İlaç Numunesi", "çözünme hızı", "tablet partisi"),
    ("Kozmetik Numunesi", "mikrobiyolojik analiz", "krem partisi"),
    ("Yem Numunesi", "ham protein", "hayvan yemi"),
    ("Gübre Numunesi", "azot oranı", "azot gübresi"),
    ("Beton Numunesi", "basınç dayanımı", "şantiye dökümü"),
    ("Çelik Numunesi", "çekme dayanımı", "S235 sac"),
    ("Boya Numunesi", "viskozite", "iç cephe boyası"),
    ("Su Numunesi", "sertlik", "kazan suyu"),
    (
        "Atık Su Numunesi",
        "kimyasal oksijen ihtiyacı",
        "çıkış atık suyu",
    ),
    ("Toprak Numunesi", "tuzluluk", "sera toprağı"),
    ("Gıda Numunesi", "salmonella taraması", "et ürünü"),
    ("Süt Numunesi", "yağ ve protein", "çiğ süt"),
    ("Şarap Numunesi", "alkol derecesi", "kırmızı şarap"),
    ("Meyve Suyu Numunesi", "şeker ve asit", "elma suyu"),
    ("Atık Numunesi", "nem ve kül", "katı atık"),
];

// turkish-on-purpose: the records are the demo's Turkish kinds, and these are the names their queries are written against
/// The help articles the record queries are written against.
const ARTICLE_TARGETS: [(&str, &str); 25] = [
    (
        "Fatura iadesi nasıl kaydedilir",
        "Müşteri malı geri gönderdiğinde iade faturası kesilir ve stok geri gelir.",
    ),
    (
        "Kısmi ödeme nasıl işlenir",
        "Tahsil edilen tutar faturaya işlenir, kalan bakiye açık kalır.",
    ),
    (
        "Vadesi geçen alacak nasıl izlenir",
        "Geciken faturalar listelenir ve hatırlatma gönderilir.",
    ),
    (
        "Tedarikçiye sipariş nasıl verilir",
        "İhtiyaç listesinden sipariş oluşturulur ve onaya sunulur.",
    ),
    (
        "Mal kabul nasıl yapılır",
        "Gelen mal siparişle karşılaştırılır ve depoya alınır.",
    ),
    (
        "Stok sayımı nasıl yapılır",
        "Sayım fişi açılır, farklar onaylandıktan sonra stoğa işlenir.",
    ),
    (
        "Ürün fiyatı nasıl güncellenir",
        "Fiyat listesi seçilir ve geçerlilik tarihiyle kaydedilir.",
    ),
    (
        "Müşteriye teklif nasıl hazırlanır",
        "Teklif kalemleri girilir, süre ve iskonto belirlenir.",
    ),
    (
        "Sipariş faturaya nasıl dönüşür",
        "Teslim edilen sipariş seçilip fatura oluşturulur.",
    ),
    (
        "Numune kabulü nasıl yapılır",
        "Numune etiketi okutulur ve laboratuvara yönlendirilir.",
    ),
    (
        "Analiz sonucu nasıl girilir",
        "Ölçüm değerleri forma yazılır ve onaya gönderilir.",
    ),
    (
        "Rapor nasıl onaylanır",
        "Sonuçlar kontrol edilir ve yetkili imzasıyla yayımlanır.",
    ),
    (
        "Cihaz kalibrasyonu nasıl izlenir",
        "Kalibrasyon tarihleri listelenir ve süresi dolan cihaz kilitlenir.",
    ),
    (
        "Çalışan izni nasıl girilir",
        "İzin talebi açılır, yönetici onayından sonra takvime düşer.",
    ),
    (
        "Vardiya planı nasıl yapılır",
        "Personel ve vardiyalar seçilir, çakışmalar uyarılır.",
    ),
    (
        "Müşteri portala nasıl davet edilir",
        "Müşteriye davet gönderilir ve portal erişimi açılır.",
    ),
    (
        "Şifre nasıl sıfırlanır",
        "Hesap ekranından sıfırlama bağlantısı gönderilir.",
    ),
    (
        "İki adımlı doğrulama nasıl açılır",
        "Telefon uygulamasıyla kod eşleştirilir.",
    ),
    (
        "Bildirimler nasıl kapatılır",
        "Bildirim ayarlarından istenmeyen uyarılar kapatılır.",
    ),
    (
        "Excel'den kayıt nasıl yüklenir",
        "Şablon indirilir, doldurulur ve içe aktarılır.",
    ),
    (
        "Yedek nasıl alınır",
        "Workspace yedeği indirilir ve saklanır.",
    ),
    (
        "Kullanıcı yetkisi nasıl verilir",
        "Rol seçilir ve ekran izinleri atanır.",
    ),
    (
        "Fatura e-postası nasıl gönderilir",
        "Fatura PDF'i alıcıya e-posta ile yollanır.",
    ),
    (
        "Tedarikçi fiyatı nasıl karşılaştırılır",
        "Fiyat teklifleri yan yana görüntülenir.",
    ),
    (
        "Randevu nasıl oluşturulur",
        "Takvimden gün seçilir ve randevu kaydedilir.",
    ),
];

// turkish-on-purpose: the filler is the same Turkish shape as the targets, and the words are what the queries are not about
const CITIES: [&str; 10] = [
    "İstanbul",
    "Ankara",
    "İzmir",
    "Bursa",
    "Antalya",
    "Konya",
    "Gaziantep",
    "Kayseri",
    "Trabzon",
    "Adana",
];

// turkish-on-purpose: the filler is the same Turkish shape as the targets
const PARTNER_WORDS: [(&str, &str, &str); 10] = [
    ("Anadolu", "Gıda", "toptan satış"),
    ("Ege", "Tekstil", "kumaş boyama"),
    ("Akdeniz", "Makine", "yedek parça"),
    ("Marmara", "Kimya", "laboratuvar malzemesi"),
    ("Trakya", "Lojistik", "depolama"),
    ("Kapadokya", "İnşaat", "tadilat"),
    ("Toros", "Mobilya", "ahşap işleme"),
    ("Fırat", "Elektrik", "aydınlatma"),
    ("Dicle", "Otomotiv", "lastik"),
    ("Sakarya", "Ambalaj", "etiket baskısı"),
];

// turkish-on-purpose: the filler is the same Turkish shape as the targets
const PRODUCT_WORDS: [(&str, &str); 10] = [
    ("Doğal", "Sabun"),
    ("Yerli", "Makarna"),
    ("Organik", "Mercimek"),
    ("Geleneksel", "Pekmez"),
    ("Köy", "Yumurtası"),
    ("Filtre", "Kahve"),
    ("Sade", "Bisküvi"),
    ("Limonlu", "Kolonya"),
    ("Zeytinyağlı", "Sabun"),
    ("Tam", "Ceviz"),
];

fn push_partners(into: &mut Vec<Record>, filler: usize) {
    for (at, (name, city, activity)) in PARTNER_TARGETS.iter().enumerate() {
        into.push(Record {
            id: format!("partner:{}", at + 1),
            text: format!("{name} — {city} merkezli; {activity}."),
        });
    }
    for at in 0..filler {
        let (adjective, sector, activity) = PARTNER_WORDS[at % PARTNER_WORDS.len()];
        let city = CITIES[(at * 3) % CITIES.len()];
        into.push(Record {
            id: format!("partner:{}", at + 26),
            text: format!(
                "{adjective} {sector} {number:03} — {city} merkezli; {activity}.",
                number = at + 1
            ),
        });
    }
}

// turkish-on-purpose: the filler records are the demo's Turkish products, the text the bench embeds
fn push_products(into: &mut Vec<Record>, filler: usize) {
    for (at, (name, code, description)) in PRODUCT_TARGETS.iter().enumerate() {
        into.push(Record {
            id: format!("product:{}", at + 1),
            text: format!("{name} ({code}) — {description}."),
        });
    }
    for at in 0..filler {
        let (adjective, noun) = PRODUCT_WORDS[at % PRODUCT_WORDS.len()];
        into.push(Record {
            id: format!("product:{}", at + 26),
            text: format!(
                "{adjective} {noun} {number:03} (URN-{code:04}) — depoda raflarda duran ürün.",
                number = at + 1,
                code = at + 26
            ),
        });
    }
}

// turkish-on-purpose: the filler records are the demo's Turkish samples, the text the bench embeds
fn push_samples(into: &mut Vec<Record>, filler: usize) {
    for (at, (kind, parameter, matrix)) in SAMPLE_TARGETS.iter().enumerate() {
        into.push(Record {
            id: format!("sample:{}", at + 1),
            text: format!("{kind} — {parameter}; {matrix}."),
        });
    }
    for at in 0..filler {
        into.push(Record {
            id: format!("sample:{}", at + 26),
            text: format!(
                "Numune {number:04} — rutin ölçüm; {city} şubesi.",
                number = at + 1,
                city = CITIES[at % CITIES.len()]
            ),
        });
    }
}

// turkish-on-purpose: the filler records are the demo's Turkish help articles, the text the bench embeds
fn push_articles(into: &mut Vec<Record>, filler: usize) {
    for (at, (title, summary)) in ARTICLE_TARGETS.iter().enumerate() {
        into.push(Record {
            id: format!("article:{}", at + 1),
            text: format!("{title}. {summary}"),
        });
    }
    for at in 0..filler {
        into.push(Record {
            id: format!("article:{}", at + 26),
            text: format!(
                "Kayıt {number:03} nasıl düzenlenir. Ekranı açın, alanları doldurun ve kaydedin.",
                number = at + 1
            ),
        });
    }
}

/// The seeded set: `per_kind` of each of the demo's four kinds, made the same
/// way on every machine. A full run makes five hundred of each, two thousand
/// in all; a quick run a hundred and twenty-five, five hundred in all.
fn records(per_kind: usize) -> Vec<Record> {
    assert!(
        per_kind >= PARTNER_TARGETS.len(),
        "a kind needs its targets"
    );
    let filler = per_kind - PARTNER_TARGETS.len();
    let mut all = Vec::with_capacity(per_kind * 4);
    push_partners(&mut all, filler);
    push_products(&mut all, filler);
    push_samples(&mut all, filler);
    push_articles(&mut all, filler);
    all
}

/// At most `most` items, evenly spaced over the set so a quick run still sees
/// every kind and every part of the fixture.
fn sampled<T>(items: &[T], most: usize) -> Vec<&T> {
    if items.len() <= most {
        return items.iter().collect();
    }
    (0..most)
        .map(|at| &items[at * items.len() / most])
        .collect()
}

/// recall@5 and MRR from the rank of the wanted record, `None` when it was
/// not in the list at all. A rank is one-based.
fn recall_and_mrr(ranks: &[Option<usize>], depth: usize) -> (f64, f64) {
    if ranks.is_empty() {
        return (0.0, 0.0);
    }
    let found = ranks
        .iter()
        .filter(|rank| rank.is_some_and(|rank| rank <= depth))
        .count();
    let reciprocal: f64 = ranks
        .iter()
        .map(|rank| rank.map_or(0.0, |rank| 1.0 / rank as f64))
        .sum();
    (
        found as f64 / ranks.len() as f64,
        reciprocal / ranks.len() as f64,
    )
}

fn rank_of<'a>(ids: impl Iterator<Item = &'a str>, wanted: &str) -> Option<usize> {
    ids.enumerate()
        .find(|(_, id)| *id == wanted)
        .map(|(at, _)| at + 1)
}

/// A text's nearness to another: both are unit vectors, so the dot product is
/// the cosine `.similar` compares by.
fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn percentile(sorted: &[u128], share: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let at = ((sorted.len() as f64 * share).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    sorted[at] as f64 / 1000.0
}

/// The operating system's peak resident size for this process, in MiB. On the
/// Mac `ru_maxrss` is bytes, on Linux kilobytes. On Windows the peak working
/// set is bytes.
#[must_use]
fn peak_rss_mb() -> f64 {
    #[cfg(windows)]
    {
        windows_peak_rss_mb()
    }
    #[cfg(not(windows))]
    {
        unix_peak_rss_mb()
    }
}

#[cfg(not(windows))]
// unsafe_code: getrusage is a C call into a C struct; std does not report peak resident size.
#[allow(unsafe_code)]
fn unix_peak_rss_mb() -> f64 {
    // SAFETY: `rusage` is a plain C struct of integers. All-zero is a valid
    // value, and nothing reads `usage` before `getrusage` writes it.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `usage` is a live `rusage` this function owns. `RUSAGE_SELF`
    // asks for this process, and the pointer is that local.
    let asked = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    if asked != 0 {
        return 0.0;
    }
    let peak = usage.ru_maxrss as f64;
    if cfg!(target_os = "macos") {
        peak / (1024.0 * 1024.0)
    } else {
        peak / 1024.0
    }
}

/// Peak working set, in MiB. Windows reports it in bytes.
#[cfg(windows)]
// unsafe_code: K32GetProcessMemoryInfo is a Win32 call; std does not report the peak working set.
#[allow(unsafe_code)]
fn windows_peak_rss_mb() -> f64 {
    #[repr(C)]
    struct Counters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            counters: *mut Counters,
            cb: u32,
        ) -> i32;
    }
    // SAFETY: `GetCurrentProcess` is a pseudo-handle and is not closed.
    // `counters` is a live value of the layout that call writes.
    unsafe {
        let mut counters = Counters {
            cb: std::mem::size_of::<Counters>() as u32,
            page_fault_count: 0,
            peak_working_set_size: 0,
            working_set_size: 0,
            quota_peak_paged_pool_usage: 0,
            quota_paged_pool_usage: 0,
            quota_peak_non_paged_pool_usage: 0,
            quota_non_paged_pool_usage: 0,
            pagefile_usage: 0,
            peak_pagefile_usage: 0,
        };
        let wrote = K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb);
        if wrote == 0 {
            return 0.0;
        }
        counters.peak_working_set_size as f64 / (1024.0 * 1024.0)
    }
}

fn rounded(value: f64, places: u32) -> f64 {
    let scale = 10f64.powi(places as i32);
    (value * scale).round() / scale
}

/// Run the bench for one model and write its numbers to `out`. `quick` makes
/// a smoke run: twenty of each kind of pair, five hundred records, twenty
/// timed queries, and five hundred indexed (the ten-thousand figure is then
/// projected from them and marked as such).
pub async fn run(
    folder: &Path,
    dimension: Option<usize>,
    dtype: Option<&str>,
    quick: bool,
    out: &Path,
) -> Result<()> {
    let folder = folder.to_path_buf();
    let dtype = dtype.map(str::to_string);
    let started = Instant::now();
    let model = tokio::task::spawn_blocking(move || {
        xlarge_meaning::Model::open_with(&folder, dimension, dtype.as_deref())
    })
    .await
    .map_err(|_| AppError::internal("meaning.failed"))??;
    let load_ms = started.elapsed().as_millis() as u64;
    let id = model.model_id();
    let weights_dtype = model.weights_dtype();
    let compute_dtype = model.compute_dtype();
    let embedder: Arc<dyn Embedder> = Arc::new(model);

    // The frozen help questions, through the list the product shows.
    let all_help_pairs = help_pairs();
    let help_pairs: Vec<&(String, String)> = if quick {
        sampled(&all_help_pairs, QUICK_PAIRS)
    } else {
        all_help_pairs.iter().collect()
    };
    let asking = Instant::now();
    let library = Library::open_with_meaning(&modules::help(), embedder.clone()).await?;
    let help_index_ms = asking.elapsed().as_millis() as u64;
    let mut help_ranks = Vec::new();
    for (query, wanted) in help_pairs {
        let found = library.search(query, "tr").await?;
        help_ranks.push(rank_of(
            found.iter().map(|article| article.id.as_str()),
            wanted,
        ));
    }
    let (help_recall, help_mrr) = recall_and_mrr(&help_ranks, 5);

    // The record queries, by the cosine `.similar` ranks by.
    let per_kind = if quick { QUICK_PER_KIND } else { FULL_PER_KIND };
    let records = records(per_kind);
    let texts: Vec<&str> = records.iter().map(|record| record.text.as_str()).collect();
    let vectors = embedder.embed_many(&texts)?;
    let all_pairs = record_pairs();
    let pairs: Vec<&Pair> = if quick {
        sampled(&all_pairs, QUICK_PAIRS)
    } else {
        all_pairs.iter().collect()
    };
    let mut record_ranks = Vec::new();
    for pair in &pairs {
        let asked = embedder.embed_query(&pair.query)?;
        let mut by_nearness: Vec<(usize, f32)> = vectors
            .iter()
            .enumerate()
            .map(|(at, vector)| (at, cosine(&asked, vector)))
            .collect();
        by_nearness.sort_by(|a, b| b.1.total_cmp(&a.1));
        let found = by_nearness
            .iter()
            .take(records.len())
            .map(|(at, _)| records[*at].id.as_str());
        record_ranks.push(rank_of(found, &pair.record));
    }
    let (record_recall, record_mrr) = recall_and_mrr(&record_ranks, 5);

    // One query's time, after the model has warmed.
    let example = pairs
        .first()
        .map(|pair| pair.query.clone())
        .unwrap_or_else(|| "help".to_string());
    for _ in 0..5 {
        let _ = embedder.embed_query(&example)?;
    }
    let runs = if quick {
        QUICK_QUERY_RUNS
    } else {
        FULL_QUERY_RUNS
    };
    let mut times = Vec::with_capacity(runs);
    for _ in 0..runs {
        let asked = Instant::now();
        let _ = embedder.embed_query(&example)?;
        times.push(asked.elapsed().as_micros());
    }
    times.sort_unstable();

    // Ten thousand records in a full run (five copies of the seeded set with a
    // suffix), or the quick set itself, whose ten-thousand time is projected.
    let copied = if quick { 1 } else { 5 };
    let mut many = Vec::with_capacity(records.len() * copied);
    for copy in 0..copied {
        for record in &records {
            many.push(if copy == 0 {
                record.text.clone()
            } else {
                format!("{} kopya {copy}", record.text)
            });
        }
    }
    let indexed = many.len();
    let indexing = Instant::now();
    for chunk in many.chunks(32) {
        let refs: Vec<&str> = chunk.iter().map(String::as_str).collect();
        let made = embedder.embed_many(&refs)?;
        std::hint::black_box(&made);
    }
    let index_ms = indexing.elapsed().as_millis() as u64;
    let index_10k_ms = if indexed == 10_000 {
        index_ms
    } else {
        index_ms * 10_000 / indexed as u64
    };

    let reported = serde_json::json!({
        "date": chrono::Utc::now().format("%Y-%m-%d").to_string(),
        "quick": quick,
        "host": {
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "cpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
        },
        "model": {
            "name": id.name,
            "revision": id.revision,
            "dimension": id.dimension,
            "weights_dtype": weights_dtype,
            "compute_dtype": compute_dtype,
            "load_ms": load_ms,
        },
        "help": {
            "pairs": help_ranks.len(),
            "recall_at_5": rounded(help_recall, 3),
            "mrr": rounded(help_mrr, 3),
            "index_ms": help_index_ms,
        },
        "records": {
            "count": records.len(),
            "pairs": record_ranks.len(),
            "recall_at_5": rounded(record_recall, 3),
            "mrr": rounded(record_mrr, 3),
        },
        "query_ms": {
            "runs": times.len(),
            "p50": rounded(percentile(&times, 0.50), 1),
            "p95": rounded(percentile(&times, 0.95), 1),
        },
        "index": {
            "records": indexed,
            "ms": index_ms,
        },
        "index_10k_ms": index_10k_ms,
        "index_10k_projected": indexed != 10_000,
        "peak_rss_mb": rounded(peak_rss_mb(), 1),
        "notes": "help is the product's fused list (words and meaning, ADR 0034); records are the cosine list, as .similar ranks by; quick projects the ten-thousand index time from a smaller set",
    });
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| AppError::internal("meaning.failed").with("because", err.to_string()))?;
    }
    let text = serde_json::to_string_pretty(&reported)
        .map_err(|_| AppError::internal("meaning.failed"))?;
    std::fs::write(out, format!("{text}\n"))
        .map_err(|err| AppError::internal("meaning.failed").with("because", err.to_string()))?;
    println!("{text}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seeded_set_is_the_four_kinds_and_the_queries_point_at_it() {
        let all = records(FULL_PER_KIND);
        assert_eq!(all.len(), 2_000);
        for kind in ["partner:", "product:", "sample:", "article:"] {
            assert_eq!(
                all.iter()
                    .filter(|record| record.id.starts_with(kind))
                    .count(),
                500,
                "{kind}"
            );
        }
        let quick = records(QUICK_PER_KIND);
        assert_eq!(quick.len(), 500);
        for kind in ["partner:", "product:", "sample:", "article:"] {
            assert_eq!(
                quick
                    .iter()
                    .filter(|record| record.id.starts_with(kind))
                    .count(),
                125,
                "{kind}"
            );
        }
        let pairs = record_pairs();
        assert_eq!(pairs.len(), 100);
        for pair in &pairs {
            assert!(
                all.iter().any(|record| record.id == pair.record),
                "{} names a record that is not there",
                pair.record
            );
            assert!(!pair.query.trim().is_empty());
        }
        assert_eq!(all, records(FULL_PER_KIND), "the set is not the same twice");
        assert_eq!(
            sampled(&pairs, QUICK_PAIRS).len(),
            QUICK_PAIRS,
            "a quick run asks its twenty record pairs"
        );
        assert_eq!(
            sampled(&help_pairs(), QUICK_PAIRS).len(),
            QUICK_PAIRS,
            "a quick run asks its twenty help pairs"
        );
    }

    #[test]
    fn a_rank_counts_from_one_and_mrr_falls_with_it() {
        // A hand-made ranking: six records in the order search showed them.
        let ranking = ["a", "b", "c", "d", "e", "f"];
        let ranks = [
            rank_of(ranking.iter().copied(), "c"),
            rank_of(ranking.iter().copied(), "e"),
            rank_of(ranking.iter().copied(), "f"),
            rank_of(ranking.iter().copied(), "z"),
        ];
        assert_eq!(ranks, [Some(3), Some(5), Some(6), None]);
        // Two of four are in the first five; the third sits at six, so it
        // counts for recall@5 not at all, but still for MRR (1/6).
        let (recall, mrr) = recall_and_mrr(&ranks, 5);
        assert_eq!(recall, 0.5);
        let expected = (1.0 / 3.0 + 1.0 / 5.0 + 1.0 / 6.0) / 4.0;
        assert!((mrr - expected).abs() < 1e-12, "MRR was {mrr}");
    }
}
