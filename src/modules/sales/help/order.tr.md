+++
id = "sales.order"
module = "sales"
lang = "tr"
title = "Satış siparişi yazmak ve onaylamak"
screens = ["sales.orders", "sales.order_form", "sales.order", "sales.order_line"]
asks = ["Müşteri siparişi nasıl girilir?", "Kabul edilen tekliften sipariş oluşturmak", "Müşterinin vazgeçtiği siparişi iptal etmek"]
+++
Satış siparişi, müşterinin teslim edilmesini istediği şeyleri tutar. Kabul edilmiş bir tekliften ya da doğrudan yazılır; onaylandığında stok, raflardaki malı bu sipariş için ayırır.

## Nasıl yapılır
1. Kabul edilmiş teklifte en az bir satır toplama giriyorsa bu satırları kopyalamak için **Siparişe çevir**'e tıklayın.
2. Ya da menüde **Ticari** altında **Satış siparişleri**'ni açın, **Yeni sipariş**'e tıklayın, **Müşteri** (yalnızca tedarikçi olanlar görünmez) seçin ve **Kaydet**'e basın. SIP-2026-0001 gibi numaralı bir taslak açılır.
3. Taslağa **Test paneli ekle**, **Ürün ekle** ya da **Satır ekle** ile satır ekleyin.
4. Gerekirse **Müşteri**, **Para birimi**, **Not** ya da **Satışçı** değerinin üzerine tıklayıp düzeltin.
5. Sipariş hazır olduğunda **Onayla**'ya tıklayın.
6. Vazgeçilen sipariş için **Siparişi iptal et**'e tıklayın.

## Bilmeniz gerekenler
- İlk satırı ekleyince onay düğmesi görünür. Onaydan sonra ekrandan satır ekleyemezsiniz. Fatura oluşana kadar bir satırı açıp **KDV**’yi değiştirebilirsiniz. İptal edilen sipariş değiştirilemez.
- Onaylanınca stoklu ürünler için raflarda boşta olan kadar mal ayrılır; stok yetmese de onay reddedilmez. Ayrılan ve sevk edilen, siparişin **Ayrılan ve sevk edilen** kartında görünür.
- Malı sevk edilmiş sipariş iptal edilemez. İptal edilen siparişin ayırdığı mal rafta serbest kalır.
- Bir teklif yalnızca bir kez siparişe çevrilir.
- **Satışçı** siparişi yazan kişidir ve taslakta değiştirilebilir. **Satış performansı** ekranı onaylanan siparişleri satışçıya göre sayar.
- Teklife yazılmış satış ekibi, tekliften yazılan siparişe kopyalanır. Sipariş ekranı ekibin adını gösterir.
- Bir satırın marjı, net tutarından maliyeti düşülmüş halidir, para biriminin en küçük biriminin tam sayısı olarak. Maliyet yoksa ya da sipariş başka bir para birimindeyse marj Bilinmiyor'dur, asla 0 değil. Sıfır, satırın maliyetine satıldığı anlamına gelir.
