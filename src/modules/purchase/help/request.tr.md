+++
id = "purchase.request"
module = "purchase"
lang = "tr"
title = "Malzeme talep etmek"
screens = ["purchase.requests", "purchase.request"]
asks = ["Depodan malzeme istemek için ne yapmalıyım?", "Personelin malzeme isteğini nasıl onaylarım?", "Onaylanan isteği satın almaya nasıl çeviririm?"]
+++
Malzeme talebi, birinin bir ürüne ve belli bir miktarına ihtiyacı olduğunu söylemesidir. Çalışma alanına giren herkes talep açabilir; bir yönetici karar verir, depo hazırlayıp teslim eder.

## Nasıl yapılır
1. Menüde **Ticari** altında **Malzeme talepleri**'ni açın ve **Talep aç**'a tıklayın.
2. **Ürün** ve **Miktar** girin, isterseniz **Not** yazın ve yine **Talep aç**'a tıklayın. TAL-2026-0001 gibi numaralı talep **Karar bekliyor** durumunda açılır.
3. Bekleyen talebi açan kişiden başka bir yönetici **Onayla** ya da **Reddet**'e tıklar.
4. Depo, onaylanan talebi **Sonraki adım** ile sırayla **Hazırlanıyor**, **Hazır** ve **Teslim edildi** durumlarına geçirir.
5. Malın satın alınması gerekiyorsa onaylı talepte **Satın alma siparişine çevir**'e tıklayın, **Tedarikçi** seçin ve yine **Satın alma siparişine çevir**'e tıklayın.

## Bilmeniz gerekenler
- Talebe yönetici ya da sahip karar verir; kimse kendi talebine karar veremez.
- Talep, açık olan şirketindir: onu o şirketin yöneticileri ve deposu görür. Başka bir şirket adına talep açmak için önce o şirketi açın.
- Adımlar yalnızca bu sırayla ilerler ve her biri zamanıyla kaydedilir.
- Talepten yazılan satın alma siparişi bir taslaktır; satırı, ürünün en son alındığı fiyatla gelir. O alış başka bir para birimindeyse fiyat 0 kalır, siz yazarsınız. Bir talepten yalnızca bir sipariş yazılır.
- Talep silinmez.
- Listede **Durum** ve **İsteyen** alanlarıyla süzüp **Göster**'e tıklayarak, örneğin karar bekleyen talepleri bulabilirsiniz.
