+++
id = "procedures.procedures"
module = "procedures"
lang = "tr"
title = "Prosedürler"
screens = ["procedures.procedures", "procedures.procedure", "procedures.executions", "procedures.execution"]
asks = ["prosedür açmak", "yürütmeyi kim onaylayabilir", "bir kontrol değiştirilebilir mi"]
+++
Bir **prosedür**, her birinin bir kontrolü olan numaralı adımlardır. Bir **yürütme**, etkin bir sürümün bir kez çalışmasıdır.

## Nasıl yapılır
1. **Prosedürler** ekranında **Prosedür aç**'a basın. Kodu ve adı girin. **Adımlar** alanına her adımı ayrı bir satıra, talimatla kontrol arasına dik çizgi koyarak yazın. Örneğin **Numuneyi tart | Tartım yazıldı**.
2. Taslakta **Etkinleştir** düğmesine basın. Etkin bir prosedür yeni adım almaz. **Yeni sürüm** sonraki sürümü taslak açar ve adımları kopyalar.
3. **Başlat**'a basın. Yürütmeyi başlatan kişi her adım için **Kontrolü yaz**'a basıp adım numarasını ve sonucu girer. Ardından **Tamamla**'ya basar.
4. Başka biri **Yürütmeler** listesinden kaydı açıp **İncele**'ye, ardından **Onayla**'ya basar.

## Bilmekte yarar var
- Yürütmeyi inceleme ve onaylama düğmelerini yalnızca başka bir kişi görür.
- Yazılmış bir kontrol durur. Yeniden yazılmaz ve adım silinmez.
- Bir yürütme, başladığı sürümü kopyalar. Sonraki bir sürüm onu değiştirmez.
