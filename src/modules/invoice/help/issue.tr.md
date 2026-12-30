+++
id = "invoice.issue"
module = "invoice"
lang = "tr"
title = "Fatura kesmek"
screens = ["invoice.invoices", "invoice.invoice", "invoice.identity"]
asks = ["e-fatura nasıl kesilir", "siparişten fatura oluşturmak", "yanlış kesilen faturayı iptal etmek"]
+++
Fatura, müşteriye neyi faturaladığınızı söyler. Elle ya da onaylanmış bir satış siparişinden taslak olarak yazılır; kesildiğinde numarasını alır ve artık değişmez.

## Nasıl yapılır
1. Menüde **Ticari** altında **Faturalar**'ı açın.
2. Siparişten fatura için **Satış siparişini faturala**'ya tıklayıp **Satış siparişi**'ni seçin; satırlar, para birimi ve not siparişten gelir. Elle fatura için **Yeni fatura**'ya tıklayın, **Müşteri** (yalnızca tedarikçi olanlar görünmez) ve **Vade (gün)** girin.
3. Taslakta **Satır ekle** ile **Ürün** veya **Açıklama**, **Miktar**, **Birim fiyat** ve **KDV** girin.
4. Fatura başka bir para birimindeyse **TCMB döviz alış kuru** alanına günün kurunu yazın.
5. Satışa bir satır ekledikten sonra **Faturayı kes**'e tıklayıp **Evet, devam et** deyin. Fatura EAR2026000000001 gibi bir numara alır.
6. Kesilen faturayı **PDF olarak indir** ya da **UBL-TR dosyasını indir** ile alın.

