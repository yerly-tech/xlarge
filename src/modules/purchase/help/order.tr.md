+++
id = "purchase.order"
module = "purchase"
lang = "tr"
title = "Satın alma siparişi vermek ve malı teslim almak"
screens = ["purchase.orders", "purchase.order", "purchase.order_line"]
asks = ["Tedarikçiye sipariş nasıl geçilir?", "Gelen malı depoya nasıl girerim?", "Siparişim neden onay bekliyor?"]
+++
Satın alma siparişi, bir tedarikçiden ne aldığınızı söyler. Taslak olarak hazırlanır, onaya gönderilir ve onaylandıktan sonra gelen mal satır satır rafa alınır.

## Nasıl yapılır
1. Menüde **Ticari** altında **Satın alma siparişleri**'ni açın ve **Yeni satın alma siparişi**'ne tıklayın.
2. **Tedarikçi** ve gerekirse **Para birimi** seçip yine **Yeni satın alma siparişi**'ne tıklayın. SAS-2026-0001 gibi numaralı bir taslak açılır.
3. **Satır ekle** ile **Ürün**, **Miktar**, **Birim fiyat** ve alış **KDV**'sini girin.
4. Bir satır ekledikten sonra **Onaya gönder**'e tıklayıp **Evet, devam et** deyin. Onay gerekmiyorsa sipariş hemen **Onaylı** olur; gerekiyorsa **Onay bekliyor** durumunda kalır ve karar **Onaylar** ekranında verilir.
5. Mal geldiğinde teslimi tamamlanmamış satırı açın. **Miktar**, **Raf**, varsa **Tedarikçi partisi** ve **Son kullanma** girip **Teslim al**'a basın.

## Bilmeniz gerekenler
- Çalışma alanı, sıfırdan başlayan ve bir yöneticinin onayını isteyen tek bir onay kademesiyle başlar; kademeler **Sistem** altındaki **Onay kademeleri**'nde değiştirilir. Siparişi gönderen kişi kendi siparişini onaylayamaz.
- Onaylanmış siparişin fiyatı, miktarı, para birimi ya da tedarikçisi değişirse sipariş yeniden onay bekler.
- Bekleyen sipariş **Taslağa geri al** ile taslağa döner. Sipariş silinmez; mal gelmeden **Siparişi iptal et** ile iptal edilir. Siparişi başkası göndermiş olsa da, siparişi değiştirebilen herkes ikisini de yapabilir; onay talebi de kapanır.
- Onaydan sonra tedarikçinin e-posta adresi varsa **Siparişi e-posta ile gönder** görünür. İptal edilen siparişin kilidi açılamaz.
- Bir satır için sipariş edilenden fazlası teslim alınmaz. Teslim alma bir kez yazılır; yanlışsa bir stok hareketiyle düzeltilir.
- Bir varyantın (örneğin bir bedenin) malı geldiğinde o varyantta sayılır; tedarikçiye iade de onu o varyanttan düşer. Ürünün kendisine yazılmış satır ürünün kendisinde sayılır.
- Başka para birimindeki sipariş için o para biriminin kuru önceden girilmiş olmalıdır.

Malın geldiği tarihi girin. Bugün geldiyse tarihi boş bırakabilirsiniz. Geçmiş bir tarih için ayın açık olması gerekir. Bu ay kapalıysa bugünkü stok hareketi kaydedilir, muhasebe kaydı ay açılana kadar bekler. Tedarikçi faturasının tarihi değişmez.
