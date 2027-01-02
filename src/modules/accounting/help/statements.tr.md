+++
id = "accounting.statements"
module = "accounting"
lang = "tr"
title = "Mizan, bilanço ve cari ekstre almak"
screens = ["accounting.trial_balance", "accounting.balance_sheet", "accounting.income_statement", "accounting.partner_statement"]
asks = ["kâr zarar tablosunu nereden alırım", "müşterinin hesap dökümü", "mizan raporu almak"]
+++
Mizan, bilanço, gelir tablosu ve cari ekstre her açıldıklarında yevmiyeden yeniden hesaplanır. Hiçbiri ayrıca saklanmaz; deftere giren yeni bir kayıt hemen yansır.

## Nasıl yapılır
1. Menüde **Ticari** altında **Mizan**'ı açın. **Başlangıç** ve **Bitiş** günlerini seçip **Göster**'e tıklayın. Bu aralıkta hareket gören her hesabın borcu, alacağı ve bakiyesi listelenir.
2. **Bilanço**'yu açın, **Tarih** seçip **Göster**'e tıklayın. Varlıklar, yükümlülükler ve özkaynaklar o gün itibarıyla, o güne kadarki sonuçla birlikte görünür.
3. **Gelir tablosu**'nda bir tarih aralığı seçin; gelirler, giderler ve net sonuç listelenir.
4. **Cari ekstre**'de **Cari**'yi ve tarih aralığını seçip **Göster**'e tıklayın. Ekstre açılış bakiyesiyle başlar, her hareketten sonraki bakiyeyi gösterir ve kapanış bakiyesiyle biter.

## Bilmeniz gerekenler
- Toplamlar tablonun son satırlarındadır.
- Açılış bakiyesi, seçilen ilk günden önceki hareketlerden hesaplanır.
- Kapanış bakiyesi seçtiğiniz defterdeki son günün bakiyesidir. Carinin kendi ekranında bugünkü VUK bakiyesi görünür.
- Raporlar yalnızca deftere kaydedilmiş belgeleri içerir. Yeni kesilen bir fatura gece kaydedilene kadar burada görünmez; beklemek istemezseniz **Defter denetimi** ekranında **Şimdi kaydet**'e tıklayın.
- XL kullanmaya başlamadan önceki bakiyeler için **İlk bakiyeler**, hesapları kapatırken **Kapanış**, bakiyeleri yeni yıla taşırken **Açılış** seçin. Bilançoda normal kayıtlar ve ilk bakiyeler hesaba katılır. Ters kayıtta asıl kaydın seçimi geçerlidir. Bu yılın sonucunu, kâr dağıtımından sonra geçmiş yıllardan kalan tutardan ayrı görmek için hesap döneminin ilk ayını seçin. İlk aydaki açılış kayıtlarının toplamı önceki hesap döneminin sonundaki bakiyeyle karşılaştırılır. Fark varsa kayıt numaralarının yanında görürsünüz. Varlık ve borç hesapları tek tek, özkaynaklar ise kâr veya zararla birlikte karşılaştırılır. Yıl içinde devraldığınız gelir ve giderler de ilk bakiyelerle birlikte gelir tablosuna girer. Her iki tablonun altında hesaba katılmayan kayıtları numaralarına tıklayarak açabilirsiniz. Yevmiye defterinde, büyük defterde ve mizanda tüm kayıtlar görünür.
- Bilançoda ilk ayı değiştirirseniz seçiminiz bilançoyu açtığınız şirket için kaydedilir. Birden fazla şirketin bilançosunda her şirketin kendi hesap dönemi esas alınır.
- Gelir tablosu, bitiş tarihinin içinde bulunduğu hesap döneminin ilk gününden başlar. Bitiş tarihini değiştirip ya da silip **Göster**’e tıkladığınızda başlangıç tarihi de ona uyar. Kendiniz girdiğiniz başlangıç tarihi, siz silene kadar değişmez.
- İlk ayda birden fazla açılış kaydı varsa bilanço karşılaştırmayı son kayıt da tabloya girdiğinde yapar. Ters kayıtla iptal edilen açılış kayıtları için bilanço beklemez.
- Yıl sonundaki vergi karşılığı için **Kapanış** yerine **Normal kayıt** seçin.
