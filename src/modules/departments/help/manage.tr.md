+++
id = "departments.manage"
module = "departments"
lang = "tr"
title = "Departman eklemek ve kapatmak"
screens = ["departments.list", "departments.form", "departments.department", "departments.closed"]
asks = ["yeni bölüm oluşturmak", "bölüm kodunu değiştirmek mümkün mü", "kullanılmayan bölümü silmek"]
+++
Departmanlar kalite, üretim veya laboratuvar gibi bölümlerdir.

## Nasıl yapılır
1. Menüde **Kurumsal** altında **Departmanlar**'ı açın ve **Departman ekle**'ye basın.
2. Kısa bir **Kod**, bir **Ad** ve gerekirse **Açıklama** yazıp **Kaydet**'e basın.
3. Adı ya da açıklamayı düzeltmek için listede departmana tıklayın ve **Departman** ekranında değerin üstüne tıklayın.
4. Kapanan bir departman için aynı ekranda **Kapat**'a basın. Olağan listeden çıkar. **Kapalılar dahil**'e basın, departmanı açın ve geri getirmek için **Yeniden aç**'a basın.
5. **Çalışanlar** kullanılıyorsa departman ekranında **Başı ve çalışanları** bölümüne bakın.

## Bilmeniz gerekenler
- Kod en çok 24 karakterdir, çalışma alanında tektir ve büyük harfle saklanır; "qa" ile "QA" aynı koddur.
- Kod verildikten sonra değiştirilemez. Kod yanlışsa departmanı kapatıp yenisini açın; kapalı departmanın kodu da tekrar kullanılamaz.
- Departman silinmez, kapatılır ve kaydı saklanır. **Kapalılar dahil** ile listede görebilirsiniz.
- Aynı departmanı iki kişi aynı anda değiştirirse sonraki kayıt reddedilir; ekranı yeniden açıp tekrar deneyin.
- Ekranın altında kimin neyi ne zaman değiştirdiği görünür.
