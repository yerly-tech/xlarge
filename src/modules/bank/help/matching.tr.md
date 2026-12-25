+++
id = "bank.matching"
module = "bank"
lang = "tr"
title = "Banka ekstresini faturalarla eşleştirmek"
screens = ["bank.accounts", "bank.lines", "bank.line", "bank.suggestion", "bank.rules"]
asks = ["bankaya gelen havaleyi faturayla eşlemek", "banka hareketinden hangi faturanın ödendiğini bulmak", "yeni banka hesabı tanımlamak"]
+++
Bankaya gelen paranın hangi faturayı kapattığını, ekstre satırlarını eşleştirerek kaydedersiniz. Eşleşme onaylandığında tahsilat faturaya kendiliğinden yazılır.

## Nasıl yapılır
1. İlk kez kullanılıyorsa sahip ya da yönetici menüde **Ticari** altındaki **Banka hesapları**'nda **Banka hesabı ekle** ile **Ad**, **Banka**, **IBAN** ve **Defter hesabı** girer.
2. **Banka ekstreleri**'ni açın ve **Ekstre satırı ekle** ile bankanın bildirdiğini girin: **Banka hesabı**, **Tarih**, **Tutar**, **Giriş/çıkış**, **Açıklama**, **Karşı taraf**. Çok sayıda satırı **Sistem** altındaki **İçe aktarma** ekranından elektronik tabloyla yükleyebilirsiniz.
3. Açık bir giriş satırına tıklayın. Aynı tutarda ve aynı para birimindeki açık faturalar, karşı tarafın adına göre verilen **Puan** ile önerilir.
4. Doğru öneriye tıklayın, **Eşleşmeyi onayla**'ya basıp onaylayın.
5. Faturayla ilgisi olmayan bir satır için **Yok say**'a tıklayın; gerekirse **Yeniden aç** ile geri getirin.

## Bilmeniz gerekenler
- Faturayı yalnızca giriş satırı kapatır; farklı para birimindeki fatura önerilmez.
- Onaylanan eşleşme, faturaya **Havale / EFT** şekliyle ve bankanın satır kimliğiyle bir tahsilat yazar. **Eşleşmeyi geri al** bu tahsilatı iptal eder ve satır yeniden açılır. O tahsilatın parası geri verilmişse eşleşme artık geri alınamaz.
- Bankanın satır kimliği aynı hesapta zaten kayıtlıysa satır ikinci kez eklenmez.
- IBAN'ın uzunluğu ya da kontrol haneleri yanlışsa hesap kaydedilmez.
- Sahip ya da yönetici **Toplu eşleştir** ile, verdiği **En düşük puan** ya da üstündeki bütün önerileri bir seferde onaylayabilir.
- CSV, CAMT.053 ya da MT940 dosyası satırlarını hesaba yükler. Zaten kayıtlı bir satır atlanır; ekran kaç satırın eklendiğini, kaçının atlandığını söyler. Banka her satıra aynı referansı yazıyorsa (NONREF, 0, 9999999999) satır; gününden, tutarından, açıklamasından ve eş satırlar arasındaki sırasından tanınır. Tutar, para biriminin basamağına yarı yukarı yuvarlanır.
- MT940 dosyası tutmalıdır: açılış bakiyesi ile satırları, sayfa sayfa, kapanış bakiyesini verir. Vermezse hiçbir satır yüklenmez; ileti hangi ekstre olduğunu ve farkı söyler.
- **Mutabakat kuralları**, açıklamadan, tutardan ya da ikisinden bir defter hesabı ve bir cari önerir. Öneriyi onaylamak bu seçimi kaydeder. Tahsilat yazmaz.
