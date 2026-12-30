+++
id = "tax.rates"
module = "tax"
lang = "tr"
title = "Vergi oranlarını yönetmek"
screens = ["tax.list", "tax.form", "tax.rate"]
asks = ["Yeni KDV oranı nasıl tanımlanır?", "KDV oranı değişti, ne yapmalıyım?", "Eski vergi oranını seçeneklerden gizlemek"]
+++
Vergi oranları teklif, sipariş, satın alma ve fatura satırlarının KDV'sini belirler. Çalışma alanı satış için KDV20, KDV10, KDV1 ve KDV0, alış için KDV20A, KDV10A, KDV1A ve KDV0A ile başlar. Oranları herkes görür; yalnızca sahip ve yönetici ekler ya da kaldırır.

## Nasıl yapılır
1. Menüde **Sistem** altında **Vergi oranları**'nı açın.
2. **Vergi oranı ekle**'ye tıklayın; **Yeni vergi oranı** formu açılır.
3. **Kod** (KDV18 gibi), **Ad** ve **Oran (%)** girin.
4. **Kullanım** alanında oranın **Satış** için mi **Alış** için mi olduğunu seçin.
5. **Kaydet**'e tıklayın.
6. Artık kullanılmayacak bir oranı listeden açın ve **Kaldır**'a tıklayın. Geri almak için listede **Kaldırıldı** kutusunu işaretleyip arayın. Oranı açıp **Geri getir**'e tıklayın.

## Bilmeniz gerekenler
- Kod büyük harfle saklanır ve tektir; aynı kodla ikinci bir oran reddedilir.
- Oran 0 ile 100 arasında bir yüzdedir.
- Bir formül varsa vergi tutarı yüzde yerine o formüldür. base, quantity, unit_price, rate, weight, volume ve category adlarını kullanabilir. Okunamayan ya da başka bir ad kullanan formül, oran kaydedilirken reddedilir. Tutar, para biriminin en küçük birimine yuvarlanır; tam yarım kalırsa yukarı. Formül sonradan değişmez; yeni formül yeni bir orandır.
- Bir oranın yüzdesi ve kullanımı sonradan değişmez; adı ve beyan etiketi düzeltilebilir. Etiket, bir bildirimin toplayacağı satırı adlandırır. Bir KDV-1 kutusu değildir; XL, KDV beyannamesini doldurmaz. Oran değiştiğinde yeni bir oran ekleyip eskisini kaldırın. Böylece eski oranla yazılmış belgeler anlamını korur.
- Orandaki beyan etiketini değiştirseniz de mevcut fatura satırları değişmez. **Faturalar** ekranında **Vergi etiketini yeniden yaz** ile seçtiğiniz tarihten itibaren bu şirkette kesilen tüm faturalarda eski etiketi değiştirirsiniz. Etiketsiz satırlar etikete göre KDV toplamlarına girmez. Bu toplamlar ekranda gösterilmez.
- Kaldırılan oran varsayılan listeden ve seçim kutularından çıkar, ama onu kullanmış belgeler oranı korur.
- Satış belgelerinde yalnızca satış oranları, satın alma siparişlerinde yalnızca alış oranları seçilebilir.