## Bilmeniz gerekenler
- **Vergi etiketini yeniden yaz** ile seçtiğiniz gün ve sonrasında kesilen faturaların beyan etiketini değiştirebilirsiniz ve değişen satırlar kaydedilir.
- **Bu cariyle işler** bölümünde **e-Fatura kullanıcısı**, **e-Fatura senaryosu** ve **Mali konum**’un hemen üstündeki **Ülke**’yi ayarlayın. Fatura türü e-Fatura kullanıcıları için **e-Fatura**, yurt dışına mal satışında **İhracat**, diğerlerinde **e-Arşiv** olur. **İhraç kayıtlı** taslağın türü IHRACKAYITLI olur.
- Bir satırda **Miktar** çarpı **Birim fiyat**, indirimden önce, 1.000.000.000.000.000 (1 katrilyon) sayısının altında kalmalıdır. Daha büyük satır eklenmez: miktarı ya da fiyatı düşürün veya satırı birkaç satıra bölün.
- e-Fatura için iki şirketin de vergi numarası, **Şehir** ve **İlçe** bilgisi, kişi için ayrıca **Adı** ve **Soyadı** gerekir. Biri eksikse kesim, kimin hangi bilgisinin eksik olduğunu söyler ve numara almaz. Taslak, eksiği ne olursa olsun kaydedilir.
- e-Arşiv faturası için **Fatura kimliği** ekranında kendi unvanınız ve vergi numaranız, müşteri için de şu ikisinden biri gerekir: vergi ya da kimlik numarası, veya **Adı** ve **Soyadı**. Numara yok, iki ad varsa dosyaya, numarasını vermeyen müşteri için kullanılan 11111111111 yazılır.
- Numara alınmadan önce, türü ne olursa olsun yazılacak dosya vergi idaresinin kurallarıyla denetlenir; alacak ve borç dekontu da öyle. Reddedilecek olan şey, satırı ya da tarafıyla birlikte sözle söylenir; onu düzeltip yeniden kesin.
- KDV’siz satır için gerekçe gerekir. **Mali konumlar**'da uygun **İstisna** kodu olan konumu açın. Carinin **Mali konum** alanında bu konumu adıyla seçin. Bu ekranlarda henüz yeni istisna kodu girilemez.
- Bedelsiz numunede ve tamamı indirilmiş satırda da, oranı ne olursa olsun KDV yoktur. Faturada o oranda başka ücretli satır yoksa ona da kod gerekir: genellikle 351, istisna olmayan diğer.
- 555 kodu yalnız her satırında KDV olan faturada kullanılır: KDV'siz satırla ve kamu faturasında kullanılmaz. Nakit yuvarlama açıksa fark bir satırda değil toplamlarda durur. **İhraç kayıtlı** faturada tevkifat olmaz; 702 kodu ise henüz gönderilemez, çünkü istediği DİİB satır kodunun satırda yeri yok. Özel matrahlı satışın 801–812 kodlarıyla da burada henüz fatura kesilemez.
- İhracat taslağında **Teslim şekli** ve **Gönderim şekli** seçip **Teslim bilgisini sakla**'ya tıklayın: ihracat dosyası ikisini de, ürünün gümrük kodunu, müşterinin **Şehir** bilgisini ve sizin **Vergi dairesi** bilginizi de ister. Biri eksikse kesim onu sorar ve numara almaz. Nakit yuvarlama açıksa fark bir satırda değil ihracatın toplamlarında durur, çünkü satır gümrük kodu isterdi.
- Yurt dışına satılan hizmet ihracat faturası değildir: bütün satırların ürünü hizmetse fatura 302 istisna koduyla e-Arşiv olur ve teslim şekli sorulmaz. Serbest bölgedeki e-Fatura kullanıcısı müşteriye e-Fatura kesilir.
- **Otomatik kayıt** **Seçilen günde** olan ve carisinde **İleri tarihli taslaklar kendi gününde kaydolsun** açık olan taslak kendiliğinden kesilir. İkisini de kaydederken, carinin e-Fatura için eksiği varsa söylenir. Gününde kesilemeyen taslak taslak kalır, nedenini üstünde yazar ve yöneticilere bildirilir; öbür taslaklar ve tedarikçi faturaları işlenir, bu taslak ertesi gün yeniden denenir.
- Müşteri siparişin ön ödemesini yapmadan önce, faturasının isteyeceği her şey sorulur; kesilemeyecek bir fatura için kimseden para alınmaz. Fatura yine de kesilemezse para kayıtta kalır: iletinin söylediği eksiği giderin, sonra siparişi yeniden onaylayın. KDV'siz ön ödeme, istisna kodunu müşterinin **Mali konum** kaydından alır.
- Yeni ön ödemeler ön ödeme faturasına otomatik olarak kaydedilir ve son faturadan bir kez düşülür. Tahsilatın kaydı bekliyorsa ancak kayıttan sonra kısmi iade yapabilirsiniz. Tutarın tamamını yine de iade edebilirsiniz. Sipariş onaylanmışsa ön ödeme faturası açık kalır; gerekmiyorsa siz iptal edin. Eski ödemeleri elle kaydetmeden önce defterlerinizi kontrol edin.
- Yurt dışındaki müşterinin faturasında KDV olmaz. İhracat mali konumu sıfır oranını yazar ve 301 istisna kodunu, hizmette 302'yi doldurur; bir cari ya da bir ülke başka bir konum adlandırabilir.
- Çalışma alanındaki başka bir şirkete kesilen fatura, numarasını aldığı anda o şirketin faturasını da yazar: satırları, neti, KDV'si, yuvarlaması, toplamı, tevkifatı, tarihleri ve para birimi aynıdır; hiçbir şey yeniden hesaplanmaz. Kesilmeyen fatura karşıda fatura bırakmaz; fatura iptal edilirse karşıdaki de taslakken iptal edilir. Diğer şirketin işlediği fatura değişmez: başka bir müşteri için ya da başka tutarlarlaysa fatura kesilmez ve ileti o şirketin adını söyler.
- Kesilen fatura değişmez ve silinmez. Yanlışsa **Faturayı iptal et** ile iptal edilir ve numarasını korur; tahsilatı ya da iadesi olan fatura, bunlar iptal edilmeden iptal edilemez. Tamamı geri verilmiş bir tahsilat buna engel olmaz. Fiyat farkı notu varsa iptal edemezsiniz. **Borç dekontu kes** için satış faturasında peşinat dışında tutarı sıfırdan büyük bir satır gerekir.
- Kesilen fatura, her satırın netini, KDV'sini ve tevkifatını kesildiğinde gösterildiği gibi tutar; fiyatların KDV'yi içerip içermemesi, yuvarlama ya da bir ürün sonradan değişse bile faturada ve bildirdiği KDV'de hiçbir şey değişmez. Taslak bugünün ayarlarını izler.
- Vergi idaresinin dosyası iki ondalık basamak alır; bu yüzden Kuveyt dinarı gibi üç basamaklı bir para biriminde fatura, taslaktan itibaren iki basamağa yuvarlanır. Ekran, dosya ve defter aynı tutarları gösterir. Üçüncü basamağı olan bir ön ödeme ya da indirim reddedilir ve ileti satırını söyler.
- Taslak **Taslağı sil** ile atılabilir; siparişi yeniden faturalanabilir.
- Faturalarda yazan şirket bilgilerini sahip ya da yönetici **Sistem** altındaki **Fatura kimliği** ekranında girer.
- Peppol, XRechnung, CII ve Factur-X dosyalarının müşteriye ödeme için gösterdiği banka hesabı şirketin kendi hesabıdır: **Banka hesapları** altında, faturanın para birimindeki arşivlenmemiş tek hesap; sahip ya da yönetici **Banka hesabı ekle** ile ekler. Fatura kesildiğinde faturaya kopyalanır ve sonra ne değişirse değişsin basıldığı gibi kalır. Bir cariye kaydedilen hesap hiçbir zaman satıcının hesabı olmaz. O para biriminde böyle iki hesap varsa ya da hiç yoksa dosyalar hesap göstermez.
