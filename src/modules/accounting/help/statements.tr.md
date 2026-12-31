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
- Yevmiye kaydı girerken yalnızca kapanış ve açılış kayıtları için **Yıl sonu** alanından seçim yapın. Bu kayıtlar defterde ve mizanda görünür, bilançoya ve gelir tablosuna girmez. Bilançoda bu yılın sonucu ile geçmiş yılların sonucu ayrı gösterilir.
