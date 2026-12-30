+++
id = "manufacturing.planning"
module = "manufacturing"
lang = "tr"
title = "Planlama: bitmeden neyin üretileceği ya da alınacağı"
screens = ["manufacturing.planning"]
asks = ["ne sipariş etmeliyiz", "kitten ne kadar üretmeli", "emniyet stoku belirlemek", "bu ürün neden öneriliyor"]
+++
**Planlama** ekranını yöneticiler ve çalışma alanı sahibi açabilir. Eldeki ve yoldaki toplam miktar yeniden sipariş noktasının altına düşünce ne üretileceğini veya alınacağını gösterir.

## Nasıl yapılır
1. Üründe **Stok** altında **Yeniden sipariş noktası**'nı ayarlayın.
2. **Ana iş süreçleri** altında **Planlama**'yı açıp **Planlamayı ayarla**'ya tıklayın. **Emniyet stoku** ve **Parti katı** değerlerini girin. **Üretilir** veya **Alınır** seçin.
3. Planlama açığa emniyet stokunu ekleyip sonucu parti katına yuvarlar. Eldeki ve yoldaki toplam miktar şirketin alt sınırının altındaysa en az üst sınıra ulaşacak kadar önerir. Bu sınırlar henüz ekrandan ayarlanamaz.
4. **Emre ya da talebe çevir**: üretilen ürün ağacına göre taslak üretim emri, alınan ürün malzeme talebi olur. Böylece yolda sayılır ve öneri gider.

## Bilmekte yarar var
- Yoldaki miktar, üretilen ürün için açık üretim emirleri; alınan ürün için açık malzeme talepleri ve satın alma siparişleridir.
- Birden çok şirketi olan çalışma alanında planlama açık olan şirketindir: onun rafları, emirleri ve ayarları. Başka bir şirketi planlamak için o şirketi açın.
- Öneri baktığınızda hesaplanır, hiç saklanmaz; gereği olmayan ürün listede yer almaz.
- Yeniden sipariş noktasına düşen bir ürün yöneticilere bir kez haber verir; ancak noktanın üstüne çıkıp yeniden düşerse bir daha verir.
