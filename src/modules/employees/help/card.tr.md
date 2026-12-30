+++
id = "employees.card"
module = "employees"
lang = "tr"
title = "Çalışan kartı açmak"
screens = ["employees.list", "employees.form", "employees.card", "employees.positions", "employees.position_form", "employees.org_chart", "employees.settings"]
asks = ["yeni işe başlayan personeli kaydetmek", "çalışanın amirini belirlemek", "listede olmayan bir unvan eklemek"]
+++
Çalışan herkesin bir kartı olur; laboratuvar sonuçları, kalibrasyonlar ve bakım işleri kişiyi bu karttan tanır. Kartları Sahip ya da Yönetici açar.

## Nasıl yapılır
1. Menüde **Kurumsal** altında **Çalışanlar**'ı açın ve **Çalışan ekle**'ye basın.
2. **Ad soyad**'ı yazın; gerekirse **İş telefonu**, **Pozisyon**, **Departman** ve **İşe giriş** gününü girip **Kaydet**'e basın.
3. Listede kişiye tıklayın. **Çalışan** ekranında **Yönetici**'yi ve diğer bilgileri değerin üstüne tıklayarak girin.
4. Pozisyon listede yoksa **Pozisyonlar** altında **Pozisyon ekle**'ye basın. **Kod** ve **Yaka** bilgilerini girin. **Ad soyad** kutusuna pozisyonun adını yazıp kaydedin.

## Bilmeniz gerekenler
- Kartta iş bilgileri, yetkinlikler ve özgeçmiş satırları görünür. **Etiketler** altında etiket ekleyin. Etiket varsa kartta **Etiketleri yaz**'ı açın. Mevcut etiketler seçili gelir. Etiketleri işaretleyin veya işaretlerini kaldırın. Seçimin tamamını kaydedin. Çalışan listesini **Etiket** alanından süzün.
- Kimse kendi yöneticisi olamaz ve yöneticilik zinciri kendi üstüne dönemez.
- Değişiklik kaydı iş telefonunun değiştiğini yazar, numaranın kendisini yazmaz.
- Pozisyon kodu büyük harfle yazılır, tektir ve sonradan değişmez. Yeni bir çalışma alanında hazır pozisyonlar bulunur.
- Kart ve pozisyon silinmez.
- Kartın altında **Ona bağlı çalışanlar** ve kartta kimin neyi ne zaman değiştirdiği görünür. **Kurumsal** altındaki **Organizasyon şeması** herkesi bir ağaç olarak gösterir.
- Çalışan ayarlarını yalnızca sahip değiştirebilir. Onay açıksa **Ayrıldı olarak işaretle** ile kart ancak ikinci bir yönetici onaylayınca arşivlenir.
