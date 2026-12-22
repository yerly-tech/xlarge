+++
id = "customer_portal.links"
module = "customer_portal"
lang = "tr"
title = "Müşteriye portal bağlantısı vermek"
screens = ["customer_portal.links"]
asks = ["müşteri raporlarını kendisi görebilsin", "müşteriye online erişim linki göndermek", "müşterinin bağlantısını iptal etmek"]
+++
Bir müşteriye, kendi numunelerini, raporlarını, tekliflerini, faturalarını, siparişlerini ve adreslerini görebileceği bir bağlantı verebilirsiniz. Müşteri yalnız kendine ait olanı görür. Bunu müşteriyle ilgilenen laboratuvar çalışanı yapar. Çalışma alanında portal açıksa müşteri siteden de kayıt olabilir. Yazdığı adrese bir e-posta gider; müşteri, ancak o e-postadaki bağlantıyı açınca oluşur. Formdaki kutu, çalışma alanının gizlilik sayfasına, /privacy adresine bağlanır. O sayfanın metni burada yazılmaz.

## Nasıl yapılır
1. Menüde **Ticari** altında **Müşteri bağlantıları**'nı açın.
2. Üstteki formda **Müşteri**'yi seçin ve **Bağlantı ver**'e basın.
3. Bağlantı formun altında bir kez gösterilir. Kopyalayıp müşteriye gönderin.
4. Bir bağlantıyı kapatmak için alttaki formda **Müşteri**'yi seçin ve **Bağlantıyı geri al**'a basın.
5. Tabloda her bağlantının **Veren**, **Verildi**, **Geçerlilik sonu**, **Geri alındı** ve **Son açılış** bilgileri görünür.

## Bilmeniz gerekenler
- Müşteri **PDF olarak indir** seçeneğiyle raporun en son yayımlanan sürümünü, laboratuvarın yayımladığı dosyanın aynısı olarak alır. Dosya adında rapor numarası ve revizyon numarası yer alır. Henüz rapor yayımlanmadıysa numune sayfasında bunu belirten bir mesaj görünür.
- Hesabım, müşterinin siparişlerini ve her birinin gönderilip gönderilmediğini, bir de adreslerini listeler. Müşteri adres ekleyebilir, birini değiştirebilir ve birini varsayılan yapabilir. Teklifler ve faturalar kendi sayfalarında kalır.
- Bağlantı yalnız bir kez gösterilir, sonra yeniden gösterilemez. Kaybolursa yeni bir bağlantı verin.
- Her müşterinin tek bir geçerli bağlantısı olur. Yenisi verildiğinde eskisi geri alınır ve onunla açılmış sayfalar kapanır.
- Bağlantı doksan gün geçerlidir; sonra yenisini verin.
- Geri alınan bağlantı tabloda kalır, silinmez.
- Bağlantıyla açılan sayfa sekiz saat açık kalır ve laboratuvarın başka hiçbir ekranını göstermez.
- Bağlantı vermek ve geri almak için müşterilere portal bağlantısı verme yetkisi gerekir.
- Müşteriyle paylaşılan bir proje, görevlerini ve kaçının bittiğini gösterir. Saat ücreti ve yazılan saatler o sayfada durmaz.
- Müşteri portalı ya da Cariler yalnızca okunur durumdayken siteden kimse kayıt olamaz ve e-posta gönderilmez. Daha önce gönderilmiş bir bağlantı kullanılmış sayılmaz: uygulama yeniden açılınca, bir günlük süresi içinde yine çalışır.
