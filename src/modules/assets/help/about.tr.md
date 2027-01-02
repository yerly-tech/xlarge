+++
id = "assets.about"
module = "assets"
lang = "tr"
title = "Demirbaşlar: kayıt, zimmet ve amortisman"
screens = ["assets.list", "assets.asset", "assets.categories", "assets.category"]
asks = ["dizüstü bilgisayarı demirbaş olarak eklemek", "projeksiyon kimin zimmetinde", "bu makinenin şimdiki değeri ne", "bu ayın amortismanını kaydetmek"]
+++
Demirbaş, işletmenin sahip olduğu ve yıllarca kullandığı şeydir: makine, taşıt, mobilya, bilgisayar. Her birinin kodu, türü, edinme günü, maliyeti, ömrünün sonundaki değeri (hurda değeri) ve ay olarak faydalı ömrü vardır.

## Nasıl yapılır
1. **Ticari** gruptan **Demirbaşlar**'ı açın ve **Yeni demirbaş**'a basın. **Kod**, **Ad**, **Tür**, **Edinme günü**, **Maliyet**, **Hurda değeri** ve **Faydalı ömür (ay)** yazın, **Yeni demirbaş**'a basın.
2. Demirbaşın ekranında **Zimmetle**, onu bir günden itibaren bir personele verir; önceki kişi aynı gün geri vermiş olur. **Geri al** zimmeti bitirir. **Kimin zimmetindeydi** herkesi, hangi günden hangi güne olduğuyla listeler.
3. Onarıma giden demirbaş için **Onarıma gönder**'e, geri gelince **Kullanıma döndü**'ye basın. Demirbaş kalıcı olarak kullanımdan kalktıysa sahip ya da yönetici **Elden çıkar** ile tarihi girer. Bu işlem zimmeti de sona erdirir ve geri alınamaz.
4. **Amortisman planı** ay ay gösterir: her ayın düştüğü tutar, o güne kadar birikmiş olan, o ayki net defter değeri ve hangi ayların deftere geçtiği.

## Bilmekte yarar var
- Amortisman edinme gününü izleyen ay başlar. Plan, maliyetten hurda değerini düşüp kalanı faydalı ömre yayar. Henüz kaydedilmemiş son aya kalan tutar yazılır. Böylece yuvarlama toplamı değiştirmez.
- İlk ayı kendiniz girmediyseniz alış tarihini düzelttiğinizde ilk ay da değişir. İlk amortisman kaydına kadar bu ayı düzeltebilirsiniz. Sonrasında önceki aylarda eksik kayıt varsa demirbaş kartından kontrol edin. Eski demirbaşlarda gece işlemi son biten aydan devam eder. Demirbaş kartındaki planda inceleme bekleyen ayları kontrol edin. Bu ayların amortismanını birlikte kaydedebilir veya zaten kayıtlarda olduğunu belirtebilirsiniz. Açılış kaydına giren ayları yeniden kaydetmemek için bu aylardan sonraki ilk ayı seçin.
- XL her gece, bitmiş aylardan amortismanı eksik olanları bulur ve her ayın payını o ayın son gününe bir kez kaydeder. Kapalı ayları defter kontrolünde demirbaş koduyla birlikte görürsünüz. İşletme sahibine ve muhasebeciye o gece beklemeye alınan kayıtlar için birer bildirim gider. Bildirimde ilk on kaydın demirbaş kodunu ve ayını, varsa kalan kayıtların sayısını görürsünüz. Planı değiştirdiğinizde artık kaydedilmesi gerekmeyen aylar hem defter kontrolünden hem de bildirimden çıkar. Ay açılınca kayıt yeniden denenir. Hesaplar türe göre belirlenir (varsayılan 770 ve 257). Sahip ya da yönetici, bitmiş bir ay için **Demirbaş türleri** ekranında **Bir ayın amortismanını kaydet**'e basabilir.
- Elden çıkarıldığı aydan itibaren demirbaş için amortisman ayrılmaz. İlk kayıttan sonra yalnızca adı ve notu değiştirebilirsiniz. Elden çıkarılan demirbaşın kartı salt okunur açılır.
- Aynı şirkette kodlarda büyük ve küçük harf ayrımı yapılmaz. DB-001 ile db-001 aynı demirbaştır.
