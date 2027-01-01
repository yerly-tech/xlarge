+++
id = "purchase.rfq"
module = "purchase"
lang = "tr"
title = "Birkaç tedarikçiden fiyat istemek ve birini seçmek"
screens = ["purchase.rfqs", "purchase.rfq", "purchase.rfq_quote"]
asks = ["Tedarikçilerin fiyatlarını nasıl karşılaştırırım?", "Birkaç tedarikçiden nasıl teklif isterim?", "En iyi teklifi nasıl seçip sipariş veririm?", "Seçtiğim teklifi değiştirebilir miyim?"]
+++
Teklif talebiyle birkaç tedarikçiden aynı mallar için fiyat istersiniz. Teklifleri yan yana karşılaştırın, birini seçin ve o tekliften satın alma siparişi açın.

## Nasıl yapılır
1. Menüde **Ticari** altında **Teklif talepleri**'ni açın ve **Yeni teklif talebi**'ne tıklayın.
2. Ürünü seçip miktarı girin. İsterseniz birimi, para birimini ve ürünün gerektiği günü belirtin, bir de not ekleyin. Tekrar **Yeni teklif talebi**’ne tıklayın. Bir taslak açılır.
3. Bir ürün daha için **Satır ekle**'ye tıklayıp **Ürün**, **Miktar** ve **Birim**'i girin.
4. **Tekliflere aç**'a tıklayın. Bir tedarikçinin görmesini isterseniz **Talebi e-posta ile gönder**'e tıklayın, e-posta adresi olanlar arasından **Tedarikçi**'yi seçin ve her yeni tedarikçi için yeniden gönderin.
5. **Teklif ekle**'ye tıklayıp **Tedarikçi**'yi seçin. İlk ürünün fiyatını **Birim fiyat** alanına, diğerlerinin birim fiyatını kendi adlarının altına yazın. İsterseniz iskonto oranını ve teslim süresini girip bir not ekleyin. Yeniden **Teklif ekle**'ye tıklayın. **Satır satır** bölümünde her ürün için **En ucuz** teklif işaretlenir.
6. Bir teklife tıklayın, sonra **Bu teklifi seç**'e tıklayın. Talep **Verildi** olur ve teklif **Seçilen** olarak görünür.
7. Üründe veya kategorisinde geçerli bir alış KDV oranı yoksa siparişi açmadan önce KDV oranını seçin. Talebe dönüp **Satın alma siparişi aç**'a tıklayın. Seçilen tedarikçi için bir satın alma siparişi taslağı açılır; notunda talebin numarası yazar.
8. Artık gerekmeyen bir talep **Kapat** ile kapatılır.

## Bilmeniz gerekenler
- Liste en yeniden başlar ve **Kapalı** olanları göstermez. Onları görmek için bir **Durum** seçin (**Taslak**, **Tekliflere açık**, **Verildi**, **Kapalı** ya da **Hepsi**) ve **Göster**'e tıklayın.
- Ek satırlar yalnız talep taslakken eklenir.
- Yalnız **Tekliflere açık** durumunda teklif ekleyebilirsiniz. Fiyat ve gün sayısı eksi olamaz.
- Satın alma siparişi açılmadıkça ilk teklifin yerine başka bir teklif seçilebilir; seçim o zaman ona geçer. Sipariş açıldıktan sonra seçim değişmez. Hiçbir teklif seçilmeden sipariş istenirse reddedilir.
- Teklifte başlangıçta talebin para birimi kullanılır. Tedarikçi başka bir para birimiyle fiyat verdiyse teklifte onu seçin. Sipariş o para birimiyle açılır. İskontolu fiyatlar o gün geçerli olan kurlarla çalışma alanının para birimine çevrilerek karşılaştırılır. Kur eksikse en ucuz teklif işaretlenmez. Fiyatı boş bırakırsanız sipariş miktarı önce ürünün kendi birimine çevrilir. Bu miktara uygun liste fiyatı siparişteki birime göre hesaplanır. Teklifteki iskonto liste fiyatına da uygulanır. Bu satırlar taslakta işaretlenir. Ürün ücretsizse fiyatına sıfır yazın. Tedarikçinin listesinde de fiyat yoksa siparişi oluşturmadan önce listeye fiyat ekleyin.
- Teklif talebi saklanır, silinmez. Bunun yerine kapatılır. Kapalı talep yeni teklif almaz ve yeniden açılamaz.
- **Talebi e-posta ile gönder** yalnız talep **Tekliflere açık** iken çalışır.
- Siz bakarken başkası talebi değiştirdiyse yeniden açmanız söylenir.
- Ekranları görmek satın almayı okuma iznini; yazmak, açmak, teklif eklemek, seçmek, sipariş açmak ve kapatmak satın almada yazma iznini ister.
- Talep, yazıldığı şirketindir. Başka bir şirket onu listelemez ve açamaz.
