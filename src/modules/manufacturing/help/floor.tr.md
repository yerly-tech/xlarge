+++
id = "manufacturing.floor"
module = "manufacturing"
lang = "tr"
title = "Üretim sahası: koşular, makine durumları, OEE ve fire"
screens = ["manufacturing.floors", "manufacturing.floor", "manufacturing.oee", "manufacturing.pareto", "manufacturing.reasons"]
asks = ["preste koşu başlatmak", "hat neden durdu", "bu haftaki OEE'miz ne", "en çok neyi fire veriyoruz"]
+++
**Koşu**, bir emrin bir iş merkezindeki işidir: başladığı andan durduğu ana kadar, kaç sağlam ürettiği ve nedenine göre ne kadar fire verdiğiyle. Her iş merkezi bir **durum kaydı** tutar: çalışıyor, boşta ya da bir nedenle duruşta, değiştikçe.

## Nasıl yapılır
1. **Ana iş süreçleri** grubundan **Üretim sahası**'nı açın ve bir iş merkezini açın. Ekipman açıksa henüz burada olmayan ekipmanı adına göre seçin. Listeye erişiminiz yoksa ekipman kodunu girin. Arşivlenmiş ekipmanlar işaretlidir.
2. **Koşuyu başlat** ile bu merkezde işlemi olan ve yürüyen **Emir**'i seçin; iş merkezi o andan çalışıyor olur. Bir iş merkezinde aynı anda bir koşu açık olur.
3. Durursa **Durumu yaz**: **Duruşta** ve **Neden**'i (arıza, ayar, malzeme yok), devam edince yeniden **Çalışıyor**.
4. **Koşuyu durdur** ile **Sağlam** adedini ve **Fire nedeni** ile fireyi yazın. Emir, koşularının ürettiğini ve fire verdiğini sayar; tamamlarken başka yazılmadıkça bu fireyi alır.
5. **OEE**, bir dönem için her iş merkezinin kullanılabilirliğini (çalışan ÷ planlanan dakika), performansını (emrin birim dakikasıyla üretilen ÷ çalışan dakika) ve kalitesini (sağlam ÷ tüm üretilen), ve çarpımlarını gösterir.
6. **Duruş ve fire**, en çok dakikaya ve adede mal olan nedenleri, büyükten küçüğe ve birikimli payıyla listeler.

## Bilmekte yarar var
- Bir iş merkezinin planlanan dakikası, günlük dakikasının dönemin hafta içi günleriyle çarpımıdır.
- Durum kaydı hiç değişmez ya da silinmez; bir yanlış, durumu yeniden yazarak düzeltilir.
- Her şirketin nedenleri ayrıdır. Yönetici veya çalışma alanı sahibi **Sistem** altında **Duruş ve fire nedenleri**'ni açarak neden ekleyebilir veya arşivleyebilir.
