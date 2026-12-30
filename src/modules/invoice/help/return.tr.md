+++
id = "invoice.return"
module = "invoice"
lang = "tr"
title = "Müşteri iadesini kaydetmek"
screens = ["invoice.invoice", "invoice.return"]
asks = ["müşteri malı geri gönderdi", "iade faturası girmek", "gider pusulası çıkarmak"]
+++
Müşteri faturaladığınız malın bir kısmını geri gönderdiğinde iadeyi belgesiyle birlikte o faturaya kaydedersiniz. İade, faturada açık kalan tutarı düşürür.

## Nasıl yapılır
1. İadenin ait olduğu kesilmiş müşteri faturasını **Faturalar** ya da **Tahsilat takibi** listesinden açın.
2. **İade kaydet**'e tıklayın.
3. **Belge** alanında **Müşterinin iade faturası**, **Gider pusulası** ya da **İade formu**'nu seçin. Müşterinin iade faturasıysa numarasını **Müşterinin iade faturası numarası** alanına yazın. **Belge tarihi**'ni girip yine **İade kaydet**'e tıklayın.
4. Açılan iade ekranında **İade satırı ekle**'ye tıklayın; faturadaki satırın **Sıra** numarasını ve geri gelen **Miktar**'ı yazın.
5. Gider pusulası ya da iade formunu **PDF olarak indir** ile alın.

## Bilmeniz gerekenler
- Bir satırdan, faturalanandan daha önce geri gelenler düşüldükten sonra kalandan fazlası iade edilemez. Ekran her satır için **Faturalanan**, **Geri gelen** ve **Daha gelebilecek** miktarları gösterir.
- İade, bir satırın geri gelen kısmını faturalandığı gibi, KDV ve varsa sadakat indirimi dahil, geri verir; KDV dahil 120.00 fiyatlı bir ürün iade edilirse 120.00 geri verir.
- Bir satır parça parça geri gelirse iadeler ve fiyat alacak notları, o ana kadar geri alınan tutarın KDV'sini birlikte, tek yuvarlamayla geri verir. Bu yüzden iki eşit iade arasında bir kuruş fark olabilir.
- Her iadenin ve fiyat alacak notunun KDV'si ve tevkifatı kendi matrahına göre doğrudur, en çok bir kuruş oynar; tevkifat hiçbir zaman KDV'yi aşmaz. Bu, satırı bitiren son belge için de geçerlidir. Vergi fatura toplamında yuvarlandığında satırda küçük bir fark kalabilir. Satır kapandığında bu fark yevmiyeye ayrı kaydedilir.
- Bir satır, matrahının tamamı iade ve alacak notlarıyla geri verildiğinde veya tüm mallar geri geldiğinde kapanır. Peşinat veya eski bir alacak notu fatura matrahını daha önce sıfıra indirebilir. Vergiden doğan borç veya alacak son satır kapanana kadar hesapta kalır.
- Bir iadeyi iptal ettiğinizde müşteride kalan malların tutarı yeniden açılır. Önceki tüm iadeler iptal edilmiş olsa da bu kural geçerlidir.
- Nakit yuvarlaması son satır kapanana kadar geçerlidir. Son satır kapandığında yuvarlama farkı ilk kaydedildiği hesapta ayrı bir kayıtla geri alınır. İade iptali faturayı yeniden açarsa yuvarlama da geri gelir. İade belgesi değişmez.
- Peşinat borcun tamamını karşılasa bile iade sonrası tevkifat nedeniyle müşterinin alacağı kalabilir. Bu alacak faturanın kuruyla liraya çevrilir. Borç notu alacağı kapatırsa kur farkı müşteri hesabına kaydedilir.
- Bir iadeyi iptal ettiğinizde bakiye, KDV ve tevkifat kalan iadelerin ve fiyat alacak notlarının kayıt sırasına göre yeniden hesaplanır. Kısmi iadeler de hesaba katılır. Sıfır tutarla kaydedilen iade sıfır kalır. İlk kayıt ayı kapalı olsa da fark yevmiyede ayrı görünür.
- Bu kuraldan önce kaydedilen iadeler ve fiyat alacak notları tek tek yuvarlanmıştı, alacak notları tevkifatı da geri vermiyordu. Böyle bir satırın son kısmı geri gelince onlardan kalan fark aynı şekilde, eski bir farkı kapattığını söyleyen bir kayıtla kapatılır. Eski belgeler değişmez.
- Bir müşterinin aynı numaralı iade faturası ikinci kez kaydedilemez.
- İade ileri bir tarihe yazılamaz.
- İade değiştirilmez ve silinmez. Yanlışsa sahip ya da yönetici gerekçesini yazarak **İadeyi iptal et** ile iptal eder.
- İade müşterinin borcunu aşarsa fark, **Tahsilat takibi** ekranında **Müşterilere borcumuz** bölümünde ayrıca görünür.
- Döviz faturasında iade, faturanın müşteri hesabına liraya çevrilerek yazdığı tutardan kendi payını düşer. Son kuruşu kapatan iade kalanı alır, hesap tam sıfırda biter; bir kuruşluk fark satış iadelerine yazılır, KDV ise kendi çevrimiyle kalır.
