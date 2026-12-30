+++
id = "erp_import.about"
module = "erp_import"
lang = "tr"
title = "Başka bir ERP'den içe aktarma"
screens = ["erp_import.load"]
asks = ["başka bir ERP'den dışa aktarımı nasıl yüklerim"]
+++
Sahip başka bir sistemden carileri, ürünleri, hesap planını, faturaları, fatura PDF'lerini ve açılış bakiyelerini aktarabilir.

## Nasıl yapılır
1. **Başka bir ERP'den içe aktarma** ekranını açın.
2. Her dışa aktarımı ekleyin. Bir hesap tablosu CSV, .xls veya .xlsx olur. Fatura PDF'leri tek bir zip dosyasıdır.
3. Açılış bakiyelerini aktarıyorsanız **Açılış günü** alanını doldurun.
4. **Deneme**ye basın. Oluşturulacak, kalacak, reddedilecek veya atlanacak olanı listeler ve hiçbirini yazmaz.
5. **Yükle**'ye basıp onaylayın. XL son denemedeki dosyaları aktarmadan önce yeniden denetler.

## Bilmekte yarar var
- Yalnızca sahip deneme yapabilir ve yükleyebilir. Yetki devri varken olmaz.
- Aynı dosyaların ikinci yüklemesi bu satırları bırakır ve açılış kaydını yeniden yazmaz.
- Değişen bir dosya ya da başka bir açılış günü, yüklenmeden önce yeni bir deneme ister.
- Bir deneme, yapıldığı şirkette yüklenir. Başka bir şirkete geçtiyseniz dosyaları orada yeniden deneyin.
- Bir iade faturası reddedilir ve listelenir. Bir satıcı faturası atlanır. Satın alma faturası olarak yüklenmez.
- Cari, müşteri ya da hem müşteri hem satıcı olmalıdır. Deneme, bu aktarımın oluşturacağı carileri de denetler.
- Fatura kendi numarasını korur. Numara en çok 40 karakterden oluşur. A–Z arası büyük harfler, rakam, nokta, tire ve eğik çizgi kullanılabilir. İlk karakter harf ya da rakam olmalıdır. Deneme, şirkette ya da dosyada daha önce kullanılan numaraları reddeder.
- Deneme, tarihi bugünden sonra olan kısmen ödenmiş faturaları reddeder. Çalışma alanının vergi ve yuvarlama ayarlarına göre satırların toplamı fatura tutarıyla uyuşmuyorsa faturayı da reddeder.
- Hesap kodu üç rakamla başlar. Sonraki harf veya rakam gruplarını noktayla ayırın. Geçersiz kodlar reddedilir.
- Hesap tablosunda kod, vergi numarası, barkod ve telefon sütunlarını metin olarak tutun. Hesap tablosunun sayı olarak sakladığı bir değer baştaki sıfırlarını çoktan kaybetmiştir.
