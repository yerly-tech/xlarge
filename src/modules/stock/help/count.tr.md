+++
id = "stock.count"
module = "stock"
lang = "tr"
title = "Sayım yapmak"
screens = ["stock.counts", "stock.count", "stock.adjust_form"]
asks = ["Depo sayımı nasıl yapılır?", "Sayımda eksik çıkan malı stoğa nasıl yansıtırım?", "Envanter farkını kim onaylar?"]
+++
Sayım, bir raftakini defterdekiyle karşılaştırır. Çıkan fark stoğa hemen işlenmez: başka biri onayladığında işlenir.

## Nasıl yapılır
1. Menüde **Ticari** altında **Sayımlar**'ı açın ve **Sayım aç**'a tıklayın.
2. Sayılacak **Raf**'ı seçip yine **Sayım aç**'a basın. SAY-2026-0001 gibi numaralı sayım, defterde o rafta ve içindeki yerlerde olanları listeleyerek açılır.
3. Saydığınız her şey için **Satır say**'a tıklayın; **Ürün**, bir bedense **Varyant**, gerekiyorsa **Parti**, bu sayımdaki **Raf** ve **Sayılan** miktarı girin.
4. Bitince **Kapat ve farkları iste**'ye tıklayıp **Evet, devam et** deyin. Farklı çıkan her satır için bir sayım farkı onaya gönderilir.
5. Karar verecek kişi **Ana iş süreçleri** altındaki **Onaylar**'ı açar, **Karar ver**'e tıklar, talebi ve **Onayla** ya da **Reddet** kararını seçer.

## Bilmeniz gerekenler
- Her varyant kendi satırında sayılır: bir beden ile ürünün kendisi iki ayrı satırdır ve bir bedende çıkan fark yalnız o bedeni değiştirir. Ürünün kendisini saymak için **Varyant**'ı boş bırakın.
- Fark, sayılanla o satırın sayıldığı andaki defter arasındadır; sonradan gelen bir giriş ya da çıkış farkı değiştirmez.
- Çalışma alanı başka türlü belirlemedikçe farka bir yönetici karar verir. Farkı isteyen kişi kendi talebine karar veremez. Karar beklerken stok kıpırdamaz.
- Sayım, saydığı rafın şirketine aittir. Onu yalnız o şirketin kişileri görür, sayar, kapatır ya da iptal eder; siz de yalnız çalıştığınız bir şirketin rafında sayım açabilirsiniz.
- Kapanan ya da iptal edilen sayım değişmez; yeniden saymak için yeni bir sayım açın. Açık bir sayım **Sayımı iptal et** ile bırakılabilir.
- Tek fark için **Sayım farkı**'nı açın. Ürünü, iki yeri ve miktarı girin. Görünüyorsa **Parti** alanına parti veya seri numarasını yazın ve saydığınız **Varyant**'ı seçin. **Varyant**'ı boş bırakırsanız fark bedene değil, ürünün kendisine yazılır. **İleri**'ye, ardından **Onaya gönder**'e tıklayın.

Sayım farkı, sayımın kapandığı gün kayda geçer. O ay kapandıysa onay tarihi kullanılır.
