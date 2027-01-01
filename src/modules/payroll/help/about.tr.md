+++
id = "payroll.about"
module = "payroll"
lang = "tr"
title = "Bordro: parametreler, ücret kartları, aylık dönem ve bordro pusulaları"
screens = ["payroll.runs", "payroll.run", "payroll.payslip", "payroll.payslips", "payroll.cards", "payroll.card", "payroll.rates", "payroll.rate", "payroll.settings"]
asks = ["bu ayın bordrosunu hazırlamak", "bu yılın bordro parametrelerini yüklemek", "birine zam yapmak", "bordro pusulamı görmek", "bu ay gelir vergisi neden yüksek"]
+++
Bordroyu sahip ya da yönetici, sahibin kabul ettiği parametrelerle hazırlar. Ay sonunda geçerli ücret kartı olan çalışanlar bordroya girer. Arşivlenenler alınmaz. **Gerçek bordrodan önce mali müşavirinize kontrol ettirin.**

## Nasıl yapılır
1. **Sistem** grubunda **Bordro parametreleri**'ni açın. **Parametre dosyası yükle** bir yılın parametrelerini (Türkiye, 2026 ve yayımlandığı kadarıyla 2027) okunduğu adresle yazar; ikincil kaynak işaretlidir. Henüz yayımlanmamış bir tutar tahmin verilmeden adıyla listelenir ve ona ihtiyaç duyan ay hesaplanmaz. Ya da **Yeni parametre** ile kendiniz yazın. Henüz hiçbir şey hesaplanmaz.
2. **Bordro ayarları** bölümünü yalnızca sahip değiştirebilir. Oranları o günlere uygulamak için **Dönemi kabul et** düğmesini yalnızca sahip görür.
3. **Bordro** ekranında **Ücret kartları**'nı açın. **Yeni ücret kartı** ile aylık brüt ücreti ve başlangıç tarihini girin. Zam için daha ileri tarihli bir kart açın. Her kartın ay içinde geçerli olduğu günler ayrı hesaplanır. Bu günlerin sonuncusunda geçerli bir sözleşme varsa sözleşmedeki ücret esas alınır. Tam ay 30 SGK günü sayılır. İlk kart ay içinde başlarsa yalnız o tarihten itibaren gün sayılır. Yemek, yol ve engellilik derecesi ay sonunda geçerli karttan alınır. Kapanmış aylar değişmez.
4. **Bordro**: bir ay için **Yeni dönem**, sonra **Hesapla**. Her rakamı görmek için bir satırı açın; taslakken ücret dışında ödeneni **Değiştir** ile yazın.
5. **İncelendi**, sonra **Ayı kapat**: bordro pusulaları kesinleşir, muhasebeye bir kez kaydedilir.

## Bilmekte yarar var
- Yeni bir parametre dosyası kabul ettiğiniz bir değeri düzeltirse **Bordro parametreleri** ikisini de gösterir. Kabul edilmiş bir parametre için **Dosyadaki değeri al**'a yalnızca sahip basabilir. Kapanmış aylar eski değerle kalır, sonraki günler sahibin kabulünü bekler.
- Parametrenin başlangıç tarihi zorunludur. Bitiş tarihini boş bırakabilirsiniz. Her gün için o gün geçerli olan parametre kullanılır.
- Gelir vergisi yılın o güne kadarki matrahıyla hesaplanır; asgari ücretin kendi gelir ve damga vergisi istisnadır. İstisna, kişinin bu işe başladığı aydan sayılır (personel kartındaki işe giriş günü, yoksa ilk ücret kartı); ara verilen aylar sayılmaz.
- Kapanmış bir ay, istisnayı Ocak'tan saydığı için eksik vergi kestiyse **Hesapla** bunu söyler: kimin, hangi ayı, ne kadar. Kapanmış ay olduğu gibi kalır; mali müşavirinizle düzeltin.
- Asgari ücretin altında kazanan kişinin primi asgari ücret üzerinden hesaplanır: aradaki farkın işçi payını da işveren öder, kişiden yalnız kazandığının primi kesilir.
- Bir şirket bir ayı bir kez çalıştırır. Kapanmadan **Dönemi iptal et** o şirketin ayını geri verir.
- Herkes, ay kapanınca kendi bordro pusulalarını **Bordrolarım**'da görür.
- Ücret kartları ve bordro pusulaları, kişi silinmeyi istese de 10 yıl saklanır.
- Haftalık fazla mesai normalde pazar gününün denk geldiği ayda ödenir. İşten ayrılan kişinin son haftasını o ay ödemek için bordroyu hesaplamadan önce son sözleşmesinin bitiş tarihini girin. Arada bir ay atlansa da kalan tutar sonraki bordroya eklenir.
- Bordroda adlar ve pazartesi tarihleri görünüyorsa kapatmadan önce o haftaları eski pusulalarla karşılaştırın. Eksik tutarı ek ödemeye ekleyin.
- Çalışanlar işten ayrıldıkları ayın bordrosuna da girer. Onaydan önce kimlerin hangi nedenle bordroya alınmadığını kontrol edin. O yıl için resmî tatil girilmemişse her satırdaki yemek ve yol yardımı günlerini gözden geçirin. İşten ayrılış günü ücrete dahildir. Çalışan geri dönerse arada geçen günler için ücret hesaplanmaz. Yemek ve yol yardımı için girdiğiniz gün sayısı korunur. Bu sayı bordronun kapsadığı gün sayısını aşarsa uyarı görürsünüz.
