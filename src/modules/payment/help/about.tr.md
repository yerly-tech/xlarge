+++
id = "payment.about"
module = "payment"
lang = "tr"
title = "Tahsilat almak"
screens = ["payment.settings"]
asks = ["ödeme sağlayıcısını nasıl açarım", "iyzico anahtarı nerede durur", "PayTR için ne gerekir"]
+++
Bir çalışma alanı, teklif, fatura, mağaza sepeti veya herkese açık bir kursta kendi sağlayıcısıyla tahsilat alır. Kart buraya yazılmaz.

## Nasıl yapılır
1. **Ticari** altında **Ödeme**'yi açın.
2. **Demo**'yu yalnızca çalışma alanı denemedeyken **Demoyu kaydet** ile açın.
3. **Havale**'yi **Havaleyi kaydet** ile açın. Bir **Para birimi** ve şirketinizin banka hesaplarından birinin **IBAN**'ını seçin. Her şirket kendi IBAN'ını, para birimi başına bir tane adlandırır.
4. **iyzico** için **API anahtarı** ve **Sır** yazın, sonra **iyzico'yu kaydet**. İkisini sonra boş bırakmak, saklı çifti tutar.
5. **PayTR** için PayTR mağaza panelindeki Bilgi sayfasından **Mağaza no**, **Mağaza parolası** ve **Mağaza gizli anahtarı** değerlerini yazın, sonra **PayTR'yi kaydet**. Parolayı ve gizli anahtarı sonra boş bırakmak, saklı olanları tutar.

## Bilmekte fayda var
- Anahtar, sır ve PayTR gizli anahtarı mühürlenir. Ekran, dışa aktarma ve günlük onları göstermez. **Sır saklı** yalnızca birinin durduğunu söyler.
- Mağaza numarası ve gizli anahtar sorulmadan önce kurulan PayTR, anahtarını korur. Ekran ikisinden hangisinin ekleneceğini söyler.
- Ödeme bağlantısı henüz PayTR sayfasını açmaz ve bir PayTR ödemesi PayTR'nin kendi panelinden iade edilir.
- Canlı bir çalışma alanı Demo'yu açamaz.
- **Canlı**, iyzico'yu canlı adresine gönderir. Kapalıyken deneme adresi kullanılır.
- Havale, teklifin ya da faturanın ait olduğu şirketin IBAN'ını gösterir, hiçbir zaman başka bir şirketinkini göstermez. Yalnızca üyesi olduğunuz bir şirket için IBAN adlandırabilirsiniz.
- Bir şirketin bir para birimi için adlandırdığı ilk IBAN hemen kullanılır. Onu başka bir hesaba çevirmek, başka biri evet diyene kadar **Onaylar**'da bekler; çalışma alanınız başka bir kademe koymadıysa bu bir yöneticidir.
- Bir havale hazırlandığı IBAN'ı korur. Yeni IBAN yalnızca değişiklik onaylandıktan sonra hazırlanan havalelerde görünür.
- **Komisyon profili**, sağlayıcının komisyonunu taşıyacak kayıt profilidir. O profil bir hesap adlandırana kadar komisyon saklanır ve kaydedilmez.
- Bir fatura ödemesinin iadesi, parayı geri verdiğiniz güne ve o günün kuruyla kaydedilir; ödemenin kendisi olduğu gibi kalır. Faturasından başka bir para birimiyle alınan ödeme buradan iade edilemez, çünkü çevrim yapılmaz. İşlem yarıda kaldıysa iadeden önce tahsilat ilk işlem tarihiyle kaydedilir. Fatura iptal edilmişse veya ödeme açık tutarı aşıyorsa iade yalnızca ödeme işlemine kaydedilir.
