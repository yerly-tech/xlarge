+++
id = "purchase.return"
module = "purchase"
lang = "tr"
title = "Tedarikçiye mal iade etmek"
screens = ["purchase.returns"]
asks = ["Tedarikçiye mal nasıl iade edilir?", "Mal kabulden malı geri göndermek", "İade faturası nerede?", "Mal kabulden ne kadar iade edilebilir?"]
+++
Bir mal kabulle gelen mal tedarikçisine geri gönderilebilir. **Tedarikçiye iadeler** ekranı her iadeyi en yeniden eskiye listeler; iade, yanındaki faturayı yazar.

## Nasıl yapılır
1. Menüde **Ticari** altında **Tedarikçiye iadeler**'i açın ve **Tedarikçiye iade et**'e tıklayın.
2. **Mal kabul** alanında malı geri gidecek mal kabulü seçin. Seçici siparişi, ürünü, miktarı ve kabul gününü en yeniden eskiye gösterir.
3. Geri gidecek **Miktar**'ı mal kabulün biriminde yazın. Bu, o mal kabulden kalandan fazla olamaz.
4. **Neden**'i, sonra malın tedarikçideki **Tedarikçinin fatura numarası** ve **Tedarikçi faturasının tarihi** bilgisini yazın.
5. Kaydedin. İade TIA-2026-0001 gibi bir numara alır ve tedarikçisi, siparişi, ürünü, miktarı, **Çıkan maliyet** (çalışma alanının para biriminde) ve **İade günü** ile listelenir.
6. İade, **Tedarikçiye iade (İADE)** türünde bir taslak fatura yazar. **Faturalar** altında tedarikçinin adını arayıp taslağı açın; **Tedarikçinin faturası** iadenin adlandırdığı faturadır. **Faturayı kes**'e, sonra **Evet, devam et**'e tıklayın. Kesilen fatura numarasını alır ve artık değişmez.

## Bilmekte fayda var
- Bir iade bir mal kabulü kapsar. Mal kabul tek bir satırın malıdır; iki mal kabulden gelen mal iki iadeyle geri gider.
- Bir mal kabul satırından, mal kabulün getirdiğinden daha fazlası geri gidemez; daha önce iade edilenler düşülür. Malının tamamı geri gitmiş bir mal kabul, hiç kalmamış olarak seçicide durur.
- Mal, mal kabulün koyduğu raftan, varsa partisinden çıkar. Çalışma alanının kendi para biriminde iade faturasının KDV hariç toplamıyla çıkar: adlandırdığı tedarikçi faturası siparişten farklı bir fiyat istemişse o fiyatla. Başka bir para biriminde geldiği maliyetle, miktara göre oranlanarak çıkar. **Çıkan maliyet** her zaman malın geldiği maliyeti gösterir. Malın sonuncusu çıkarken rafın değeri bundan fazla ya da azsa, fark bir kez satılan malın maliyetine (621) yazılır.
- Defterde, kesilen iade faturası tedarikçiye borcunuzu (320) toplamı kadar, stok hesabını (153) malın raftan çıktığı tutar kadar düşürür. Sipariş başka bir para birimindeyse ve kur mal geldiğinden beri değiştiyse, fark aynı fişe yazılır: kâr 646'ya, zarar 656'ya.
- İade faturası tek satır taşır; mal alındığı gibi: satırın indiriminden sonraki fiyat, KDV oranı ve geri giden miktar, siparişin para biriminde. Adlandırdığı tedarikçi faturası burada siparişten farklı bir fiyat ya da KDV ile girilmişse satır o faturanınkini alır: malın tamamı geri giderse o faturada ödenecek bir şey kalmaz. Kâğıttaki KDV satırın oranına uymuyorsa satır, o KDV'nin denk geldiği oranı gösterir. Faturası mühürlüdür: tedarikçisi, para birimi ve satırları elle değiştirilmez, taslağı da silinemez. Notu iadenin numarasını ve nedenini yazar.
- Tedarikçinin faturasını adlandıran iade, o tedarikçi faturasında açık kalanı iade faturasının toplamı kadar düşürür. Başka bir numarayı adlandıran iade düşürmez.
- İade ya bütünüyle olur ya hiç olmaz. Bir parçası reddedilirse mal rafta kalır, fatura yazılmaz ve iade numarası harcanmaz; iletinin söylediğini düzeltip yeniden gönderebilirsiniz. Kartında artık tedarikçi yazmayan bir firma böyle bir nedendir: iade faturasının yazılacağı kimse yoktur.
- Kalandan fazlası **Mal kabulden kalandan fazla: en çok … iade edilebilir.** ile reddedilir. Sıfır ya da altındaki miktar **Miktar sıfırdan büyük olmalı.** ile reddedilir. Neden ve numara boş bırakılamaz (**Bu alan boş bırakılamaz.**); tarih olmayan gün **Günü tarih olarak yazın.** ile reddedilir.
- İade, siparişin şirketine aittir. Başka şirket iadeyi listelemez ve açamaz (**Böyle bir iade yok.**), mal kabulü seçicide görmez ve iade edemez (**Böyle bir mal kabul yok.**).
