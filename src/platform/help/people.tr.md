+++
id = "identity.people"
module = "identity"
lang = "tr"
title = "Kişileri davet etmek ve roller"
screens = ["identity.people", "identity.invite"]
asks = ["yeni kullanıcı nasıl eklenir", "operatör ile personel rolü arasındaki fark", "davet ettiğim kişi hâlâ davetli görünüyor"]
+++
**Kişiler** ekranı çalışma alanına girebilen herkesi, rolünü ve durumunu gösterir. Sahip ve yöneticiler yeni kişileri buradan davet eder.

## Nasıl yapılır
1. Menüde **Sistem** grubundan **Kişiler**'i açın ve **Davet et** düğmesine basın.
2. Kişinin **E-posta** adresini, **Ad**ını ve **Rol**ünü yazıp **Davet et** deyin.
3. E-posta ayarlıysa davet e-postayla gider. Değilse bir kez gösterilen adresi ve kodu kopyalayıp kişiye özel olarak iletin. Kod on dakika geçerlidir. İlk girişten önce kodun süresi dolarsa kişiyi açıp **Yeni kod göster** düğmesine basın. Önceki kod geçersiz olur.
4. Kişiyi açarak rolünü değiştirin. Sahipseniz eklemek istediğiniz izni arayabilirsiniz.

## Bilmeniz gerekenler
- Roller: **Sahip** her şeyi yapar; **Yönetici** işi yürütür ve kişi davet eder ama çalışma alanının sahibi değildir; **Operatör** ve **Muhasebe** işlerini yapar, kişileri görür ama değiştiremez; **Personel** yalnız bakar.
- Yalnız bir sahip başka birini sahip yapabilir.
- Bir kişinin rolü değişince açık oturumları kapanır; yeni rolüyle yeniden girer.
- Rol değişince daha önce verilmiş kodlar da geçersiz olur. Yeni rol daha fazlasını yapabiliyorsa başkasının belirlediği parola da geçersiz olur. İzin eklediğinizde ya da vekâlet verdiğinizde de geçersiz olur; parolayı bir sahip belirlediyse geçerli kalır. Böyle bir parolayla ya da size gösterilen bir kodla açılan oturumda yapılanlar da aynıdır: yeni parola, geçiş anahtarı, doğrulama uygulaması, API anahtarı ve bağlanan uygulama geçersiz olur; tarayıcı bildirimleri durur, zamanlanmış raporlar ve kurallar duraklatılır. Bu yüzden e-posta yokken, gösterilen koddan sonra seçilen parola da geçersiz olur. Kendi e-postasına gelen kodla girdikten sonra yaptıkları kalır. Bağlanan bir uygulama, kişinin izin verdiği gün sahip olduğundan fazlasını hiçbir zaman alamaz. Kişiyi açın: sayfa artık nasıl gireceğini söyler.
- Bir sahip artık sahip değilse, hesabı kapatıldıysa ya da silindiyse, başkaları için oluşturduğu API anahtarları ve personelden fazlası olan kişilere belirlediği parolalar geçersiz olur.
- API anahtarını kendiniz için ya da, sahipseniz, sahip olmayan biri için oluşturursunuz.
- Durumu **Kapalı** olan biri giremez; hatırlatma postası ve tarayıcı bildirimi almaz.
- Giriş yapabilen son sahibin rolü düşürülemez, hesabı kapatılamaz. Önce başka bir sahibin sizin bilmediğiniz bir giriş yolu olmalı.
