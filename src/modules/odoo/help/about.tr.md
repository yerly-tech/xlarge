+++
id = "odoo.about"
module = "odoo"
lang = "tr"
title = "Odoo'dan aktarım"
screens = ["odoo.load"]
asks = ["Odoo dışa aktarımını nasıl yüklerim"]
+++
Odoo'dan aktarım, sahibinin Odoo 17 veya 18'den alınmış bir Community dışa aktarımı içindir. Carileri, ürünleri, hesap planını, faturaları, fatura PDF'lerinin zip dosyasını ve açılış bakiyelerini ekleyin. Açılış gününü yazın. Gün dosyada yoktur.

## Nasıl yapılır
1. **Odoo'dan aktarım** ekranını açın.
2. Her dışa aktarımı ekleyin. Bir hesap tablosu CSV, .xls veya .xlsx olur. Fatura PDF'leri tek bir zip dosyasıdır.
3. **Açılış günü**nü yazın.
4. **Deneme**ye basın. Oluşturulacak, kalacak, reddedilecek veya atlanacak olanı listeler ve hiçbirini yazmaz.
5. **Yükle**ye basın. Yalnızca aynı dosyaların o denemesinin kabul ettiğini yazar.

## Bilmekte yarar var
- Yalnızca sahip deneme yapabilir ve yükleyebilir. Yetki devri varken olmaz.
- Aynı dosyaların ikinci yüklemesi bu satırları bırakır ve açılış kaydını yeniden yazmaz.
- Değişen bir dosya ya da başka bir açılış günü, yüklenmeden önce yeni bir deneme ister.
- Bir deneme, yapıldığı şirkette yüklenir. Başka bir şirkete geçtiyseniz dosyaları orada yeniden deneyin.
- Bir iade faturası reddedilir ve listelenir. Bir satıcı faturası atlanır. Satın alma faturası olarak yüklenmez.
- Bir fatura numarasını korur. Numara en çok 40 karakterdir: A'dan Z'ye büyük harf (Türkçe harf olmadan), rakam, nokta, tire ve eğik çizgi; harf ya da rakamla başlar. Deneme, başka her numarayı ve dosyadaki ya da şirketteki başka bir faturanın taşıdığı numarayı reddeder.
- Bir faturadaki cari müşteri ya da hem müşteri hem satıcı olmalıdır. Deneme yalnızca satıcı olan bir cariyi, bu yükleme onu oluşturacak olsa bile reddeder.
- Üç hane ve noktalardan oluşmayan bir hesap kodu reddedilir. Yeniden yazılmaz.
- Hesap tablosunda kod, vergi numarası, barkod ve telefon sütunlarını metin olarak tutun. Hesap tablosunun sayı olarak sakladığı bir değer baştaki sıfırlarını çoktan kaybetmiştir.
