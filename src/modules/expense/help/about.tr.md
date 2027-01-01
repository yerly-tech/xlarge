+++
id = "expense.about"
module = "expense"
lang = "tr"
title = "Masraflar: fişleriyle beyanlar, bir başkası onaylar, ödenir"
screens = ["expense.list", "expense.review", "expense.claim", "expense.line", "expense.categories", "expense.category"]
asks = ["taksi ve otel masrafımı beyan etmek", "kendi beyanımı neden onaylayamıyorum", "fişi benim yerime oku", "masraf hangi hesaba gider"]
+++
Masraf beyanı, bir ayda işletme için kendi cebinizden ödediklerinizi geri istemenizdir: her masraf bir gün, bir tür, KDV'siyle ödenen tutar, bir not ve fiştir. Her şirket kendi serisinden MSR-2026-0001 gibi numaralar; beyan taslaktan onay beklemeye, sonra onaylandıya, sonra ödendiye geçer.

## Nasıl yapılır
1. **Hesap** grubundan **Masraflarım**'ı açın ve **Yeni beyan**'a basın. **Ne için** ve **Ay** yazın, **Yeni beyan**'a basın.
2. Beyanın ekranında **Masraf ekle**'ye basın: **Gün**, **Tür**, KDV dahil **Ödenen tutar**, **KDV** oranı, **Not** ve **Fiş**'in fotoğrafı ya da PDF'i. Kaç masraf varsa ekleyin.
3. Çalışma alanınızın kendi asistanı varsa **Fiş oku** ile fişin fotoğrafını yükleyin. **Fişten okundu** işaretli masrafı kontrol edin. Tarih okunamazsa bugünün tarihi yazılır. KDV boş kalabilir. Masrafı değiştirince işaret kalkar.
4. **Gönder**'e basın. Bundan sonra masrafları değişmez ve yöneticilere haber verilir.
5. Bir yönetici ya da sahip **Ticari** gruptan **Masraf beyanları**'nı açar, beyanı açar ve **Onayla**'ya basar ya da **Neden** yazarak **Geri gönder**'e basar. Geri gönderilen beyan yeniden taslaktır: düzeltip yeniden gönderin.
6. Para ödenince **Ödendi olarak kaydet**'e basar ve ödendiği hesabı yazar: kasa için 100, banka için 102.

## Bilmekte yarar var
- Kimse kendi beyanını onaylayamaz; yönetici ya da sahip de olsa onayı bir başkası verir.
- Onaylanınca her türün masrafları kendi hesabına (sahip ya da yönetici **Masraf türleri**'nde değiştirmedikçe 770), KDV 191'e, size borç 335'e gider. Ödenince 335, ödendiği hesaba karşı kapanır. Kayıtlar yevmiyeye gecenin muhasebeleştirmesiyle geçer.
- Buradan para ödenmez: **Ödendi olarak kaydet**, işletmenin bankadan ya da nakit ödediğini söyler.
- Bir beyan hiç silinmez, ödenmiş olan olduğu gibi kalır. Bir masrafın notu sizindir; hesabınız silinirse onunla gider.
- Sahip ya da yönetici, onaylanan veya ödenen beyanda **Müşteriye yeniden faturala** düğmesini görür. Masraflar siparişe veya faturaya aktarılınca düğme kaybolur. Önce her masraf türünde **Yeniden fatura ürünü** alanına ürün kodunu yazın. Her masraf için KDV hariç tutar ve ürünün satış KDV'si kullanılır. Müşteri kodunu girin. XL masrafları henüz faturalanmamış onaylı siparişe ekler. Birden çok sipariş uygunsa sipariş numarasını da girin. KDV yanlışsa faturayı kesmeden önce sipariş satırında düzeltin. Böyle bir sipariş yoksa XL taslak fatura açar. Aynı beyan ikinci kez faturalanamaz.
- Beyanda onay tarihinin yanında muhasebe kayıt tarihini de görürsünüz. Masraf ve KDV, onay tarihi ile beyanın ait olduğu ayın son gününden hangisi daha erkense o güne kaydedilir. Ay kapalıysa onay tarihi kullanılır.
- Taslak masraf beyanını başka bir yıla taşırsanız beyan o yılın sırasından yeni bir numara alır. Eski numara tekrar kullanılmaz.
