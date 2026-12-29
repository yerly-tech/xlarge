+++
id = "subcontracting.about"
module = "subcontracting"
lang = "tr"
title = "Fason üretim: dışarıya giden iş ve dönen ürün"
screens = ["subcontracting.list", "subcontracting.order", "subcontracting.subcontractors"]
asks = ["parçaları boyacıya göndermek", "boyanmış parçaların maliyeti ne", "fasoncu kaydetmek"]
+++
**Fasoncu**, işletmenin kendi malzemesinden işletme için ürün yapan tedarikçidir: boyacı, kaplamacı, dikimhane.

## Nasıl yapılır
1. **Ticari** gruptan **Fasoncular**'ı açın ve **Fasoncu kaydet**: bir tedarikçi ve ne yaptığı. Ona ait bir stok yeri açılır; gönderilenler orada, hâlâ işletmenin malı olarak tutulur.
2. **Ana iş süreçleri** grubundan **Fason emirleri**'ni açın ve **Yeni emir**'e basın: **Fasoncu**, ürünün yapılacağı **Ürün ağacı**, miktar ve **Birim fason bedeli**.
3. **Malzemeleri gönder**: ürün ağacının o miktar için istediği raftan fasoncunun yerine gider.
4. Ürün dönünce **Ürünü teslim al**: malzemeler fasoncunun yerinden çıkar, ürün malzeme maliyeti artı fason bedeliyle rafa girer.

## Bilmekte yarar var
- Göndermek, Fason işçilik hizmeti için bir satınalma siparişi açar. Ürünün birim maliyeti malzemeler artı bu bedeldir. KDV, tedarikçinin faturasındandır. Bu faturada tevkifat henüz işlenmez.
- Fason bedeli defterde fasoncuya borç olarak geçer: ürünün değerine (153), satıcılara borca (320) karşı.
- Bir emir bir kez teslim alınır; taslak iptal edilebilir, gönderilmiş olan teslim alınır.
- Birden çok şirket varsa her birinin fasoncuda kendi yeri olur; ilk gönderişinde açılır. İlk emirden önce şirkete bir depo açın.
- Parti ile tutulan bir malzeme, yeterli miktarı olan ve ilk bitecek partiden gönderilir.
