+++
id = "uom.add"
module = "uom"
lang = "tr"
title = "Ölçü birimi eklemek"
screens = ["uom.list", "uom.form", "uom.unit"]
asks = ["Koli gibi yeni bir birim nasıl eklenir?", "Gram ile kilogram arasındaki çevrim nereden ayarlanır?", "Litreyi kilograma neden çeviremiyorum?"]
+++
Ölçü birimleri, bir miktarın neyle sayıldığını söyler: kilogram, litre, adet. Çalışma alanı PCS, KG, G, TON, L, ML, M, CM ve H birimleriyle başlar. Kutu ya da µS/cm gibi başka bir birime ihtiyacınız olduğunda yenisini eklersiniz.

## Nasıl yapılır
1. Menüde **Sistem** altında **Birimler**'i açın.
2. **Birim ekle**'ye tıklayın; **Yeni birim** formu açılır.
3. **Kod** yazın (MMOL/L gibi) ve en çok 80 karakterlik bir **Ad** verin.
4. Belgelerde koddan farklı yazılmasını istiyorsanız **Sembol** girin (°C gibi). Sembolü olmayan birim belgelerde koduyla yazılır.
5. **Ölçtüğü** listesinden birimin neyi ölçtüğünü seçin: **Kütle**, **Hacim**, **Adet**, **Derişim** gibi.
6. **Temel birim karşılığı** alanına, bu birimin o türün temel biriminden kaç tane ettiğini yazın: TON için 1000, G için 0.001.
7. **Kaydet**'e tıklayın.

## Bilmeniz gerekenler
- Kod büyük harfle saklanır ve tektir; kg ile KG aynı birimdir.
- Karşılığı 1 olan birim temel birimdir. Her türde yalnız bir temel birim olabilir.
- Karşılık sıfırdan büyük olmalıdır.
- Kaydedildikten sonra yalnızca **Ad** ve **Sembol** değişir; birimin ekranında değerin üzerine tıklayın. Kod, tür ve karşılık sabittir, çünkü kayıtlı miktarlar onlara göre yazılmıştır.
- Farklı türdeki birimler birbirine dönüşmez: litre kilograma çevrilmez. Sıcaklık ve asitlik birimleri aynı türdeki başka bir birime de dönüşmez.
