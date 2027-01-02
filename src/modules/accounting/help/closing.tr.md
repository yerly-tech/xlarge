+++
id = "accounting.closing"
module = "accounting"
lang = "tr"
title = "Belgeleri deftere kaydetmek ve ayı kapatmak"
screens = ["accounting.periods", "accounting.findings", "accounting.profiles", "accounting.deferrals"]
asks = ["dönem kapanışı nasıl yapılır", "kesilen fatura muhasebeye neden düşmedi", "kapattığım ayı tekrar açmak"]
+++
Kesilen faturalar, tahsilatlar ve iadeler her gece deftere kaydedilir. Sahip, defteri denetledikten sonra ayı kapatabilir.

## Nasıl yapılır
1. Menüde **Ticari** altında **Defter denetimi**'ni açın. Kaydedilmemiş, başka tutarla kaydedilmiş ya da ayı kapalı olduğu için bekleyen belgeler, önce hatalar olmak üzere burada listelenir. Girişi yapılmadan satılan mal yüzünden sıfırın altına inen raflar da burada görünür. Rafı sayıldıktan sonra gelen bağlantısız satış da burada görünür: o rafı yeniden sayın.
2. Geceyi beklemeden kayıt yapmak için **Şimdi kaydet**'e tıklayıp onaylayın.
3. **Kayıt profilleri**'nde belgelerin hangi hesaplara kaydedildiğini görürsünüz. Bir satır yanlış hesaba gidiyorsa **Hesap değiştir**'e tıklayın. **Belge**'yi seçin, **Satır** sütunundaki numarayı yazın ve doğru **Hesap**'ı seçin. Değişikliği onayladığınızda sonraki kayıtlar bu hesaba gider.
4. Ayı kapatmak için **Dönemler**'i açın, **Ay** alanına örneğin 2026-09 yazın ve **Ayı kapat**'a tıklayın. İşlemi onaylayın.
5. Kapalı bir ayı açmak için **Ay** ve **Neden** yazıp **Ayı yeniden aç**'a tıklayın. İşlemi onaylayın.
6. Bir kişinin kapalı aya kayıt yapması gerekiyorsa sahip ayı ve kişinin e-posta adresini girer. **Defter**'i seçer, iznin son gününü ve nedenini yazar. **Kilit istisnası ver**'e tıklar ve onaylar. İstisna değiştirilemez veya silinemez.

## Bilmeniz gerekenler
- Ayı kapatma, yeniden açma ve istisna verme formlarını yalnızca sahip görür. Yeniden açma nedeni kayıtta kalır.
- İstisna, çalışma alanının saat diliminde seçilen günün sonuna kadar geçerlidir. Olağan bir fiş için aynı kişiye hem VUK hem TFRS/UFRS istisnası gerekir. Tek defterdeki düzeltme için o defterin istisnası yeterlidir.
- Son günü dikkatli seçin. Aynı kişiye aynı defter ve ay için ikinci bir istisna verilemez. Süre yetmezse sahip ayı yeniden açabilir.
- Kaydetmeyi yeniden çalıştırmak bir belgeyi ikinci kez kaydetmez. Kaydedilmiş bir fatura iptal edilirse ters kaydı yazılır.
- Kaydedilmiş bir belge ayı kapandıktan sonra değişir ya da geri alınırsa (örneğin iptal edilen tahsilat), ters kaydı ile yeni tutarı birlikte, kaydın çalıştığı gün yazılır; kapanan ayın kayıtları aynı kalır. Kaydın çalıştığı ay da kapalıysa hiçbir şey yazılmaz ve belge bekler.
- Müşteriye geri verilen para kendi başına bir belgedir. Geri verildiği güne, kendi kur farkıyla kaydedilir; tahsilatın fişine dokunulmaz. O günün ayı kapalıysa para iadesi bekler.
- Hiç kaydedilmemiş ve günü kapalı bir aya düşen belge kaydedilmez; denetimde bulgu olarak bekler. Ayı yeniden açın ya da mali müşavire sorun.
- Profilleri sahip ya da yönetici değiştirir. Yazılmış fişler değişmez.
- Defter günde iki kez denetlenir; hata bulunursa sahibe ve muhasebe rolündekilere haber verilir.
- **Ertelenenler** ekranında bir kayıt yapılamazsa açıklamasını, hangi ayda beklediğini ve nedenini görürsünüz. Diğer planlar devam eder. Sorunu giderince **Gelen ayları kaydet** düğmesine tekrar basın.
- Kapalı aylarda bekleyen amortisman kayıtları her kişiye tek bildirimde gösterilir. Şirket üyeleri arasında etkin bir sahip veya muhasebeci yoksa bildirim çalışma alanının sahibine gider.
