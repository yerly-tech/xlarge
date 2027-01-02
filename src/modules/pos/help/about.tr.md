+++
id = "pos.about"
module = "pos"
lang = "tr"
title = "Tezgâhta satış"
screens = ["pos.sales", "pos.sale", "pos.tills"]
asks = ["kasada satış yapmak", "nakit ve kart almak", "satış yanlış oldu, geri al", "bugün ne kadar aldık"]
+++
Tezgâh satışı tek adımda yapılır: müşterinin aldıklarını eklersiniz, ödemeyi alırsınız; mal kasanın rafından çıkar, defterlere gelir, KDV, nakit ve kart yazılır.

## Nasıl yapılır
1. Bir kez, yönetici **Ticari** altında **Kasalar**'dan bir kasa ekler: adı ve sattığı raf; raf, çalıştığınız şirketin olmalıdır.
2. **Tezgâh satışları**'nda kasanın oturumu kapalıysa **Oturumu aç**'a tıklayın. Açık oturumu olmayan etkin bir kasa seçip **Açılış nakdi**'ni girin.
3. **Satış başlat**'a tıklayıp açık oturumu olan etkin bir kasa seçin. Müşteri seçmek isteğe bağlıdır. Yalnızca tedarikçi olanlar dahil listedeki her cari seçilebilir.
4. Her ürünün kodunu yazın ya da okutun, miktarını girin ve **Ekle**'ye tıklayın. Fiyat ürünün liste fiyatıdır.
5. **Ödemeyi al**'a tıklayın, **Nakit**, **Kart** ya da ikisiyle ödeneni yazın ve onaylayın. Satış numaralanır, varsa para üstü gösterilir.
6. Satıştan **80 mm fişi yazdır** ya da **A4 yazdır**. Sayfada satışın numarası, satırları, orana göre KDV ve ödemeler vardır. Mali fiş değildir. SMS ile göndermek için İletişim gerekir.
7. Faturalama açıkken ve tamamlanmış satışta e-Arşiv için uygun bir müşteri varsa ve henüz fatura yoksa **Fatura kes**, satışın satırlarıyla e-Arşiv taslağı yazar; satış bunu zaten ödemiştir. Yurt dışındaki ya da e-fatura kullanan müşteri reddedilir: o faturayı fatura ekranından yazın. Satış başına bir fatura.

## Bilmekte fayda var
- Liste fiyatı ya da KDV oranı olmayan ürün burada satılamaz; önce ürünün üzerinde belirleyin.
- Liste fiyatından başka fiyatla yalnız yönetici ya da sahip satar.
- Raf bir satırın miktarını karşılamıyorsa satış tamamlanmaz ve raftan hiçbir şey çıkmaz.
- Tamamlanmış satış değiştirilmez. Oturum kapanmadan yönetici ya da sahip gerekçesiyle geri alır: mal rafa döner, para defterlerden çıkar; ya hepsi olur ya hiçbiri. Raf bir satırı kabul etmezse satış tamamlanmış kalır.
- Yarım kalan bir işlemi tamamlamadan önce stokları kontrol edin. Ürünlerin tamamını daha önce stoğa aldıysanız **Stokları değiştirmeden tamamla** seçeneğini kullanın. Her iki seçenekte de eksik muhasebe kayıtları tamamlanır ve ilk gerekçe korunur.
- Satışı geri almak üç şeyi size bırakır: kazandırdığı sadakat puanı kartta kalır, ondan yazılan fatura durur, bağlantıyla alınan ödeme geri gönderilmez.

- Kasa yalnız bir oturumda açıktır: açılışta sayılan nakit, satışlar, sonra sayılan nakit. Her kasanın tek oturumu olur; kapanan oturumun Z raporu değişmez.
- Nakit, kart ve havale ödemeyi paylaşabilir; toplamı tutmaları gerekir ve para üstü nakitten verilir.
- Tek satır veya tüm fiş için **İndirim ver**’e tıklayın. Kasa sınırını (yeni kasalarda %0) aşan indirimler onay ister. Çalışma alanı sahibi **Sistem** altında **Onay kademeleri**’nde **Kasa indirimi** için kademe ekleyene kadar bu indirimler reddedilir.
- PINi olan kasiyer kasaya onunla giriş yapar ve fiş kasiyerin adını yazar. Beş yanlış deneme PINi on beş dakika kilitler.
- **Hızlı tuşlar** ürün kodlarını ve adlarını listeler. Ürün eklemek için kodu yazın veya tarayın.
- Fiş ekran dilinizde basılır.
- Tezgâh kiosku masası olmayan menüdür. Misafir burada ya da paket seçer, ödeme bağıyla ya da kasada öder ve bir sipariş numarası alır. Sipariş personeli bekler. Ekran doksan saniye dokunulmazsa başa döner.
- Bir satışın ödeme bağı açıkken ya da iptal edilmeden süresi dolmuşken satış bekletilir: satır eklenmez ya da çıkarılmaz, indirim ya da bahşiş verilmez, hesap bölünmez. Misafir bağın gösterdiği tutarı ödüyor. Ödeme bağlıysa **Ödeme geldi** ile süresi dolmuş bağı da kontrol edebilirsiniz. Bağ iptal edilince satış yeniden değiştirilebilir.

- Bağlantı yokken yapılan satışlarda kasanın saat farkı düzeltilir ve çalışma alanının saat dilimi esas alınır. Saat bilgisi eksikse, satış zamanı gelecekteyse, satışın üzerinden 30 günden fazla geçmişse, o saatte kasa açık değilse, satışın yapıldığı ay ya da sonraki bir ay kapanmışsa satış sisteme ulaştığı güne kaydedilir. Nedenini satış ekranında görebilirsiniz. Sayımdan sonra gelen satışlar kasa oturumunda ayrıca gösterilir.

- Onay beklemek satış tarihini değiştirmez. Satışa numara verildikten sonra ay kapanırsa satış aynı numarayla işlemin tamamlandığı güne kaydedilir. Kasa oturumunda ilk kasa farkını ve düzeltilmiş tutarı yan yana görebilirsiniz. Sonradan eklenen satışlar günlük hasılata dahildir.

- Bağlantı yokken yapılan satış, rafta yeterli mal görünmese de kaydedilir, çünkü mal dükkândan çıkmıştır. Raftaki miktar sıfırın altına iner. Bunu **Stok durumu** ve **Defter denetimi** ekranlarında görürsünüz. Gelen malın girişini yapınca düzelir. Parti ya da seri numarasıyla takip edilen ürünler kasanın sırasında bekler.
