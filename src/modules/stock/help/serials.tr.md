+++
id = "stock.serials"
module = "stock"
lang = "tr"
title = "Seri numaraları"
screens = ["stock.lot", "stock.receive"]
asks = ["Bir ürünü seri numarasıyla nasıl tutarım?", "Bir seri neden reddediliyor?", "Seri numaralı birimleri nasıl teslim alırım?"]
+++
Her birimin ayrı seri numarası vardır. Seri takibi henüz ekrandan açılamaz. Birden çok birim için **Parti** alanını boş bırakın. **Seri numaraları** alanına her birimin numarasını ayrı satıra yazın.
Yalnızca boşken ürün kabul eden bir rafa aynı girişteki tüm seri numaralı ürünleri birlikte koyabilirsiniz. Tek bir ürün bile reddedilirse hiçbirinin girişi yapılmaz.

## Bir birim teslim almak
1. **Mal kabul** ekranında miktarı 1 girin.
2. **Parti** alanına seri numarasını yazın. **Parti** yalnız kayıtlı numarayı kabul eder; rafta bulunan bir seri tekrar alınamaz.
3. Numara yeniyse birimi satın alma siparişinin satırından teslim alın ve numarayı **Tedarikçi partisi** alanına yazın.

Malın geldiği tarihi girin. Bugün geldiyse tarihi boş bırakabilirsiniz. Geçmiş bir tarih için ayın açık olması gerekir. Bu ay kapalıysa bugünkü stok hareketi kaydedilir, muhasebe kaydı ay açılana kadar bekler. Tedarikçi faturasının tarihi değişmez.
