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
4. **Toplama listesini sevk et**'e tıklayıp **Evet, devam et** deyin.
5. Yazılan irsaliye kartta listelenir. Açmak için tıklayın ve **İndir** ile PDF olarak alın.
6. Bütün irsaliyeler için menüde **Ticari** altında **İrsaliyeler**'i açın.

## Bilmeniz gerekenler
- Yalnızca onaylanmış sipariş için mal ayrılır ve sevk edilir.
- Toplama listesi önce son kullanma tarihi en yakın partileri seçer. Tarihi geçmiş partiler listeye girmez. Üründe raftan kaldırma süresi belirtilmişse son kullanma tarihinden bu kadar gün geriye sayın. O günden itibaren parti listeden çıkar, ancak rafta kalır ve hurdaya ayrılabilir.
- Bir satır için kalan ihtiyacından fazlası sevk edilmez. Eksik kalan, mal geldiğinde ayrı bir sevkle gönderilebilir.
- İrsaliye IRS-2026-0001 gibi numaralanır, bir kez yazılır ve değişmez.
- Malı sevk edilmiş sipariş iptal edilemez.
- Taslak bir siparişe taşıyıcı bir nakliye satırı ekler, bir kez. Ücret kuralı yoksa satır o ürünün liste fiyatını alır. Kural sabit ücret, gram olarak ağırlık dilimi, kuruş olarak tutar dilimi ya da bir tutarın üstünde bedavadır: bu fiyat satırdır, tam kuruş, ve sipariş onaylanmadan satırları değişince yeniden hesaplanır. İrsaliye taşıyıcıyı, takip numarasını, ağırlığı ve koli sayısını gösterir. Takip numarası yurt içi taşıyıcı istemcisinden gelir ve bu istemci dışarıya bağlanmaz.
