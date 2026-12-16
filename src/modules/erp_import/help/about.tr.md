+++
id = "erp_import.about"
module = "erp_import"
lang = "tr"
title = "Başka bir ERP'den içe aktarma"
screens = ["erp_import.load"]
asks = ["başka bir ERP'den dışa aktarımı nasıl yüklerim"]
+++
Başka bir ERP'den içe aktarma, sahibinin başka bir sistemden aldığı dışa aktarım için ekranıdır: CSV, .xls veya .xlsx dosyaları, o sistemin kendi sütun ve alan adları, fatura PDF'lerinin zip dosyası ve kaydedilmiş bir JSON-RPC `search_read` yanıtı. Carileri, ürünleri, hesap planını, faturaları, PDF'leri ve açılış bakiyelerini ekleyin. Açılış gününü yazın. Gün dosyada yoktur.

## Nasıl yapılır
1. **Başka bir ERP'den içe aktarma** ekranını açın.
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
- Üç hane ve noktalardan oluşmayan bir hesap kodu reddedilir. Yeniden yazılmaz.
- Hesap tablosunda kod, vergi numarası, barkod ve telefon sütunlarını metin olarak tutun. Hesap tablosunun sayı olarak sakladığı bir değer baştaki sıfırlarını çoktan kaybetmiştir.
