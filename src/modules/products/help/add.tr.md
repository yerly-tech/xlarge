+++
id = "products.add"
module = "products"
lang = "tr"
title = "Ürün eklemek"
screens = ["products.list", "products.form", "products.product"]
asks = ["Yeni malzeme kartı nasıl açılır?", "Ürün kodunu yanlış yazdım, nasıl değiştiririm?", "Ürüne satış fiyatı nereden verilir?"]
+++
Ürünler, çalışma alanınızın aldığı, sattığı, stokta tuttuğu ya da test ettiği şeylerdir. Faturaya ürün seçmeden de satır ekleyebilirsiniz. Ürün eklemek sahip, yönetici, operatör ve muhasebe rolündekilerin işidir.

## Nasıl yapılır
1. Menüde **Ticari** altında **Ürünler**'i açın.
2. **Ürün ekle**'ye tıklayın; **Yeni ürün** formu açılır.
3. **Stok kodu** ve **Ad** alanlarını doldurun.
4. **Birim** listesinden ürünün sayıldığı birimi seçin (KG ya da PCS gibi).
5. **Tür** olarak **Stoklu**, **Sarf** ya da **Hizmet** seçin.
6. Varsa **Barkod** ve **GTİP** alanlarını doldurun.
7. **Kaydet**'e tıklayın. Ürünü açmak için listedeki satırına tıklayın; bir değeri düzeltmek için üzerine tıklamanız yeterli.

## Bilmeniz gerekenler
- Stok kodu, büyük ya da küçük harfle yazılmış olsun, çalışma alanında tektir ve kaydedildikten sonra değiştirilemez. Yanlış girildiyse ürünü arşivleyip yenisini açın.
- Bir barkod yalnızca bir ürüne ait olabilir.
- GTİP tam on iki hanedir; eksik ya da fazla hane reddedilir.
- Ürün stokta hareket ettikten sonra birimi değiştirilemez ve hizmete çevrilemez.
- **Faturalama** sipariş miktarıdır; teslim edilen miktarı seçerseniz fatura yalnızca teslim edileni alır.
- **Web sitesi açıklaması** mağazanın gösterdiği metindir.
- **Arşivle** ürünü kullanımdan kaldırır. Ürün silinmez. **Arşivlenmiş** kutusunu işaretleyip listede arayın, ürünü açın ve **Geri al** düğmesine basın.
- Satış modülünü kullanıyorsanız ürünün **Satış** kartına liste fiyatını ve KDV oranını girin. Stok modülünü kullanıyorsanız yeniden sipariş noktasını **Stok** kartına yazın.
- Henüz bu ekranlarda etiket, alternatif ürün ya da aksesuar seçemezsiniz.
