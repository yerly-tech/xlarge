+++
id = "agents.assistant"
module = "agents"
lang = "tr"
title = "Asistana iş yaptırmak"
screens = ["agents.assistant", "agents.lendings"]
asks = ["yapay zekaya iş yaptırmak mümkün mü", "asistana yetki nasıl verilir", "yapay zekanın erişimini kapatmak istiyorum"]
+++
**Asistan**, sizin yerinize bir işi sözle yapar: "Ahmet Kimya için iki numune ziyaretlik bir teklif taslağı hazırla" gibi. Yalnız sizin ödünç verdiğiniz yetkiyle çalışır ve çalışma alanının sahibi bir model tanımladıysa görünür.

## Nasıl yapılır
1. Önce **Hesap** grubundan **Asistana ödünç verdiklerim**'i açın, **Asistanın yapabilecekleri** alanından bir yetki kümesi seçip **Ödünç ver** deyin.
2. **Ana iş süreçleri** grubundan **Asistan**'ı açın, **Ne yapsın?** kutusuna isteğinizi yazın ve **Sor** deyin.
3. Asistanın yaptığı her adımı listede görürsünüz; oluşturduğu kayda **Aç** ile gidin.
4. Sizi bekleyen bir adımı incelemek için **Yap** düğmesine basın. Sohbet balonunda kart doğrudan açılır. Teklifin numarası ve yeni satırın fiyatı gibi alanları kontrol edin. Adımı kendi adınıza uygulamak için **Evet, devam et** düğmesine basın. **Vazgeç** ile hiçbir şey gönderilmez. Kart, kaydedilecek olanı gösterir. Siz basmadan önce karttaki bir bilgi, örneğin fiyat değişirse hiçbir şey kaydedilmez; kart yeni değeri gösterir ve yeniden onaylarsınız. **Kaldırılacak** yazısı, adımın boşaltacağı alanı belirtir. Adımın bir bölümü size gösterilemiyorsa adım karttan uygulanamaz.
5. Her değişiklik onayınızı bekler. Bir adım tamamlandığında asistan sonucunu kullanarak sonraki adımı hazırlar. Her adımı ayrı ayrı onaylayın. Vazgeçerseniz veya balonu kapatırsanız istek sona erer. Tamamlanan değişiklikler korunur. Onaydan sonra bağlantı kesilirse yeniden istemeden önce kaydı kontrol edin.
6. Birden fazla şirket varsa kartta şirketin adını kontrol edin. Şirket değiştirirseniz adım bekler. Adımı uygulamak için önceki şirkete dönün. Eski bir kartın süresi dolmuşsa yeniden isteyin.
7. Bazı işlemler ikinci bir kişinin onayını da bekler. Hangileri olduğunu çalışma alanının sahibi **Onay kademeleri** ekranında belirler. Bu işlemlerde düğmeye bastığınızda değişiklik hemen yapılmaz; karar verecek kişiye tek bir istek gönderilir. Kararı görmek için **Onayı kontrol et** düğmesine basın. Asistan ancak bu gruptaki tüm değişiklikler tamamlandığında devam eder. Bir değişiklik reddedilirse durur.

## Bilmeniz gerekenler
- Asistan sizin yapamayacağınız hiçbir şeyi yapamaz; yalnız ödünç verdiğiniz kümedeki işleri yapar ve saatte belli sayıda çağrıyla sınırlıdır.
- Ödüncü **Geri al** ile istediğiniz an geri alırsınız; asistan hemen durur.
- Onayladığınız her değişiklik denetim günlüğüne sizin adınızla yazılır.
- Asistanın yazdığı bir otomasyon kuralı, siz onaylamadan kaydedilmez.
- Asistan, kayıt atan, ödeme yapan ya da dışarıya gönderen zamanlanmış bir işin hemen çalışmasını isteyemez; o işi bir kişi başlatır.
