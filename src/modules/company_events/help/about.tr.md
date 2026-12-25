+++
id = "company_events.about"
module = "company_events"
lang = "tr"
title = "Etkinlikler: şirketin etkinlikleri ve kimin geleceği"
screens = ["company_events.list", "company_events.event", "company_events.door", "company_events.types", "company_events.badges", "company_events.badge"]
asks = ["ekip toplantısı planlamak", "geleceğimi söylemek", "bir etkinliği iptal etmek", "etkinlik türü yapmak"]
+++
**Etkinlik**, şirketin düzenlediği bir şeydir: bir toplantı, bir bilgilendirme, birlikte bir izin günü. Herkes, bir ekip ya da bir bölüm içindir; kişiler gelip gelmeyeceklerini söyler.

## Nasıl yapılır
1. **Kurumsal** grubundan **Etkinlikler**'i açın ve **Yeni etkinlik**'e basın. **Başlık**, **Başlangıç** ve **Bitiş**, **Nerede** ve **Kimin için** olduğunu yazıp **Yeni etkinlik**'e basın.
2. Etkinliğin ekranında **Geliyorum**'u işaretleyin ya da boş bırakın ve **Yanıtımı kaydet**'e basın. Etkinlik açıkken (yeni, rezerve, duyuruldu) yanıtınızı değiştirebilirsiniz.
3. Düzenleyen ya da bir yönetici **Etkinliği iptal et**'e basıp bir **Gerekçe** verir: gelecek olanlara haber verilir.
4. Etkinlik listesi bir tahtadır: yeni, rezerve, duyuruldu, yapıldı, iptal. Sürükleyin ya da kartındaki **Durum**'u değiştirin. Olup bittikten sonra yapıldı işaretleyin.
5. Kapıda **Kapı**'yı açın, biletin kodunu okutun ya da yazın ve **Giriş yap**'a basın. İlk okuma o kişiyi içeri alır. İkincisi, daha önce ne zaman giriş yaptığını söyler. İptal edilmiş ya da ödemesi olmayan bir bilet reddedilir.
6. Etkinlik açıkken **Oturum ekle**'ye basın. Bir **Başlık**, **Başlangıç** ve **Bitiş**, bir **Salon**, **Konuşmacılar** (bir ad ya da virgülle ayrılmış birkaç ad), **Özgeçmişler** (her konuşmacı için bir tane; yalnızca --- olan bir satır ikisini ayırır), **Fotoğraflar** (her konuşmacı için bir http adresi) ve **Etiketler** yazın. Bir kursun sınavı bu oturumunsa, o kursun **Sınav** kodunu yazın. **Canlı bağlantı**, ziyaretçinin açabileceği bir adrestir. Oturum sürerken herkese açık sayfa şimdi canlı der ve bu adresi gömer. Buradan yayın yapılmaz. Herkese açık sayfa bu programı, her konuşmacının özgeçmişini ve fotoğrafını ve etiketleri gösterir ve sınav kodu o kursa bağlanır. Oturum bittikten sonra herkese açık sayfa o kursun sorularını, yanıtlar olmadan, gösterir ve her kişiyi bir kez sayar.
7. Açıkken **Stand türü ekle**'ye basıp bir ad, **Fiyat (en küçük birim)** ve **Kaç tane** yazın. **Sponsor ekle**'ye basıp bir ad, bir **Düzey** ve varsa bir **Logo** adresi yazın. Herkese açık sayfa sponsorları ve standları gösterir.
8. **Etkinlik türleri**'nde bir şablon yapın: bir ad, kaç **Koltuk**, varsayılan biletler, sorular ve postalar. Yeni bir etkinlik o türü seçer ve varsayılan biletlerini, sorularını ve postalarını alır. Her posta, onaylı bir kayda bir kez gider: kayıttan sonra, etkinlikten birkaç saat ya da gün önce, ya da ardından.
9. Etkinlik açıkken **Soru ekle**'ye basın. Soru yazıdır, tek seçim ya da birkaç seçimdir; her kayda ya da her katılımcıya sorulur. Kayıt yanıtları saklar. **Yanıtları dışa aktar** onları indirir.
10. Etkinlikte **Rozetler**'e basın. Onaylı her kayıt bir rozettir: kişinin adı, şirketi, bilet ve bilet kodunun karekodu. **Tüm rozetleri yazdır** her biri için bir sayfadır. Bir satırı açın, **Şirket**'i yazıp **Şirketi yaz**'a basın, sonra **Bu rozeti yazdır**.

## Bilmekte yarar var
- Bir ekip için olan etkinliği ekibin üyeleri ve lideri yanıtlar; bir bölüm için olanı personel kartı o bölümde olanlar.
- Her etkinlik, çalışma alanının diğer tarihleriyle birlikte aylık takvimdedir.
- Bir etkinlik asla silinmez, yalnızca iptal edilir.
- Duyurulmuş ve henüz bitmemiş etkinlikler, herkese açık sitede `/events` adresinde listelenir: tarih, yer, kalan yer ve o etkinliğin sayfasına bağlantı.
- Her stand kendi başına `/events/<id>/booths` adresinde ayrılır. Ücretsiz olan hemen tutulur. Ücretli olan, biletteki ödeme gibi, ödeme bitene kadar ayrılır. İki ayırtma bir standı tutamaz.
- Bir katılımcının açıklaması, site bağlantısı ve standı vardır. Herkese açık sayfa `/events/<id>/exhibitors/<sponsor>` adresindedir; liste `/events/<id>/exhibitors` adresindedir.
