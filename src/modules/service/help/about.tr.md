+++
id = "service.about"
module = "service"
lang = "tr"
title = "Müşterinin yerinde servis işleri"
screens = ["service.jobs", "service.job", "service.days", "service.today"]
asks = ["Servis ziyareti nasıl planlanır?", "Teknisyen bir işi nasıl tamamlar?", "Bir işin parçaları nereden düşer?", "Servis işi nasıl faturalanır?"]
+++
Servis işinde müşteri ziyareti, teknisyen, kullanılan parçalar ve çalışma süresi kaydedilir.

## İş planlamak
1. Sahip ya da yönetici **Ticari** altında **Servis işleri** ekranını açıp **İş planla**'ya tıklar.
2. **Müşteri**, **Planlanan zaman** ve **Yapılacak iş** alanlarını doldurun. **Teknisyen** seçimini şimdi yapabilirsiniz. Kaydettikten sonra işte **Adres** ve **Parçaların yeri** alanlarını kontrol edin. Başlangıçta müşterinin adresi ve ilk stok rafı kullanılır.
3. Atanan teknisyene haber gider. Teknisyen **Yeniden planla** ile aynı gün içinde saati değiştirebilir. Günü veya teknisyeni sahip ya da yönetici değiştirebilir. Teknisyen değişirse hem önceki hem de yeni teknisyene haber verilir.

## İşi yapmak
1. Teknisyen **Ana iş süreçleri** altında **Bugünkü işlerim**'i açar, işi açar ve **Başla**'ya tıklar.
2. **Parça ekle**'ye basıp ürün kodunu ve miktarı girin. Garantideki parça için de liste fiyatı ve satış KDV oranı kayıtlı olmalıdır. Bu durumda **Müşteriye yansıtılır** işaretini kaldırın.
3. **İşçilik ekle**'ye basın. Yapılan işi, çeyrek saatlik adımlarla süreyi, saat ücretini ve **KDV oranı** alanını doldurun.
4. Ne yapıldığını bir notla yazıp **Tamamla**'ya tıklayın. Parçalar işin stoktaki yerinden, örneğin teknisyenin aracından düşer ve iş kalıcı olarak biter.

## Bilmekte yarar var
- Seçili rafta yeterli parça yoksa iş tamamlanamaz. XL bu sırada stoktan düşülen parçaları geri ekler.
- Muhasebeye her parçanın maliyeti bildirilir: yansıtılan satılanın maliyeti, garantideki işletmenin kendi gideri olarak.
- Fatura modülünü kullanıyorsanız iş tamamlanınca sahip ya da yönetici **Faturayı oluştur**'a basabilir. Müşteriye yansıtılan satırlar için tek bir taslak fatura oluşur.
- **Teknisyenlerin günleri**, her teknisyenin önümüzdeki haftadaki açık işlerini gösterir.
