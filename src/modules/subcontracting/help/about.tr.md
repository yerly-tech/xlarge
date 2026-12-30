+++
id = "subcontracting.about"
module = "subcontracting"
lang = "tr"
title = "Fason üretim: dışarıya giden iş ve dönen ürün"
screens = ["subcontracting.list", "subcontracting.order", "subcontracting.subcontractors"]
asks = ["parçaları boyacıya göndermek", "boyanmış parçaların maliyeti ne", "fasoncu kaydetmek"]
+++
Fasoncu, işletmenin kendi malzemesinden işletme için ürün yapan tedarikçidir: boyacı, kaplamacı, dikimhane.

## Nasıl yapılır
1. Sahip ya da yönetici **Ticari** altında **Fasoncular** ekranını açıp **Fasoncu kaydet**'e basar. Tedarikçiyi seçip yaptığı işi yazın. Gönderilen malzemeler işletmenize aittir.
2. **Ana iş süreçleri** grubundan **Fason emirleri**'ni açın ve **Yeni emir**'e basın: **Fasoncu**, ürünün yapılacağı **Ürün ağacı**, miktar ve **Birim fason bedeli**. **Bizim rafımız** alanından bir raf seçin. Boş bırakırsanız şirketin varsayılan rafı kullanılır.
3. **Malzemeleri gönder**: ürün ağacının o miktar için istediği malzemeler raftan fasoncunun yerine gider.
4. Ürün dönünce **Ürünü teslim al**: malzemeler fasoncunun yerinden çıkar, ürün malzeme maliyeti artı fason bedeliyle rafa girer.

## Bilmekte yarar var
- Göndermek, Fason işçilik hizmeti için bir satınalma siparişi açar. Ürünün birim maliyeti malzemeler artı bu bedeldir. KDV, tedarikçinin faturasındandır. Bu faturada tevkifat henüz işlenmez.
- Fason bedeli defterde fasoncuya borç olarak geçer: ürünün değerine (153), satıcılara borca (320) karşı.
- Bir emir bir kez teslim alınır; taslak iptal edilebilir, gönderilmiş olan teslim alınır.
- **Yeni emir** yalnızca şirkette stok rafı varsa görünür. Raf yoksa **Ticari** altında **Yerler** ekranında **Yer ekle**'ye basıp **Raf**'ı seçin. Sonradan eklenen şirketin önce deposu olmalıdır. Ekrandan depo eklenemez. Her şirketin fasoncuda ayrı bir stok yeri olur.
- Parti ile tutulan bir malzeme, yeterli miktarı olan ve ilk bitecek partiden gönderilir.
