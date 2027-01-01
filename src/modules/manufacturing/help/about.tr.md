+++
id = "manufacturing.about"
module = "manufacturing"
lang = "tr"
title = "Ürün ağaçları ve üretim emirleri"
screens = ["manufacturing.bills", "manufacturing.bill", "manufacturing.orders", "manufacturing.order", "manufacturing.centres", "manufacturing.procedures", "manufacturing.procedure", "manufacturing.batches", "manufacturing.batch"]
asks = ["Bir ürünün nelerden yapıldığını nasıl tanımlarım?", "Bileşenlerden nasıl mal üretirim?", "Bir üretim emri neye mal olur?", "Emri neden tamamlayamıyorum?"]
+++
Ürün ağacı bir ürünün nelerden ve nasıl yapıldığını söyler: belli sayıda veren bir parti için bileşenlerini ve her biri bir iş merkezinde belli dakika süren operasyonlarını. Üretim emri, ürünü ağacına göre belli sayıda üretir.

## Kurmak
İş merkezlerini ve ürün ağaçlarını yönetici veya çalışma alanı sahibi kurar. Üretim emirlerini de onlar açar, onaylar, böler, birleştirir veya iptal eder.
1. Menüde **Ana iş süreçleri** altında **İş merkezleri**'ni açın ve her birini saatlik maliyetiyle ekleyin.
2. **Ürün ağaçları**'nı açın, **Yeni ürün ağacı**'na tıklayın; ürünün kodunu, bir ad ve **Bir parti verir** miktarını yazın.
3. Ağacın ekranında **Bileşen ekle** ile kodunu ve **Bir parti kullanır** miktarını, **Operasyon ekle** ile bir iş merkezini ve dakikasını yazın.

## Üretmek
1. Raf varsa etkin ağaçta **Üretim emri aç**'a miktarla tıklayın. Emir taslaktır.
2. Bileşeni olan ve set olmayan bir ağaçta **Onayla**, ağacı miktara göre ölçekleyerek emre kopyalar. Ağacı sonra değiştirmek onaylı emri değiştirmez.
3. **Başla**, sonra **Tamamla**. Partiyle tutulan bir bileşen için hangi partiden geldiğini KOD=PARTİ diye yazın; raftaki partiler son kullanma tarihi en yakın önce gösterilir. Varsa **Fire**'yi yazın.

## Bilmekte yarar var
- Tamamlamak bileşenleri emrin stok yerinden düşer, üretilen malı oraya koyar; ürün partiyle tutuluyorsa kendi partisinde, maliyetiyle: bileşenlerin ortalaması artı operasyonların dakikaları kendi merkezlerinin maliyetiyle.
- Muhasebeye operasyonların eklediği bildirilir. Rafta olmayan bir bileşen tamamlamayı reddettirir ve hiçbir şey hareket etmez.
- Bitmiş bir emir bir kez **sökülebilir**. Üretilen mal raftan çıkar, bileşenler kullanıldıkları partilerle rafa döner. Operasyonların muhasebe kaydı aynı tutarla bir kez tersine yazılır. Bileşen hareketleri tutar taşımaz. Yan ürünler yerinde kalır.
- Taslağı ikiye ayırmak için **Böl**'ü, aynı ürün ağacı ve raftaki diğer taslağı numarasıyla seçip birleştirmek için **Birleştir**'i kullanın. Emir, her bileşenden rafta ne kadar olduğunu gösterir.
- Ürünün ekranı, onu üreten ve onu kullanan ürün ağaçlarını gösterir.
- Raf kuralı uygulanırken üretimde kullanılan parçalar, sökümde ise bitmiş ürün raftan alındıktan sonra geriye ne kaldığına bakılır. Üretim tamamlanırken ana ürünle yan ürünler, üretim emri sökülürken de rafa dönen parçalar birlikte değerlendirilir. Raf uygun değilse emir ve stoklar değişmez.
- İki üretim emrinde aynı ürün için aynı parti kodunu kullanabilirsiniz. Her emrin miktarı ve maliyeti o partiye ayrı ayrı eklenir. Mevcut bir partiye ürün eklediğinizde partinin son kullanma tarihi değişmez. Farklı bir tarih girdiyseniz veya parti karantinadaysa ya da geri çağrıldıysa ekranda bir uyarı görürsünüz.

## Parti kaydı
Parti prosedürü numaralı adımlardan oluşur. İlk adımdan sonra yayınlayabilirsiniz. Yayınlayınca yeni adım almaz. **Parti kayıtları**'nda bir üretim emrinin koduna karşı kayıt açılır: adımlar kopyalanır, prosedürün kodu ve sürümü kayıtta kalır. Adımı numarasına ve talimatına göre seçip ölçümü girin. Kayıtlı adımı yalnızca başka biri doğrulayabilir. Doğrulanan adım olduğu gibi kalır. Bitirme düğmesi her zorunlu adımın sayısı yazılınca görünür. Kayıt silinmez.
