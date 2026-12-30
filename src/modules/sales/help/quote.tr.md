+++
id = "sales.quote"
module = "sales"
lang = "tr"
title = "Teklif hazırlamak ve göndermek"
screens = ["sales.quotes", "sales.quote_form", "sales.quote", "sales.quote_line"]
asks = ["Müşteriye fiyat teklifi nasıl hazırlarım?", "Teklifi PDF yapıp müşteriye göndermek", "Gönderilmiş teklifte fiyatı değiştirmek istiyorum"]
+++
Teklif, bir müşteriye ne sunduğunuzu satır satır ve tek bir para biriminde söyler. Taslak olarak hazırlanır, müşteriye ulaştığında gönderildi olarak işaretlenir ve müşterinin cevabı üzerine kaydedilir.

## Nasıl yapılır
1. Menüde **Ticari** altında **Teklifler**'i açın ve **Yeni teklif**'e tıklayın.
2. **Müşteri** (yalnızca tedarikçi olanlar görünmez) seçin; isterseniz **Para birimi**, **Geçerlilik** ve **Not** girin. Para birimi boş kalırsa çalışma alanının kendi para birimi kullanılır. **Kaydet**'e tıklayın; TKF-2026-0001 gibi numaralı bir taslak açılır.
3. **Test paneli ekle**, **Ürün ekle** ya da serbest metin için **Satır ekle** ile satırları ekleyin; miktarı, **Birim fiyat**, **İskonto (%)** ve **KDV** alanlarını doldurun.
4. Bir satırı düzeltmek için üzerine tıklayın; o ekranda **Satırı kaldır** ile silebilirsiniz.
5. **PDF indir** ile teklifi indirip müşteriye iletin, sonra **Gönderildi olarak işaretle**'ye tıklayın.
6. Müşteri cevap verdiğinde **Müşteri kabul etti** ya da **Müşteri reddetti**'ye tıklayıp **Evet, devam et** deyin.

## Bilmeniz gerekenler
- Ürünün ya da test panelinin liste fiyatı varsa ve teklif çalışma alanının kendi para birimindeyse, boş bıraktığınız birim fiyat ve KDV oradan gelir.
- En az bir satır varsa son geçerlilik günü dahil teklifi gönderebilir ve kabulü kaydedebilirsiniz. İstenen ön ödeme sıfırdan büyük olmalıdır. Gönderildikten sonra müşterisi, para birimi, satırları ve notu değişmez.
- İsteğe bağlı bir satır teklifte görünür ve siz ya da müşteri ekleyene kadar toplama girmez. Sipariş için en az bir satır toplama girmelidir ve yalnızca bu satırlar kopyalanır.
- Bir teklif şablonu taslağın satırlarını doldurur. Notu ve geçerlilik gün sayısı, teklifte henüz boşsa yazılır.
- Taslağa yüklenen ek PDF sayfaları, belirlediğiniz sırayla basılı teklifin sonuna eklenir. Gönderilmiş teklif, o anki sayfalarını korur.
- **Revize et** yeni bir taslak açar. Gönderilmiş teklif **Revize edildi** olur. Reddedilmiş teklif **Reddedildi** olarak kalır. Kabul edilmiş teklif revize edilemez.
- Teklif kabul edildiğinde sahip ve yöneticilere haber verilir; **Siparişe çevir** onu bir kez satış siparişine çevirir.
- Bir satış ekibi, lideri ve üyeleriyle birlikte teklife yazılabilir. Teklif ekranı ekibin adını gösterir.
- Bir satırın marjı, net tutarından maliyeti düşülmüş halidir, para biriminin en küçük biriminin tam sayısı olarak. Maliyet yoksa ya da teklif başka bir para birimindeyse marj Bilinmiyor'dur, asla 0 değil. Sıfır, satırın maliyetine satıldığı anlamına gelir.
