+++
id = "workspace.subscription"
module = "workspace"
lang = "tr"
title = "Barındırılan çalışma alanı için ödeme"
screens = ["workspace.subscription"]
asks = ["nasıl öderim", "kartla öde", "havale ile öde", "IBAN nedir", "KDV hariç", "üç ay", "bir yıl"]
+++
Sahip, bu çalışma alanının kullandığı uygulamalar için öder. Bir ay iyzico sayfasında kartla ödenir. Üç ay ve bir yıl havale ile ödenir, daha ucuz: üç ay iki buçuk, bir yıl dokuz tutar. Tutarlar KDV hariçtir.

## Nasıl yapılır
1. Menüde **Sistem** altında **Abonelik**'i açın. Her uygulama, aylık ücreti, tavan ve o aydan türeyen üç ay ile yıl görünür.
2. **Siparişi onayla ve öde** bir ayı kartla öder. Düğme, alınanlar, KDV dahil toplam, kartla ödendiği, kendiliğinden yenilenmediği ve cayma hakkının olmadığı yazılmadan çalışmaz. Ön bilgilendirme, mesafeli sözleşme ve cayma bildirimi ayrı ayrı işaretlenir. Kart iyzico sayfasına yazılır, buraya gelmez. Ödeme olursa ödendiği gün bir ay ileri gider.
3. **Havale talimatını al** üç ay ya da bir yıldır. Aynı blok ve aynı üç kutu önce gelir. Sonra referansı, IBAN'ı ve hesap sahibinin adını, tutarı ve KDV dahil toplamı gösterir. Açıklamaya referans kodunu yazın. İstek beklerken bunlar ekranda kalır. İstek yedi gün geçerlidir.
4. Ekip havaleyi konsolundan alınan olarak işaretler. Aynı adım ödendiği günü ileri alır.

## Bilmeniz gerekenler
- Kartla yalnız lira ödenir. Fiyat dolar ya da avro ise kart sunulmaz: üç ayı ya da yılı havaleyle ödeyin.
- Kartla ödeyen ve havale isteyen yalnız sahibidir. Yönetici fiyatları görür, ödemez.
- Yedi günde gelmeyen havale düşer. Çalışma alanı elindeki günü korur.
- IBAN gösterilmeden önce denetlenir: sunucu yalnız geçerli bir IBAN gösterir, yanlış yazılmış olanı asla. Bekleyen havale isteği, ekibin hesabı değişse bile gösterdiği IBAN'ı ve hesap sahibinin adını korur.
- Kendiliğinden çekim yoktur. Saklanan kart yoktur.
- Kendi sunucunuzda abonelik yoktur, ödenecek bir şey yoktur.
