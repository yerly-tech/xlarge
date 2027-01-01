+++
id = "approvals.decide"
module = "approvals"
lang = "tr"
title = "Onay vermek ve devretmek"
screens = ["approvals.waiting", "approvals.request", "approvals.decide_form", "approvals.delegations"]
asks = ["onay bekleyen işleri nerede görürüm", "izne çıkarken onay yetkimi başkasına vermek", "kendi talebimi neden onaylayamıyorum"]
+++
Bazı işler başkasının onayını bekler: bir tutarın üstündeki bir sipariş, bir sayım farkı gibi. **Onaylar** ekranı kararınızı bekleyenleri gösterir.

## Nasıl yapılır
1. Menüde **Ana iş süreçleri** grubundan **Onaylar**'ı açın.
2. Listede **Konu**, **İsteyen** ve **Gereken** rolü görürsünüz. Bir satırı açın.
3. Talep kartına isterseniz nedenini yazın. Kendi talebiniz için **Geri çek**, başka bir talep için **Reddet** düğmesine basıp işlemi onaylayın. Onay vermek için listeden **Karar ver** ekranını açın, talebi seçip **Onayla** deyin.
4. İzne çıkacaksanız **Onay devirleri** ekranında **Onay yetkimi devret** ile yetkinizi belirli günler için bir başkasına verin; **Şimdi bitir** ile erken bitirin.

## Bilmeniz gerekenler
- Kendi talebinizi onaylayamazsınız. Yaptığınız bir işlem otomatik bir talep oluşturursa kartta kimlerin karar verebileceğini görürsünüz. Her adımda farklı biri karar verir. Bu adımda sizden başka kimse karar veremiyorsa veya diğer kişilerin sonraki adımlarda karar vermesi gerekiyorsa kararı siz verebilirsiniz. Bu istisna karar geçmişine kaydedilir. Kuralı siz yazmış veya betiği siz onaylamış olsanız da başkasının işlemiyle oluşan talep hakkında karar verebilirsiniz.
- Kendi asistanınızın önerisini kabul ettiğinizde veya tek başınıza başlattığınız içe aktarımı tamamladığınızda talebi siz oluşturmuş sayılırsınız.
- Talebi siz başlattıysanız, önceki bir adımda onay verdiyseniz veya kalan adımlardan birinde yetkiniz varsa talep sonuçlanana kadar reddedebilirsiniz. Biri ayrılırsa onay sürecinin devam etmesi için başka birine hangi rolü vermeniz gerektiğini kartta görebilirsiniz.
- Onaylanan işlem için yeniden onay gerekirse aynı istisna, önceki talebi oluşturan veya onaylayan herkes için geçerlidir. Yalnızca bu şirkette ilgili uygulamaya erişebilen, hesabı etkin ve kilitli olmayan kişiler hesaba katılır. Oturum açmadan siteye giren kişi kartta “Web sitesini ziyaret eden biri” olarak görünür.
- Kimsenin başlatmadığı işler kartta “Otomatik talep” olarak görünür. Güncellemeden önce kaydedilen kuralları ve betik aboneliklerini kimin istediği bilinmiyor.
- Hangi tutardan sonra onay gerektiğini **Onay kademeleri** ekranında sahip belirler. Bir kademe, derlemenin herhangi bir yazmasını da konu alabilir ve ilk adımını bir **kural tablosu**ndan okuyabilir.
- Onay ve red kararları denetim günlüğünde kimin verdiğiyle birlikte kalır.
- Stok çıkışı da bir onayı bekleyebilir: **Onay kademeleri** ekranında **Stok çıkışı**na, onay gereken miktardan başlayan bir kademe verin. Altında ve kademe yokken stok hemen çıkar.

Taleplerim bölümünde kendi taleplerinizi ve yaptığınız işlemlerle başlayan talepleri görebilirsiniz. Sonuçlanan talepler 30 gün boyunca listede kalır. Onay bekleyen satırlar varsa içe aktarma ekranından da bu listeye ulaşabilirsiniz.

Kararın gerekçesini talep kartında ve Taleplerim bölümünde görebilirsiniz. Talebiniz reddedilirse gerekçesiyle birlikte size bildirilir. Talebi geri çekerseniz daha önce onay verenlere ve sırada onayı beklenenlere bildirim gider. Satın alma siparişi reddedildiğinde veya geri çekildiğinde yeniden taslak olur. Siparişi taslağa döndürürseniz onay talebi de geri çekilir.
