+++
id = "invoice.despatch"
module = "invoice"
lang = "tr"
title = "e-İrsaliye anahtarı"
screens = ["invoice.identity", "invoice.partner_fiscal"]
asks = ["e-irsaliyeyi aç", "e-irsaliye serisi", "cariyi e-irsaliye kullanıcısı işaretle"]
+++
Mali kimlik, bir teslimatın dosyalarının numaralanacağı seriyi ve kapalı gelen bir anahtarı tutar. Bir cari elle e-İrsaliye kullanıcısı işaretlenebilir. İrsaliyenin kendi dosyası irsaliyeden indirilir. E-irsaliye dosyası ayrıdır: teslimattan yazılan ve denetlenen bir UBL-TR 1.2 dosyası. Bu sürüm ikisini de göndermez.

## Nasıl yapılır
1. **Sistem** altında **Fatura kimliği**'ni açın. Seri **EIR** ile başlar. Üç harf, ardından yıl ve dokuz hane, fatura numarasıyla aynı biçim.
2. **e-İrsaliye açık** anahtarı kapalıdır. Bu çalışma alanı göndermeli olana kadar kapalı bırakın. Açmak bir irsaliye göndermez. Bu sürümde gönderim yoktur.
3. Carinin kartında **e-İrsaliye kullanıcısı** kapalıdır. İşaretlemeden önce vergi dairesinin listesine bakın. Kimin ne zaman değiştirdiği kayıtta tutulur. Bu sürüm cariyi sorgulamaz.

## Bilmeniz gerekenler
- İrsaliyenin kendi dosyası bu ürünün adlarını kullanır. E-irsaliye dosyası spec 184'ün adlandırdığı UBL-TR 1.2 adlarını kullanır: profil TEMELIRSALIYE, tür SEVK, şoför ya da taşıyıcı ve plaka. Numara almadan önce eksik olanı ister: müşterinin vergi numarası, ilçesi, şehri ve posta kodu ile malı kimin taşıdığı.
- İrsaliye IRS numarasını ve PDF'ini korur. Bunlar anahtarı beklemez.
- Bu depoda yayımlanmış bir yükleme yolu yoktur, bu yüzden hiçbir şey gönderilmez ve kontör satırı yazılmaz.
