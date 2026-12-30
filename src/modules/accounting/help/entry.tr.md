+++
id = "accounting.entry"
module = "accounting"
lang = "tr"
title = "Yevmiye fişi yazmak ve ters kayıt yapmak"
screens = ["accounting.entries", "accounting.entry"]
asks = ["elle muhasebe kaydı girmek", "yanlış girdiğim fişi düzeltmek", "hesap planına yeni hesap açmak", "yalnız TFRS UFRS ya da VUK defterini düzeltmek"]
+++
Kesilen faturalar, tahsilatlar ve iadeler deftere kendiliğinden kaydedilir. Açılış kasası ya da bir düzeltme gibi başka bir şey için yevmiye fişini elle yazarsınız.

Olağan bir fiş hem **VUK** hem **TFRS/UFRS** defterine yazılır. Bu ekranlarda henüz tek bir deftere düzeltme fişi yazamazsınız.

## Nasıl yapılır
1. Menüde **Ticari** altında **Yevmiye**'yi açın ve **Fiş yaz**'a tıklayın.
2. **Tarih** girin (boş bırakırsanız bugün) ve **Açıklama** yazın.
3. **Borçlu hesap** ve **Alacaklı hesap**'ı hesap planından seçin, **Tutar**'ı yazın.
4. Yine **Fiş yaz**'a tıklayıp **Evet, devam et** deyin. Fiş YEV-2026-000001 gibi bir numarayla yevmiyeye girer.
5. Normal bir fiş için **VUK** listesindeki satırı açın. **Ters kayıt**'a tıklayın. Bugün için **Tarih** alanını boş bırakın. **Neden** yalnızca defter düzeltmesinde zorunludur. Onayladığınızda borç ve alacak yer değiştirerek yeni bir fiş oluşur.

## Bilmeniz gerekenler
- Yazılan fiş değiştirilmez ve silinmez; tek düzeltme ters kayıttır. Bir fişin yalnızca bir ters kaydı olur.
- Temel fişin ters kaydı çiftini de ters çevirir. Defter düzeltmesinin ters kaydı ise yalnız düzeltmenin defterine karşıt satırları yazar ve neden ister.
- Kapalı aya kayıt yapmak için sahibin ilgili her defter için size istisna vermesi gerekir. Bu kural ters kayıt için de geçerlidir.
- Fişin ekranı satırlarını, borç ve alacak tutarlarıyla, kimin yazdığını ve varsa ters kaydını gösterir.
- **Kaynak** sütunu fişin **Elle**, **Kayıt çalışması**, **Defter düzeltmesi** ya da **Ters kayıt** olarak yazıldığını gösterir.
- Hesap planında olmayan bir hesap gerekiyorsa sahip ya da yönetici **Hesap planı** ekranında **Hesap ekle** ile ekler ya da **Tek düzen hesap planını yükle** ile resmî hesapların hepsini yükler. Yüklemek yalnızca eksik kodu ekler; yazılmış bir ad durur. Kod Tek Düzen gibi yazılır: üç hane, alt hesaplar noktadan sonra. Hesap silinmez, arşivlenir.
