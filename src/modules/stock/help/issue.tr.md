+++
id = "stock.issue"
module = "stock"
lang = "tr"
title = "Stok çıkışı yapmak"
screens = ["stock.issue", "stock.list", "stock.on_hand"]
asks = ["Depodan üretime malzeme nasıl verilir?", "Elimde ne kadar mal kaldı, nereden bakarım?", "Bozuk malı hurdaya ayırmak"]
+++
Stok çıkışı, bir ürünü bir yerden başka bir yere verir: raftan üretime, müşteriye ya da hurdaya.

## Nasıl yapılır
1. Menüde **Ticari** altında **Stok çıkışı**'nı açın.
2. **Ürün** seçin. Ürün partiyle takip ediliyorsa **Parti** kodunu yazın ya da etiketten okutun.
3. **Nereden** ve **Nereye** alanlarında iki yeri seçin; örneğin STOCK'tan PRODUCTION'a.
4. **Miktar**'ı ürünün biriminde yazın; isterseniz **Referans** ekleyin.
5. **Çıkışı yap**'a tıklayın. **Partiler** listesine dönersiniz.
6. Elde ne kaldığını görmek için **Stok durumu**'nu açın. Her ürünün **Rafta**, **Ayrılan**, **Boşta** ve **Yolda** miktarları ve parti ile yere göre dağılım burada görünür. **Boşta**, bugün bir siparişe ayrılabilecek miktardır: son kullanma tarihi geçmiş ya da raftan kaldırma günü gelmiş parti rafta görünür, boşta sayılmaz. Son kullanma tarihi yaklaşan partiler, ürün için belirlenen uyarı süresine göre listelenir. Süre belirtilmemişse otuz gün esas alınır.

## Bilmeniz gerekenler
- Raftaki miktar sıfırın altına inemez. Fazlası istenirse çıkış reddedilir ve rafta ne kadar olduğu söylenir.
- Partiyle takip edilen ürün, parti belirtilmeden hareket etmez.
- Tarihi geçmiş parti üretime ya da müşteriye verilemez; hurdaya ayrılabilir.
- Sayım yerine stok yalnızca onaylanmış bir sayım farkıyla girer ya da oradan çıkar. Hizmet türündeki ürünlerin stoğu yoktur.
- Kaydedilmiş bir hareket değiştirilmez; yanlışsa ters yönde yeni bir hareketle düzeltin.
- Üründe **Stok** altında **Yeniden sipariş noktası**'nı ayarlayın. Stok bu seviyeye veya altına inince yöneticilere bir kez haber verilir. Yeni bir uyarı için stok önce bu seviyeyi aşmalı, sonra tekrar düşmelidir.
