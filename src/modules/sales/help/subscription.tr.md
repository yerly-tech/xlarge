+++
id = "sales.subscription"
module = "sales"
lang = "tr"
title = "Abonelik başlatmak"
screens = ["sales.subscriptions", "sales.subscription"]
asks = ["Her ay aynı ürünü alan müşteri için düzenli satış", "Aylık tekrarlayan sipariş nasıl ayarlanır?", "Müşterinin aylık anlaşmasını sonlandırmak"]
+++
Abonelik, bir müşterinin bir ürünü belirli bir fiyattan her ay ya da her yıl almasıdır. Abonelik aktif olduğu sürece her dönemin satış siparişi kendiliğinden taslak olarak yazılır.

## Nasıl yapılır
1. Menüde **Ticari** altında **Abonelikler**'i açın ve **Yeni abonelik**'e tıklayın.
2. **Müşteri** (yalnızca tedarikçi olanlar görünmez), **Ürün** ve **Miktar** seçin; **Birim fiyat** ve **KDV** girin.
3. **Her** alanında **Ay** ya da **Yıl** seçin, **İlk gün**'ü girin ve **Yeni abonelik**'e tıklayın. ABO-2026-0001 gibi numaralı bir taslak oluşur.
4. Aboneliği listeden açın ve **Başlat**'a tıklayın.
5. Bir dönemin siparişini gününü beklemeden yazmak için **Sıradaki siparişi şimdi yaz**'a tıklayın.
6. Abonelik sona erdiğinde **Aboneliği iptal et**'e tıklayın.

## Bilmeniz gerekenler
- Günü gelen dönemler saatte bir kontrol edilir ve siparişleri taslak olarak yazılır. Fiyatı ve KDV'yi kontrol edip siparişi siz onaylarsınız.
- Bir aboneliğin siparişi yazılamazsa, örneğin KDV oranı kaldırıldıysa, o abonelik atlanır ve diğerleri yazılmaya devam eder. Atlanan abonelik her saat yeniden denenir; neden giderilince siparişi yazılır.
- Her dönem için yalnızca bir sipariş yazılır; abonelik ekranı yazılan siparişleri dönemleriyle listeler.
- Abonelik açıkken **Miktar**, **Birim fiyat**, **Her** ve **Not** değerlerinin üzerine tıklayarak değiştirebilirsiniz.
- İptal edilen abonelik artık değişmez ve sipariş yazmaz; gerekirse yenisini başlatın.
- Liste, aktif aboneliklerin getirdiğini **Aylık tekrarlayan gelir** olarak gösterir; yıllık abonelik on ikide biriyle sayılır.
