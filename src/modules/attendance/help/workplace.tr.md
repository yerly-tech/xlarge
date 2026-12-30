+++
id = "attendance.workplace"
module = "attendance"
lang = "tr"
title = "Devam: izin türleri, ortak cihaz ve kim nerede"
screens = ["attendance.leave_types", "attendance.kiosk", "attendance.presence"]
asks = ["izin türü eklemek", "belgesiyle izin tanımlamak", "kiosk kartını ya da PIN'ini tanımlamak", "bugün kim içeride"]
+++
**İzin türleri ve tahsisler**, **Kiosk giriş çıkış** ve **Bugün kim nerede** devamı herkes için kurar: bir kişiye ne kadar izin tanımlandığını ve nedenini, insanların giriş çıkış yaptığı ortak cihazı, herkesin nerede çalıştığını ve şu an kimin içeride olduğunu.

## Nasıl yapılır
1. **Hesap** grubunda **İzin türleri**'ni açıp **Yeni izin türü**'ne basın. **Anahtar** için a–z, rakam ve alt çizgi kullanın. Aynı anahtarı tekrar kullanırsanız mevcut tür değişir. Adı **Tür** kutusuna yazın. **Ücretli**, **Belge ister**, **Onay sayısı** (bir ya da iki), **İstek başına en az gün**, **Yıllık gün** ve **Sıra** bilgilerini belirleyip kaydedin.
2. **İzin türleri ve tahsisler**'de **İzin tanımla** bir kişiye bir türden bir **Yıl** için ne tanımlandığını yazar: **Kişi**, **Tür**, **Yıl**, **Gün** ya da **Saat**, nedenini söyleyen **Belge** (doğum belgesi, evlilik kağıdı, doktor raporu) ve bir **Not**. Aynı kişi, tür ve yıl yeniden kaydedilirse tahsis değişir.
3. Birinin ortak cihazı kullanabilmesi için yönetici **Ana iş süreçleri** grubundan **Kiosk**'u açar ve **Kart ve PIN**'e basar: **Kişi**'yi, sonra bir **Kart** barkodu, bir **PIN** ya da ikisini seçip kaydeder.
4. Cihazda **Kiosk giriş çıkış**'ı açın ve **Giriş veya çıkış yap**'a basın. **Kart** barkodunu okutun ya da yazın, veya **Kişi**'yi seçip **PIN**'ini yazın; isterseniz **Yer**'i de doldurun. Kişi dışarıdaysa giriş, değilse çıkış olur. Bugünün giriş ve çıkışları aşağıda **Kişi**, **Ne**, **Ne zaman** ve **Yer** ile en yeniden eskiye listelenir.
5. Yöneticiler ve çalışma alanı sahibi **Kurumsal** grubunda **Kim nerede**'yi açar. Haftanın belli bir günü için **Haftalık yer**'i (**1** pazartesidir), tek bir tarihe özel değişiklik için **Nerede çalışır**'ı kullanın.

## Bilmekte yarar var
- Yıllık izin, hastalık, evlilik, ölüm, doğum, babalık, süt, ücretsiz izin ve telafi izni hazır gelir. Başlangıçta yıllık izin iki onay gerektirir. İzin türü silinemez, anahtarı değiştirilemez. Bu ekranda türü kapatamazsınız.
- **İstek başına en az gün** ve **Yıllık gün** için 0 ile 366 arasında birer değer girin.
- Devamı açabilen herkes **İzin türleri**'ni ve **Kiosk**'u açabilir; tür eklemek, izin tanımlamak, kart ya da PIN tanımlamak ve **Bugün kim nerede** ekranı bir yönetici ile sahibinindir.
- PIN'i olmayan bir kart yeterlidir; PIN'i olan bir kart onu ister. Bilinmeyen bir kart, etkin kartı olmayan bir kişi ya da yanlış bir PIN hiçbir şey yazmaz ve **Bu kartı ya da PIN'i bu çalışma alanı tanımıyor.** ile reddedilir; henüz kartı olmayan bir kişiye ne kart ne PIN verilmesi **Bir kart, bir PIN ya da ikisini birden verin.** ile, dört ile on iki rakam olmayan bir PIN **PIN dört ile on iki rakamdır.** ile reddedilir.
- Bir günün **Nerede çalışır**'ı **Haftalık yer**'i geçersiz kılar: **Ofis**, **Ev**, **Başka yer** ya da **İzinli**. **İzinli**, kişinin o gün beklenmediğini söyler; haftalık yer **İzinli** olamaz. Başka bir yer **Ofis, ev, başka yer ya da izinli seçin.** ile, 1 ile 7 dışındaki bir gün **1 (pazartesi) ile 7 (pazar) arasında bir gün verin.** ile reddedilir.
- Ekran bir kişiyi **Şimdi** değeri **İçeride** ya da **Molada** iken **Şu an içeride** sayar; **Haber vermeden yok** ise yalnız bir çalışma gününde, kişi beklendiyse, bugün satırı yoksa, dün açık bir satır bırakmadıysa ve bugün onaylı izni yoksa sayılır. **İzinde** bugünü kapsayan onaylı izindir.
- Aynı kişi, tür ve yıl yeniden kaydedilirse tahsis değişir; yeni bir belge seçilmedikçe **Belge** kalır. 2000 ile 2100 dışındaki bir yıl **2026 gibi bir yıl yazın.** ile, bu çalışma alanının sakladığı bir dosya olmayan belge **Böyle bir dosya yok.** ile reddedilir.
- Gece vardiyası dünden devam ediyorsa **Şimdi** sütununda **İçeride** ya da **Molada** görünür. On bir saati aşan mola vardiyayı bitirir.
