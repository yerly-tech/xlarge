+++
id = "website.about"
module = "website"
lang = "tr"
title = "Site ne işe yarar"
screens = ["website.list"]
asks = ["site ne işe yarar", "sayfa nasıl yayımlanır"]
+++
Site, bir yabancının çalışma alanının site adresinde okuduğu sayfalardır. Bir sayfanın adresi, başlığı ve yayımlı anahtarı vardır. Yayımlanana kadar sitede, site haritasında ve robots.txt içinde yoktur. Sayfayı kaldırmak onu arşivler; silinmez.

Bir üyenin herkese açık profili /members ve kimliğindedir. Adını, resmini, katıldığı günü, karma puanını ve rozetlerini gösterir. Sitede ancak o üye açarsa durur.

Blok düzenleyici bir formdur. Her blok yukarı veya aşağı taşınır ya da kaldırılır. Bir imleç bloğu yeni bir yere sürükler ya da paletten bir türü sayfaya bırakır. Yukarı ve aşağı düğmeleri ile tür listesi aynı işi yapar. Yeni bir blok, sitenin zaten çizdiği türlerden biridir. Önizleme aynı sayfadır. Kaydetmek, sayfanın çizildiği blokları yazar. Bırakmak kaydetmez.

Form bloğu iletişim formudur. Bu sunucunun denetlediği küçük bir toplam sorar. Sayfa dışarıdan betik yüklemez.

Mağaza, yayımlı bir ürünü görselleri ve web kategorisiyle listeler. Taslak listede ve kendi sayfasında yoktur. Ürün sayfası, ürünün web sitesi açıklamasını, görsel galerisini ve alternatif ile aksesuar ürünlerini de gösterir. Boş bir galeri bir şey göstermez. Liste bir özellik değerine göre süzülür: `/shop?a=<değer>` adresi, canlı bir varyantın adı geçen her değeri taşıdığı ürünü tutar. Yalnızca varsayılan varyantı olan ürün, bir değer seçilene kadar listede kalır.

Yayımlı bir teslimat yöntemi ürün sayfasındadır. Ücreti ağırlığa, tutara veya sabit bir ücrete göredir ve para biriminin en küçük biriminin (kuruş, yen, fils) tam sayısıdır. O sayfadan sipariş verilmez.

Sepet /shop/cart adresindedir. Ziyaretçinin sepeti bir çerezdedir ve hesap gerekmez. Oturum açmış müşterinin kendi sepeti vardır; oturum açınca ziyaretçinin sepeti ona katılır. Müşteri teslimat adresini ve teslimat yöntemini yazar. Ücret tek bir kuraldır: tutar bandı mallar ona ulaşınca, yoksa ağırlık bandı, o da yoksa sabit ücret. Ödemeden önce müşteri iki kutuyu işaretler. Biri mesafeli satış sözleşmesine, biri ön bilgilendirme formuna bağlanır; ikisi de bu sitenin yayımlı sayfalarıdır. Sipariş bir kez yazılır: ödeme bitince ya da havale seçilince. E-posta bırakıp teklif isteyen birinin sepeti, çalışma alanının bekleyişi kadar (değiştirilmezse dört saat) durursa bir kez hatırlatılır.

Bir teslimat yöntemi teslim noktaları adlandırabilir: bir yer, bir şehir ve bir adres. Yayımlı bir yöntemin yayımlı noktası ürün sayfasındadır. Seçmek, teslim alınacak siparişi adlandırır. Sipariş yeri gösterir. Sayfadan ödeme yapılmaz.

Giriş yapmış bir portal müşterisi yayımlı bir ürünü istek listesine kaydedebilir. Liste yalnız onundur. Bir yabancı ve bir personel oturumu onu görmez. Müşteri, kaydettiği ürün stoğa girince haber verilmesini isteyebilir ve ürün gelince bir posta alır.

Fiyatı olan yayımlı bir liste ürün beslemesindedir, XML ve CSV olarak. Ürün sayfası bu fiyatı göstermez.

Yayımlı bir forum soruları listeler. Bir portal müşterisi sorar, yanıtlar, bir kez oy verir ve bir yanıtı kabul eder. Gizlenen bir soru ya da yanıt sayfada yoktur. Bir soru en çok beş etiket taşır ve pano bir etiketle süzülür. Karma, kabul edilen yanıtları ve oyları sayar; müşteri kendi puanını okur.

Yayımlı bir iş ilanı işler sayfasındadır. Ziyaretçi adıyla başvurur; e-posta, telefon, not ve özgeçmiş ekleyebilir. Özgeçmiş en çok 2 MB'lık bir PDF ya da DOCX'tir ve adayla birlikte saklanır. Başvuru, ilanın adlandırdığı açılışın adayı olur. Taslak sayfada yoktur.

Listelenen bir bayinin sayfası vardır: adı, şehri ve seviyesi. Liste şehre göre süzülür ve haritası yoktur. Listelenmeyen bayi orada yoktur. Sayfada fiyat yoktur.

Bir posta şablonu, bir sayfayla aynı blokların listesidir. Önizleme postaya uygun HTML'dir: betik ve form yoktur. Kaydetmek şablonu tutar. Ondan bir şey gönderilmez.

Bir abone bloğu e-posta ister. Adres, kişi postadaki onay bağlantısını gönderene kadar bekler. Postada durdurma bağlantısı da vardır. Satır kaynağı ve, onaydan sonra, zamanı tutar. Ödeme yoktur.

Yayımlı bir ürünün ve yayımlı bir yazının paylaşılır bir kartı vardır: adın SVG resmi. Fiyat yoktur. Taslağın kartı yoktur.

Blog yayımlı yazıları tarihi ve etiketleriyle listeler; RSS ve Atom beslemesi vardır. Bir yorum, biri onaylayana kadar görünmez.
