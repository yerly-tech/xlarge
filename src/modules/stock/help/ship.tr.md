+++
id = "stock.ship"
module = "stock"
lang = "tr"
title = "Satış siparişini sevk etmek"
screens = ["sales.order", "stock.order_delivery", "stock.deliveries", "stock.delivery"]
asks = ["Müşteriye mal nasıl gönderilir?", "İrsaliye nasıl kesilir?", "Siparişin bir kısmını şimdi, kalanını sonra göndermek"]
+++
Onaylanan bir satış siparişi için stok, raflardaki malı ayırır ve bir toplama listesi hazırlar. Sevk ettiğinizde mal müşteriye çıkar ve bir irsaliye yazılır.

## Nasıl yapılır
1. Siparişi **Satış siparişleri** listesinden açın. **Ayrılan ve sevk edilen** kartında her satırın **Sipariş**, **Ayrılan**, **Sevk edilen** ve **Sevk edilecek** miktarları görünür.
2. Onaydan sonra rafa yeni mal geldiyse **Boştakini ayır**'a tıklayarak siparişe ayrılanı tamamlayın.
3. Toplama listesi hangi partiden, hangi raftan ne kadar alınacağını gösterir. Malı buna göre toplayın.
4. Siparişte taşıyıcı varsa **Ağırlık (kg)** ve **Koli** alanlarını doldurun. **Toplama listesini sevk et**'e, ardından **Evet, devam et**'e tıklayın.
5. Yazılan irsaliye kartta listelenir. Açmak için tıklayın ve **İndir** ile PDF olarak alın.
6. Bütün irsaliyeler için menüde **Ticari** altında **İrsaliyeler**'i açın.

## Bilmeniz gerekenler
- Yalnızca onaylanmış sipariş için mal ayrılır ve sevk edilir.
- Toplama listesi önce son kullanma tarihi en yakın partileri seçer. Tarihi geçmiş partiler listeye girmez. Üründe raftan kaldırma süresi belirtilmişse son kullanma tarihinden bu kadar gün geriye sayın. O günden itibaren parti listeden çıkar, ancak rafta kalır ve hurdaya ayrılabilir.
- Bir satır için kalan ihtiyacından fazlası sevk edilmez. Eksik kalan, mal geldiğinde ayrı bir sevkle gönderilebilir.
- İrsaliye IRS-2026-0001 gibi numaralanır, bir kez yazılır ve değişmez.
- Malı sevk edilmiş sipariş iptal edilemez.
- Çalışma alanının para birimindeki taslakta **Nakliye satırını ekle** ile taşıyıcı seçin. Ücret bir kez eklenir. Ücret kuralı yoksa liste fiyatı geçerlidir. Kurallar henüz ekrandan ayarlanamaz. İrsaliyede taşıyıcı, ağırlık, koli sayısı ve deneme amaçlı takip numarası görünür. Taşıyıcıya talep gitmez.

Malın çıktığı tarihi girin. Bugün çıktıysa tarihi boş bırakabilirsiniz. Geçmiş bir tarih için ayın açık olması gerekir. Bu ay kapalıysa bugünkü stok hareketi kaydedilir, muhasebe kaydı ay açılana kadar bekler. Fatura tarihi değişmez. Daha sonra sayım yapıldıysa tekrar kaydetmeden önce bu hareketin sayıma yansıyıp yansımadığını kontrol edin.

Başka bir sipariş için ayrılan ürünler toplama listesine alınmadı. Son kullanma tarihi ya da raftan kaldırma günü gelmiş parti boşta sayılmaz, siparişe ayrılmaz.
