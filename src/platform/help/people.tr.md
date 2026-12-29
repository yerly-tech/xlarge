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
- Rol değişince daha önce verilmiş kodlar da geçersiz olur. Yeni rol daha fazlasını yapabiliyorsa başkasının belirlediği parola ve o parolayla ya da size gösterilen kodla girdikten sonra eklenen passkey'ler, doğrulama uygulamaları, API anahtarları ve bağlı uygulamalar da geçersiz olur; kişinin bildirimleri, zamanlanmış raporları ve kuralları durur. İzin eklemek ve vekâlet vermek de aynısını yapar; parolayı bir sahip belirlediyse geçerli kalır. Kendi e-postasına gelen kodla girdikten sonra yaptıkları kalır. Kişiyi açın: sayfa artık nasıl gireceğini söyler.
- Bir sahip artık sahip değilse başkaları için oluşturduğu API anahtarları geçersiz olur. Personelden fazlası olan kişilere gösterdiği ve henüz kullanılmamış kodlar ile onlara belirlediği parolalar da geçersiz olur. Böyle bir parola ya da kodla girdikten sonra seçilen parola kalır; sahibin rolünü başka bir sahip düşürdüyse ya da hesabını kapattıysa o da geçersiz olur. Bunu yapan sahibin kendi girişleri kalır.
- API anahtarını kendiniz için ya da, sahipseniz, sahip olmayan biri için oluşturursunuz.
- Durumu **Kapalı** olan biri giremez; hatırlatma postası ve tarayıcı bildirimi almaz.
- Çalışma alanını devretmek için birini sahip yapın, giriş yapıp kendi parolasını belirlesin, sonra kendi rolünüzü değiştirin. Giriş yapabilen son sahibin rolü düşürülemez, hesabı kapatılamaz.
