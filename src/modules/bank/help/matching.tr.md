+++
id = "bank.matching"
module = "bank"
lang = "tr"
title = "Banka ekstresini faturalarla eşleştirmek"
screens = ["bank.accounts", "bank.lines", "bank.line", "bank.suggestion", "bank.rules"]
asks = ["bankaya gelen havaleyi faturayla eşlemek", "banka hareketinden hangi faturanın ödendiğini bulmak", "yeni banka hesabı tanımlamak"]
+++
Gelen parayı müşteri faturasıyla eşleştirin. Satın alma işlemlerini de burada tutuyorsanız giden parayı tedarikçi faturasıyla eşleştirebilirsiniz.

## Nasıl yapılır
1. İlk kez kullanılıyorsa sahip ya da yönetici menüde **Ticari** altındaki **Banka hesapları**'nda **Banka hesabı ekle** ile **Ad**, **Banka**, **IBAN** ve **Defter hesabı** girer.
2. **Banka ekstreleri**'ni açın ve **Ekstre satırı ekle** ile bankanın bildirdiğini girin: **Banka hesabı**, **Tarih**, **Tutar**, **Giriş/çıkış**, **Açıklama**, **Karşı taraf**. Çok sayıda satırı **Sistem** altındaki **İçe aktarma** ekranından elektronik tabloyla yükleyebilirsiniz.
3. Açık bir satıra tıklayın. Aynı şirkette, aynı para biriminde, kalan tutarı satır tutarına eşit faturalar önerilir. **Puan** adların ne kadar benzediğini gösterir.
4. Doğru öneriye tıklayın, **Eşleşmeyi onayla**'ya basıp onaylayın.
5. Faturayla ilgisi olmayan bir satır için **Yok say**'a tıklayın; gerekirse **Yeniden aç** ile geri getirin.

## Bilmeniz gerekenler
- Eşleşmeyi onayladığınızda ödeme faturaya **Havale / EFT** olarak yazılır. Ödemeyi faturaya tekrar girmeyin. Referans olarak bankanın satır kimliği, o yoksa açıklaması yazılır. **Eşleşmeyi geri al** ödemeyi iptal eder ve satırı yeniden açar. Ödeme faturada zaten iptal edildiyse yalnız satırı açar. Para iadesi yapıldıysa eşleşme geri alınamaz.
- Bankanın satır kimliği aynı hesapta zaten kayıtlıysa satır ikinci kez eklenmez.
- XL, IBAN'ın uzunluğunu ve kontrol hanelerini denetler.
- Sahip ya da yönetici **Toplu eşleştir** ile **En düşük puan** değerini girip onaylar. XL her açık satırda bu puana ulaşan en iyi öneriyi eşleştirir ve ödemeyi faturaya yazar. Bir eşleşme başarısız olsa da diğerleri işlenir.
- CSV, CAMT.053 ya da MT940 için **Ekstre dosyası yükle**'ye tıklayın. Hesabı ve **Dosya biçimi** seçeneğini belirleyip metni **Ekstre** alanına yapıştırın. Zaten kayıtlı bir satır atlanır; ekran kaç satırın eklendiğini, kaçının atlandığını söyler. Banka her satıra aynı referansı yazıyorsa (NONREF, 0, 9999999999) satır; gününden, tutarından, açıklamasından ve eş satırlar arasındaki sırasından tanınır. Tutar, para biriminin en küçük birimine yuvarlanır; tam yarım kalırsa yukarı.
- MT940 dosyası tutmalıdır: açılış bakiyesi ile satırları, sayfa sayfa, kapanış bakiyesini verir. Vermezse hiçbir satır yüklenmez; ileti hangi ekstre olduğunu ve farkı söyler.
- **Mutabakat kuralları** ekranında yalnızca listeyi görürsünüz. Henüz ekranlardan kural ekleyemez veya kural önerilerini onaylayamazsınız.
