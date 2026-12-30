+++
id = "crm.whatsapp"
module = "crm"
lang = "tr"
title = "Müşteri adayında ve fırsatta WhatsApp"
screens = ["crm.whatsapp", "crm.lead", "crm.deal"]
asks = ["WhatsApp'tan bir müşteriye nasıl yanıt veririm", "bir WhatsApp mesajına ne kadar süre yanıt verebilirim", "WhatsApp mesajlarını kim öder", "WhatsApp'ı nasıl kurarım", "Gönder düğmesi neden görünmüyor"]
+++
WhatsApp, müşterinin mesajlarını numarasının ait olduğu müşteri adayında ve o adayın açtığı fırsatta gösterir. Çalışma alanının bilmediği bir numara, ilk aşamada **WhatsApp** kaynaklı bir müşteri adayı olur ve yöneticilere bir kez haber verilir. Aynı konuşma başka bir fırsatta görünmez.

## Kurulum
1. Menüde **Sistem** altında **WhatsApp**'ı açın.
2. Yönetici veya çalışma alanı sahibi **Açık** kutusunu işaretler. **Bu sunucunun herkese açık adresi** kutusuna HTTPS adresini girin. Meta'daki **Telefon numarası kimliği**, **Erişim anahtarı** ve **Uygulama sırrı** bilgilerini girin. **Doğrulama anahtarı**'nı siz belirleyin. Aynı değeri Meta'daki webhook ayarına da yazın. **Kaydet**'e basın.
3. Kaydettikten sonra anahtarlar ve uygulama sırrı görünmez. Sunucu bunları güvenle saklayamıyorsa kurulum formu görünmez. Bağlantı kapalıyken telefon numarası varsa **WhatsApp'tan yaz**'ı kullanabilirsiniz.

## Kim öder
- Çalışma alanı, açtığı WhatsApp Business hesabında doğrudan Meta'ya öder. XL mesaj satmaz ve müşterinin sözlerini Yerly'nin hesabından geçirmez.
- Çalışma alanının Meta hesabında bir ödeme yöntemi olmalıdır; yoksa yanıtları teslim edilmeyebilir.
- Kurulum ekranındaki bilgiye göre 1 Ekim 2026'dan beri her numara için ayda ilk 1.000 yanıt ücretsizdir. Meta sonraki yanıtları ücretlendirir. Müşterinin kendi mesajları ücretsizdir.
- Tarife üç ayda bir değişebilir. Kurulum ekranında **Meta'nın tarife tablosu**'na bakın.
- Meta, müşterinin numarasını verdiğini ve mesaj almaya razı olduğunu şart koşar. Bu rıza çalışma alanının görevidir.

## 24 saatlik pencere
- Bir yanıt, müşterinin son mesajından sonraki 24 saat içinde gidebilir. Onlardan gelen her yeni mesaj pencereyi yeniden açar.
- Adayı ya da ona bağlı fırsatı açın. Bağlantı açıkken kartta kalan süreyi görebilirsiniz. Yanıtınızı yazıp **Gönder**'e basın. Süre dolunca form kaybolur ve buradan yanıt gönderemezsiniz.
- İlk mesaj için veya 24 saat geçtikten sonra telefon numarası varsa **WhatsApp'tan yaz** ile WhatsApp'ı açabilirsiniz.

## Kim yazdı
- Meta, kişiyi telefon numarasıyla, işletmeye özel bir kullanıcı kimliğiyle ya da ikisiyle birden adlandırabilir. Konuşma ikisini de saklar. Sonradan gelen bir numara aynı konuşmaya ve müşteri adayına yazılır, ikincisini açmaz.
- Yanıt, konuşmada kullanıcı kimliği varsa ona, yoksa numaraya gider.
- Numarası olmayan bir konuşma, mesajın taşıdığı profil adını gösterir ve **WhatsApp'tan yaz** bağlantısını göstermez, çünkü o bağlantı bir numara ister.

## Kişisel veriler
- Numara, kullanıcı kimliği, mesajın taşıdığı profil adı ve metin kişiseldir. Bildirilir, bir dışa aktarımda tutulur ve müşteri adayıyla birlikte silinir; adayın başlığı kalır.
- Değişiklik kaydı bir mesajın alındığını ya da gönderildiğini tutar, içeriğini tutmaz.

Yanıtı yalnızca bir kişi gönderebilir. Otomatik yanıt gönderilmez.
