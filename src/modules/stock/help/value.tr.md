+++
id = "stock.value"
module = "stock"
lang = "tr"
title = "Stokun değeri"
screens = ["stock.value", "shell.overview"]
asks = ["Stoğum ne kadar ediyor?", "Belli bir gündeki stok değeri", "Deponun FIFO değeri", "Bir ürün neden fiyatı yok diyor?"]
+++
**Stok değeri** ekranı, bir günde stokta olan her ürünü eldeki miktarı, hareketli ağırlıklı ortalaması, o ortalamayla değeri ve yanında ilk giren ilk çıkar (FIFO) değeriyle listeler. Defter ortalamayı kullanır; FIFO, soran mali müşavir için oradadır.

## Nasıl yapılır
1. Menüde **Ticari** altında **Stok değeri**ni açın.
2. Bir dönem seçip **Göster**e tıklayın. Okunan gün dönemin son günüdür, bugünden sonrası değil.
3. Toplamlar en üsttedir: ortalamayla değer, FIFO ile değer ve fiyatsız stoku olan ürün sayısı.

## Bilmekte fayda var
- Fiyatlı her giriş eldekiyle ortalanır; çıkan mal o anın ortalamasıyla çıkar. Kendi raflarınız arasındaki bir aktarma hiçbir şeyi değiştirmez.
- Ödenen tutar malın işaretini taşır. Girişte değer sıfır ya da üstüdür. Tedarikçiye geri giden malın değeri eksi yazılır, örneğin -100; böylece ortalamadan geri çıkar. Ters işaret reddedilir ve hiçbir şey hareket etmez.
- Fiyatsız gelen mal sıfırla sayılır ve bu söylenir; asla bedava gösterilmez.
- İrsaliye, kesildiği adımda maliyetini o anın ortalamasıyla deftere bildirir (621 borç, 153 alacak). Müşteriden rafa dönen mal maliyetini geri koyar.
- Defter bunu bu sürümün çalışma alanınıza geldiği günden itibaren tutar. Daha önceki irsaliye ve mal kabulleri geriye dönük kaydedilmez: o gün raflarda olan, mali müşavirinizin yapacağı açılış kaydıdır.
- Onaylanan sayım farkları ve hurda kayıtları maliyet bedeliyle deftere geçer. Tedarikçisiz elle mal kabulünde ve hurdaya normal stok çıkışında kayıt oluşmaz. Stok ekranlarından henüz hurda kaydı yapılamaz.
- Yönetim özeti, dönem sonundaki değeri bir önceki dönemin sonuyla karşılaştırarak gösterir.

Ortalama maliyet ve FIFO hesabında önce hareket tarihine, aynı gün içinde de kayıt sırasına bakılır. Maliyet farkı ayrı bir kayıtla düzeltilir.

Geç girilen bir hareket, fatura ya da ek masraf, satılan veya kullanılan malın maliyetini değiştirebilir. Deftere ayrı kaydedilen farkı stok değerinin yanında görebilirsiniz. Kasada satılan mal o gün stokta yoksa maliyeti mal geldiğinde kayda geçer.
