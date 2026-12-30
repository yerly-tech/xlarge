+++
id = "work_orders.about"
module = "work_orders"
lang = "tr"
title = "İş emirleri: kişilere verilen ve bir başkasınca kapatılan işler"
screens = ["work_orders.list", "work_orders.order", "work_orders.of_card"]
asks = ["bir işi iki kişiye vermek", "kendi işimi neden kapatamıyorum", "hangi işler gecikti"]
+++
İş emri, bir ya da birkaç kişiye verilen bir iştir: denetim, test, kalibrasyon ya da başka bir şey. IS-2026-0001 gibi numaralanır; açık durumdan yapılıyor durumuna geçer, kapanmadan önce onay bekler.

## Nasıl yapılır
1. **Ana iş süreçleri** grubundan **İş emirleri**'ni açın ve **Yeni iş emri**'ne basın. **Başlık**, **Tür**, **Son gün** ve **Kişi** verin, **Yeni iş emri**'ne basın. O kişiye zil üzerinden haber verilir.
2. İşin ekranında, işin verildiği kişi **Başla**'ya basar; iş bitince **Kapatılmasını iste**'ye basıp **Ne yapıldı**'yı yazar.
3. Sonra bir yönetici ya da sahip **Onayla ve kapat**'a basar ya da bir **Gerekçe** ile **Geri gönder**'e basar; işin kişilerine haber verilir.
4. Sahip ya da yönetici **Bir kişiye daha ver** veya **Birini çıkar** ile görevlendirmeyi değiştirir. İlgili kişiye haber verilir. İptal için sahip ya da yönetici **İşi iptal et**'e basıp gerekçeyi yazar.

## Bilmekte yarar var
- Bekleyen isteği yalnızca yöneticiler ve iş yeri sahibi onaylayabilir. Kapatmayı siz istediyseniz onay düğmesi görünmez. Kendi isteğinizi onaylayamazsınız.
- Son günü geçmiş iş, kapatılmadıysa veya iptal edilmediyse listede **Gecikmiş** olarak görünür ve ilk ekranda sayılır.
- Bir kişinin yapılacak işleri personel kartında görünür.
- Kalite modülünü kullanıyorsanız iş kapanmadan ya da iptal edilmeden önce **Uygunsuzluk bağla**, **Olay bağla** veya **Şikâyet bağla** ile ilgili kaydı seçin. Kayıt iş emrinde görünür.
- Kapanmış ya da iptal edilmiş bir iş olduğu gibi saklanır ve asla silinmez.
