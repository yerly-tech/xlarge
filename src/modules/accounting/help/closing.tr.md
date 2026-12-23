+++
id = "accounting.closing"
module = "accounting"
lang = "tr"
title = "Belgeleri deftere kaydetmek ve ayı kapatmak"
screens = ["accounting.periods", "accounting.findings", "accounting.profiles"]
asks = ["dönem kapanışı nasıl yapılır", "kesilen fatura muhasebeye neden düşmedi", "kapattığım ayı tekrar açmak"]
+++
Kesilen faturalar, tahsilatlar ve iadeler her gece deftere kaydedilir. Ay bittiğinde defter denetlenir ve ay kapatılır; kapanan aya artık kayıt yapılmaz.

## Nasıl yapılır
1. Menüde **Ticari** altında **Defter denetimi**'ni açın. Kaydedilmemiş, başka tutarla kaydedilmiş ya da ayı kapalı olduğu için bekleyen belgeler, önce hatalar olmak üzere burada listelenir.
2. Gecenin kaydını beklemeden kaydetmek için **Şimdi kaydet**'e tıklayın.
3. Hangi belgenin hangi hesaplara kaydedildiğini **Kayıt profilleri**'nde görün. Bir satırın hesabını değiştirmek için **Hesap değiştir**'e tıklayıp **Belge**, **Satır** ve **Hesap** seçin.
4. Ayı kapatmak için **Dönemler**'i açın, **Ay** alanına 2026-09 gibi yazın ve **Ayı kapat**'a tıklayın.
5. Kapalı bir ayı açmak için **Ay** ve **Neden** yazıp **Ayı yeniden aç**'a tıklayın.
6. Dar kapsamlı bir istisna için sahip **Kilit istisnası ver** altında **Defter**, kişi, kapalı ay, son izin günü ve neden seçer. İstisna saklanır; değiştirilemez ve silinemez.

## Bilmeniz gerekenler
- Ayı yalnızca sahip kapatır ve yeniden açar; yeniden açmanın nedeni kayıtta kalır.
- Kilit istisnası yalnız adı yazan kişiye ve deftere izin verir. İstisna, çalışma alanının saat diliminde seçilen günün sonundaki gece yarısına kadar geçerlidir. Tek defterli düzeltme yalnız kendi defterinin istisnasını ister; olağan temel çifti kapalı ayda hem VUK hem TFRS/UFRS istisnasını ister.
- Sunucu saati ileri gittiği için bir kayda kilit istisnasının bitişinden sonraki bir zaman damgası verildiyse saati düzeltmek istisnayı yeniden geçerli kılmaz. Sahip ayı yeniden açabilir ya da o kişi, defter ve ay için henüz kilit istisnası verilmediyse bu zaman damgasından sonra sona eren bir istisna verebilir.
- Kaydetmeyi yeniden çalıştırmak bir belgeyi ikinci kez kaydetmez. Kaydedilmiş bir fatura iptal edilirse ters kaydı yazılır.
- Kaydedilmiş bir belge ayı kapandıktan sonra değişir ya da geri alınırsa (örneğin iptal edilen tahsilat), ters kaydı ile yeni tutarı birlikte, kaydın çalıştığı gün yazılır; kapanan ayın kayıtları aynı kalır. Kaydın çalıştığı ay da kapalıysa hiçbir şey yazılmaz ve belge bekler.
- Müşteriye geri verilen para kendi başına bir belgedir. Geri verildiği güne, kendi kur farkıyla kaydedilir; tahsilatın fişine dokunulmaz. O günün ayı kapalıysa para iadesi bekler.
- Hiç kaydedilmemiş ve günü kapalı bir aya düşen belge kaydedilmez; denetimde bulgu olarak bekler. Ayı yeniden açın ya da mali müşavire sorun.
- Profil değişikliği yalnızca bundan sonraki kayıtlara uygulanır; yazılmış fişler değişmez. Profilleri sahip ya da yönetici değiştirir.
- Defter günde iki kez denetlenir; hata bulunursa sahibe ve muhasebe rolündekilere haber verilir.
