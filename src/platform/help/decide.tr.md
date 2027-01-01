+++
id = "approvals.decide"
module = "approvals"
lang = "tr"
title = "Onay vermek ve devretmek"
screens = ["approvals.waiting", "approvals.decide_form", "approvals.delegations"]
asks = ["onay bekleyen işleri nerede görürüm", "izne çıkarken onay yetkimi başkasına vermek", "kendi talebimi neden onaylayamıyorum"]
+++
Bazı işler başkasının onayını bekler: bir tutarın üstündeki bir sipariş, bir sayım farkı gibi. **Onaylar** ekranı kararınızı bekleyenleri gösterir.

## Nasıl yapılır
1. Menüde **Ana iş süreçleri** grubundan **Onaylar**'ı açın.
2. Listede **Konu**, **İsteyen** ve **Gereken** rolü görürsünüz. Bir satırı açın.
3. **Karar** alanında onaylayın ya da reddedin ve **Karar ver** deyin.
4. İzne çıkacaksanız **Onay devirleri** ekranında **Onay yetkimi devret** ile yetkinizi belirli günler için bir başkasına verin; **Şimdi bitir** ile erken bitirin.

## Bilmeniz gerekenler
- Kendi isteğiniz hakkında karar veremezsiniz. Bir işleminiz otomatik olarak onay isteği oluşturursa kartta adınız görünür ve kararı başkası verir. Çalışma alanında yalnızca siz oturum açabiliyorsanız sistemin oluşturduğu istekler hakkında karar verebilirsiniz.
- Kimsenin başlatmadığı işler kartta “Otomatik istek” olarak görünür. Güncellemeden önce kaydedilen kuralları ve betik aboneliklerini kimin istediği bilinmiyor.
- Hangi tutardan sonra onay gerektiğini **Onay kademeleri** ekranında sahip belirler. Bir kademe, derlemenin herhangi bir yazmasını da konu alabilir ve ilk adımını bir **kural tablosu**ndan okuyabilir.
- Onay ve red kararları denetim günlüğünde kimin verdiğiyle birlikte kalır.
- Stok çıkışı da bir onayı bekleyebilir: **Onay kademeleri** ekranında **Stok çıkışı**na, onay gereken miktardan başlayan bir kademe verin. Altında ve kademe yokken stok hemen çıkar.
