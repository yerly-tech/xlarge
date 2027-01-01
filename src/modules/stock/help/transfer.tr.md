+++
id = "stock.transfer"
module = "stock"
lang = "tr"
title = "Raflar arasında stok taşımak"
screens = ["stock.transfers", "stock.transfer_document"]
asks = ["Stoğu bir raftan başka bir rafa nasıl taşırım?", "Gönderilen transfer nerede?", "Transferi nasıl iptal ederim?", "İki şirket arasında transfer yapılır mı?"]
+++
Transfer, malı bir raftan başka bir rafa iki adımda taşır: siz gönderirsiniz, malı alan kişi de sonra teslim alır. Arada mal yoldadır ve hiçbir rafta değildir.

## Nasıl yapılır
1. Menüde **Ticari** altında **Transferler**'i açın ve **Yeni transfer**'e tıklayın.
2. **Nereden**'de malın çıkacağı rafı, **Nereye**'de diğer rafı seçin, isterseniz **Not** yazın ve yine **Yeni transfer**'e basın. TRF-2026-0001 gibi numaralı transfer **Taslak** olarak açılır.
3. Her ürün için **Satır ekle**'ye tıklayın; **Ürün**, parti ile tutuluyorsa **Parti** ve **Miktar** girin.
4. İlk satırdan sonra **Gönder** görünür. Liste tamamlanınca **Gönder**'e tıklayıp **Evet, devam et** deyin. Mal ilk raftan çıkar ve transfer **Yolda** görünür.
5. Mal varınca transferi **Transferler**'den açın, **Teslim al**'a tıklayıp **Evet, devam et** deyin. Mal ikinci rafa girer ve transfer **Teslim alındı** görünür.

## Bilmeniz gerekenler
- Transfer kendi raflarınızdan birinden başka birine gider. Gönderilmeden önce en az bir satırı olmalıdır.
- Yalnız taslağın satırları değişir: gönderilen neyse varan odur. Taslak **Transferi iptal et** ile bırakılabilir; gönderilen transfer iptal edilemez, yalnız teslim alınır.
- Bir raf elindekinden fazlasını gönderemez.
- Transfer yoldayken malı hiçbir rafta değildir ve çıkış yapılamaz. Stok o yere yalnız transferle girer ve yalnız transferle çıkar.
- Mal, ilk raftan çıktığı andaki maliyetini taşır. Yoldayken olan bir giriş, vardığı maliyeti değiştirmez.
- **Gönderildi** ve **Teslim alındı** her adımın gününü gösterir.
- Transfer, çıktığı rafın şirketine aittir; onu yalnız o şirketin kişileri görür ya da ilerletir. Yalnız çalıştığınız bir şirketin rafından transfer başlatabilirsiniz.
- İki raf da aynı şirkete ait olmalıdır. İki şirketin rafları arasındaki transfer başlarken ve her adımda reddedilir, elle yapılan hareket de öyle. Deposu olmayan raf ilk şirketin sayılır. Malı bir şirketten diğerine geçirmek için satış yapın.
- Yalnızca boşken ürün kabul eden bir rafa aynı teslimatın veya transferin tüm kalemleri birlikte konabilir. Transfer yola çıkınca raf o transfer için ayrılır. Sayımda ise rafta ne varsa kaydedilir.
- Raf kuralı yüzünden onay veremezseniz talep beklemede kalır. Stokları düzenleme yetkisi olan biri raf kuralını değiştirebilir. Raf uygun olduğunda aynı talebi yeniden onaylamayı deneyin.
