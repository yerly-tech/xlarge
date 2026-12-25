+++
id = "assets.about"
module = "assets"
lang = "tr"
title = "Demirbaşlar: kayıt, zimmet ve amortisman"
screens = ["assets.list", "assets.asset", "assets.categories", "assets.category"]
asks = ["dizüstü bilgisayarı demirbaş olarak eklemek", "projeksiyon kimin zimmetinde", "bu makinenin şimdiki değeri ne", "bu ayın amortismanını kaydetmek"]
+++
**Demirbaş**, işletmenin sahip olduğu ve yıllarca kullandığı şeydir: makine, taşıt, mobilya, bilgisayar. Her birinin kodu, türü, edinme günü, maliyeti, ömrünün sonundaki değeri (hurda değeri) ve ay olarak faydalı ömrü vardır.

## Nasıl yapılır
1. **Ticari** gruptan **Demirbaşlar**'ı açın ve **Yeni demirbaş**'a basın. **Kod**, **Ad**, **Tür**, **Edinme günü**, **Maliyet**, **Hurda değeri** ve **Faydalı ömür (ay)** yazın, **Yeni demirbaş**'a basın.
2. Demirbaşın ekranında **Zimmetle**, onu bir günden itibaren bir personele verir; önceki kişi aynı gün geri vermiş olur. **Geri al** zimmeti bitirir. **Kimin zimmetindeydi** herkesi, hangi günden hangi güne olduğuyla listeler.
3. **Onarıma gönder** ve **Kullanıma döndü** onarımda ve geri işaretler. **Elden çıkar** bir günden itibaren kullanımdan çıkarır.
4. **Amortisman planı** ay ay gösterir: her ayın düştüğü tutar, o güne kadar birikmiş olan, o ayki net defter değeri ve hangi ayların deftere geçtiği.

## Bilmekte yarar var
- Plan doğrusaldır: maliyetten hurda değeri düşülür, ömre bölünür, çalışma alanının para biriminin en küçük birimine yuvarlanır; edinmeden sonraki aydan başlar; son ay kalanı alır, böylece aylar tam toplanır.
- Her gece biten ay, demirbaş ve ay başına bir kez deftere bildirilir: türün gider hesabı (sahip başka demedikçe 770) birikmiş amortismana (257) karşı. Bir yönetici **Demirbaş türleri**'ndeki **Bir ayın amortismanını kaydet** ile bir ayı adıyla kaydedebilir.
- Elden çıkarılan demirbaş, çıkarıldığı aydan itibaren amortismana girmez. Bir ayı deftere geçtikten sonra maliyeti, hurda değeri, ömrü, günü ve türü değişmez; adı ve notu değişebilir.
- Kod nasıl yazılırsa yazılsın tektir: DB-001 ile db-001 aynı demirbaştır.
