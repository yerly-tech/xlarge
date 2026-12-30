+++
id = "accounting.closing"
module = "accounting"
lang = "tr"
title = "Belgeleri deftere kaydetmek ve ayı kapatmak"
screens = ["accounting.periods", "accounting.findings", "accounting.profiles"]
asks = ["dönem kapanışı nasıl yapılır", "kesilen fatura muhasebeye neden düşmedi", "kapattığım ayı tekrar açmak"]
+++
Kesilen faturalar, tahsilatlar ve iadeler her gece deftere kaydedilir. Sahip, defteri denetledikten sonra ayı kapatabilir.

## Nasıl yapılır
1. Menüde **Ticari** altında **Defter denetimi**'ni açın. Kaydedilmemiş, başka tutarla kaydedilmiş ya da ayı kapalı olduğu için bekleyen belgeler, önce hatalar olmak üzere burada listelenir.
2. Gecenin kaydını beklemeden kaydetmek için **Şimdi kaydet**'e tıklayın.
3. **Kayıt profilleri**'nde **Hesap değiştir**'e tıklayın. **Belge**'yi seçin, **Satır** sütunundaki numarayı yazın ve yeni **Hesap**'ı seçin.
4. Ayı kapatmak için **Dönemler**'i açın, **Ay** alanına 2026-09 gibi yazın ve **Ayı kapat**'a tıklayın.
5. Kapalı bir ayı açmak için **Ay** ve **Neden** yazıp **Ayı yeniden aç**'a tıklayın.
6. Sahip, **Kilit istisnası ver** altında **Defter**'i seçer. Kapalı ayı, kişinin e-posta adresini, son izin gününü ve nedeni girer. İstisna değiştirilemez veya silinemez.

## Bilmeniz gerekenler
- Ayı kapatma, yeniden açma ve istisna verme formlarını yalnızca sahip görür. Yeniden açma nedeni kayıtta kalır.
- İstisna, çalışma alanının saat diliminde seçilen günün sonuna kadar geçerlidir. Olağan bir fiş için aynı kişiye hem VUK hem TFRS/UFRS istisnası gerekir.
- Süre dolduktan sonra bir kayıt yapıldıysa saati düzeltmek istisnanın süresini uzatmaz.
- Kaydetmeyi yeniden çalıştırmak bir belgeyi ikinci kez kaydetmez. Kaydedilmiş bir fatura iptal edilirse ters kaydı yazılır.
- Kaydedilmiş bir belge ayı kapandıktan sonra değişir ya da geri alınırsa (örneğin iptal edilen tahsilat), ters kaydı ile yeni tutarı birlikte, kaydın çalıştığı gün yazılır; kapanan ayın kayıtları aynı kalır. Kaydın çalıştığı ay da kapalıysa hiçbir şey yazılmaz ve belge bekler.
- Müşteriye geri verilen para kendi başına bir belgedir. Geri verildiği güne, kendi kur farkıyla kaydedilir; tahsilatın fişine dokunulmaz. O günün ayı kapalıysa para iadesi bekler.
- Hiç kaydedilmemiş ve günü kapalı bir aya düşen belge kaydedilmez; denetimde bulgu olarak bekler. Ayı yeniden açın ya da mali müşavire sorun.
- Profil değişikliği yalnızca bundan sonraki kayıtlara uygulanır; yazılmış fişler değişmez. Profilleri sahip ya da yönetici değiştirir.
- Defter günde iki kez denetlenir; hata bulunursa sahibe ve muhasebe rolündekilere haber verilir.
