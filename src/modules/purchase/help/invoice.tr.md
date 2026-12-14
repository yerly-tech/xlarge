+++
id = "purchase.invoice"
module = "purchase"
lang = "tr"
title = "Tedarikçi faturası girmek"
screens = ["purchase.order", "purchase.supplier_invoice", "purchase.payment"]
asks = ["Tedarikçi faturası nasıl girilir?", "Fatura fiyatı siparişten farklı", "Alış KDV'si nereye gider?", "Aynı fatura iki kez girildi", "Tedarikçiye nasıl ödeme yapılır?"]
+++
Tedarikçi faturası, faturaladığı malların satın alma siparişine girilir. Siparişte gelmiş ve daha önce faturalanmamış her şeyi faturalar; KDV'sini ve varsa fiyat farkını deftere bildirir.

## Nasıl yapılır
1. Satın alma siparişini açın. Sipariş için mal geldiyse **Tedarikçi faturasını gir** görünür.
2. Faturanın **numarasını** ve **tarihini** kâğıtta yazdığı gibi girin.
3. Kâğıt siparişle aynıysa **Mal bedeli** ve **KDV** kutularını boş bırakın: gelen mal sipariş fiyatlarıyla, KDV satırların oranlarıyla hesaplanır. Farklıysa kâğıttaki rakamları yazın.
4. Kaydedin. Fatura, siparişte **Tedarikçi faturaları** altında, kabul değerinden farkı ve açık kalanıyla listelenir.
5. Faturanın satırına tıklayın. Açık kalan varken **Ödeme kaydet**'e tıklayın; **Ödeme günü**, **Tutar**, **Nasıl çıktı** (**Nakit**, **Banka havalesi**, **Kart**, **Çek** veya **Diğer**) ve bir **Referans** girin.
6. Kaydedin. Ödeme faturanın altında listelenir. Görmek için ona tıklayın. Bir yönetici veya sahip, yanlış kaydı **Ödemeyi iptal et** ile nedenini yazarak iptal eder; ödeme durur.

## Bilmekte fayda var
- KDV 191 borç, 320 alacak (tedarikçiye borç) olarak kaydedilir. Faturanın kabul değerinin üstünde istediği kısım malın maliyetine (153) ve stok değerine eklenir; altında istediği kısım ikisinden de düşer. Farkın tamamını rafta kalan mal taşır. Rafta mal kalmadıysa ya da ucuz fatura kalan malın değerinden fazlasını düşürüyorsa, artan kısım satılan malın maliyetine (621) gider.
- Bir tedarikçinin fatura numarası, nasıl yazılırsa yazılsın bir kez girilir; faturalanmış mal yeniden faturalanamaz. İki kişi aynı anda girerse biri kalır.
- Başka para birimindeki sipariş, fatura tarihinin kuruyla sizin para biriminize çevrilir.
- Mal kabulü, malları zaten KDV'siz değeriyle deftere koymuştu (153 borç, 320 alacak).
- Fatura girildiği gibi saklanır. Ödeme faturanın para birimindedir, açık kalandan fazla olamaz, değiştirilmez ve silinmez. Nakit 100'e, havale veya kart 102'ye, tedarikçiye verilen çek 103'e kaydedilir. Açık kalan, gösterilirken hesaplanır.
- Bu faturayı adlandıran iade, faturanın kendi fiyatlarıyla ondan düşer.
- Faturaya konan bir ödeme koşulu taksitleri faturanın kendi gününden hesaplar. Her taksit para biriminin en küçük biriminden tam sayıdır; artan, en geç taksite yazılır. Koşul yeniden konursa takvim değişir, faturanın kendi tutarları durur.
