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
- Rol değişince daha önce verilmiş kodlar da geçersiz olur. Yeni rol daha fazlasını yapabiliyorsa başkasının belirlediği parola da geçersiz olur. İzin eklediğinizde ya da vekâlet verdiğinizde de geçersiz olur; parolayı bir sahip belirlediyse geçerli kalır. Kişinin kendi seçtiği parola kalır. Kişiyi açın: sayfa artık nasıl gireceğini söyler.
- Durumu **Kapalı** olan biri giremez; hatırlatma postası ve tarayıcı bildirimi almaz.
- Son sahip, rolü düşürülemez ve kapatılamaz.
