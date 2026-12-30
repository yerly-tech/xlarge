+++
id = "equipment.maintenance"
module = "equipment"
lang = "tr"
title = "Bakım işi istemek ve bakım planlamak"
screens = ["equipment.requests", "equipment.request_form", "equipment.move_request", "equipment.plans", "equipment.plan_form", "equipment.faults", "equipment.fault_form"]
asks = ["bozulan cihaz için arıza kaydı açmak", "periyodik bakım planı oluşturmak", "tamir işini bitti olarak kapatmak"]
+++
Bir cihazın onarımı ya da düzenli bakımı bakım işi olarak tutulur. Düzenli bakım için plan kurulur; plan, vadesi geldiğinde işi kendisi açar.

## Nasıl yapılır
1. Menüde **Ana iş süreçleri** altında **Bakım işleri**'ni açın ve **İş iste**'ye basın.
2. **Cihaz**'ı seçin ve **Başlık** yazın. Gerekirse **Açıklama**, **Tür**, **Öncelik** ve **Sorumlu**'yu doldurup **Kaydet**'e basın.
3. İşe başlarken, bitirince ya da vazgeçince **Başlat, bitir ya da iptal et**'e basın, **İş**'i ve **Yeni durum**'u seçip **Kaydet**'e basın.
4. Düzenli bakım için **Bakım planları**'nı açın ve **Plan ekle**'ye basın.
5. **Cihaz**, **Başlık**, **Kaç günde bir** ve **Sonraki vade**'yi yazıp **Kaydet**'e basın. Bakım aralığını yalnız gün olarak girebilirsiniz.

## Bilmeniz gerekenler
- Bir iş Yeni, Sürüyor ve Bitti sırasıyla ilerler; Yeni ya da Sürüyor iken iptal edilebilir. Biten ya da iptal edilen iş yeniden açılmaz.
- Başlama ve bitiş günleri elle yazılmaz; adımın atıldığı gün kendiliğinden yazılır.
- Vadesi gelen her plan için ürün saatte bir **Planlı bakım** işi açar; aynı vade için ikinci iş açılmaz.
- Planın işi bitince sonraki vade, işin yapıldığı günden sayılır. İptal edilen iş planı ileri atmaz.
- Bakım işleri ve planları silinmez.
- Arıza kaydı için **Arızalar** ekranını açıp **Arıza bildir**'e basın.
- Henüz bu ekranlarda planı değiştiremez veya durduramaz, ekipleri yönetemez, cihazı bir kişiye veremez ya da kullanılan parçaları kaydedemezsiniz.
