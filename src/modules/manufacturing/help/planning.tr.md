+++
id = "manufacturing.planning"
module = "manufacturing"
lang = "tr"
title = "Planlama: bitmeden neyin üretileceği ya da alınacağı"
screens = ["manufacturing.planning"]
asks = ["ne sipariş etmeliyiz", "kitten ne kadar üretmeli", "emniyet stoku belirlemek", "bu ürün neden öneriliyor"]
+++
**Planlama**, yeniden sipariş noktası olan her ürüne bakar ve şimdi neyin üretileceğini ya da alınacağını söyler: eldeki ve yoldaki miktarı noktanın altında olanlar.

## Nasıl yapılır
1. Ürünün stok kartında **yeniden sipariş noktası**'nı verin.
2. **Ana iş süreçleri** grubundan **Planlama**'da bir ürün için **Planlamayı ayarla**: noktanın üstündeki **Emniyet stoku**, önerinin yukarı yuvarlandığı **Parti katı**, ve **Üretilir** mi **Alınır** mı (aksini söylemedikçe etkin ürün ağacı olan üretilir).
3. Öneriler, noktanın altındaki her ürünü hesabıyla listeler: eldeki, yoldaki, nokta, gereken (nokta artı emniyet, eksi eldeki ve yoldaki) ve önerilen (gerekenin kata yuvarlanmışı).
4. **Emre ya da talebe çevir**: üretilen ürün ağacına göre taslak üretim emri, alınan ürün malzeme talebi olur. Böylece yolda sayılır ve öneri gider.

## Bilmekte yarar var
- Yoldaki miktar, üretilen ürün için açık üretim emirleri; alınan ürün için açık malzeme talepleri ve satın alma siparişleridir.
- Birden çok şirketi olan çalışma alanında planlama açık olan şirketindir: onun rafları, emirleri ve ayarları. Başka bir şirketi planlamak için o şirketi açın.
- Öneri baktığınızda hesaplanır, hiç saklanmaz; gereği olmayan ürün listede yer almaz.
- Yeniden sipariş noktasına düşen bir ürün yöneticilere bir kez haber verir; ancak noktanın üstüne çıkıp yeniden düşerse bir daha verir.
