+++
id = "payroll.about"
module = "payroll"
lang = "tr"
title = "Bordro: parametreler, ücret kartları, aylık dönem ve bordro pusulaları"
screens = ["payroll.runs", "payroll.run", "payroll.payslip", "payroll.payslips", "payroll.cards", "payroll.card", "payroll.rates", "payroll.rate", "payroll.settings"]
asks = ["bu ayın bordrosunu hazırlamak", "bu yılın bordro parametrelerini yüklemek", "birine zam yapmak", "bordro pusulamı görmek", "bu ay gelir vergisi neden yüksek"]
+++
Bir **dönem**, bir ayın bordrosudur: **ücret kartı** olan herkes için bir satır, sahibin kabul ettiği **parametrelerle** kuruşuna kadar hesaplanır. **Gerçek bordrodan önce mali müşavirinize kontrol ettirin.**

## Nasıl yapılır
1. **Sistem** grubunda **Bordro parametreleri**'ni açın. **Parametre dosyası yükle** bir yılın parametrelerini (Türkiye, 2026 ve yayımlandığı kadarıyla 2027) okunduğu adresle yazar; ikincil kaynak işaretlidir. Henüz yayımlanmamış bir tutar tahmin verilmeden adıyla listelenir ve ona ihtiyaç duyan ay hesaplanmaz. Ya da **Yeni parametre** ile kendiniz yazın. Henüz hiçbir şey hesaplanmaz.
2. Sahip bunları okur ve **Dönemi kabul et**'e basar: o günlerin dönemleri artık bunlarla hesaplanır.
3. **Ücret kartları**: **Yeni ücret kartı** bir kişiye bir günden itibaren aylık brüt ücret verir; nakdî yemek, yol ve engellilik derecesiyle. Zam, daha sonraki bir günden yeni karttır. Ayın içinde başlayan bir kart ayı böler: ondan önceki günler önceki kartın ücretiyle ödenir ve ay yine 30 SGK günü sayılır. Yalnız ayın ilk gününde kartı olmayan kişi, o ay işe girmiş gibi kendi günleri kadar ödenir. Yemek, yol ve engellilik, ayın son gününde geçerli kartınkidir. Sonraki bir kart kapanmış bir ayı asla değiştirmez.
4. **Bordro**: bir ay için **Yeni dönem**, sonra **Hesapla**. Her rakamı görmek için bir satırı açın; taslakken ücret dışında ödeneni **Değiştir** ile yazın.
5. **İncelendi**, sonra **Ayı kapat**: bordro pusulaları kesinleşir, muhasebeye bir kez kaydedilir.

## Bilmekte yarar var
- Yeni bir parametre dosyası kabul ettiğiniz bir değeri düzeltirse **Bordro parametreleri** ikisini de gösterir. Parametreyi açıp **Dosyadaki değeri al**'a basın: kapanmış aylar eski değerle kalır, sonraki günler sahibin kabulünü bekler.
- Bir parametre ilk ve son günü olan bir satırdır. Ay içinde değişirse her gün kendi satırıyla sayılır.
- Gelir vergisi yılın o güne kadarki matrahıyla hesaplanır; asgari ücretin kendi gelir ve damga vergisi istisnadır. İstisna, kişinin bu işe başladığı aydan sayılır (personel kartındaki işe giriş günü, yoksa ilk ücret kartı); ara verilen aylar sayılmaz.
- Kapanmış bir ay, istisnayı Ocak'tan saydığı için eksik vergi kestiyse **Hesapla** bunu söyler: kimin, hangi ayı, ne kadar. Kapanmış ay olduğu gibi kalır; mali müşavirinizle düzeltin.
- Asgari ücretin altında kazanan kişinin primi asgari ücret üzerinden hesaplanır: aradaki farkın işçi payını da işveren öder, kişiden yalnız kazandığının primi kesilir.
- Bir şirket bir ayı bir kez çalıştırır. Kapanmadan **Dönemi iptal et** o şirketin ayını geri verir.
- Herkes, ay kapanınca kendi bordro pusulalarını **Bordrolarım**'da görür.
- Ücret kartları ve bordro pusulaları, kişi silinmeyi istese de 10 yıl saklanır.
- Haftalık fazla mesai normalde pazar gününün denk geldiği ayda ödenir. İşten ayrılan kişinin son haftasını o ay ödemek için bordroyu hesaplamadan önce son sözleşmesinin bitiş tarihini girin. Arada bir ay atlansa da kalan tutar sonraki bordroya eklenir.
- Bordroda adlar ve pazartesi tarihleri görünüyorsa kapatmadan önce o haftaları eski pusulalarla karşılaştırın. Eksik tutarı ek ödemeye ekleyin.
