+++
id = "invoice.withholding"
module = "invoice"
lang = "tr"
title = "Fatura satırında tevkifat"
screens = ["invoice.invoice", "invoice.withholding"]
asks = ["faturada tevkifat", "müşteri ne kadar tevkif eder", "tevkifat kodu"]
+++
Bir satır tevkifat kodu taşıyabilir. Müşteri o zaman fatura toplamından, kodun tevkif ettiği KDV düşülmüş tutarı borçlanır.

## Nasıl yapılır
1. **Sistem** altında **Tevkifat kodları**'nı açın. Türkiye ülke paketi resmî listeyi yükler.
2. **Satır ekle** ekranında henüz tevkifat kodu seçemezsiniz.
3. Fatura **Tevkif edilen** ve **Açık** tutarı gösterir. Açık tutar, toplamdan tevkif edilenin, tahsilatın ve iadenin düşülmüş halidir. Açık tutarın üstünde bir tahsilat reddedilir.

## Bilmeniz gerekenler
- Tevkif edilen tutar, satırın KDV'sinin o oranıdır ve KDV ile aynı şekilde yuvarlanır: para biriminin hanesinde, yarım yukarı.
- İhracat satırı 301 istisna kodunu taşır ve ayrıca tevkifat taşıyamaz.
- Tevkifatlı faturanın UBL dosyası tipi TEVKIFAT'tır ve satırın kodundan WithholdingTaxTotal taşır. Ödenecek tutar, toplamdan tevkif edilenin düşülmüş halidir.
- Kayıt, kayıt profilinin tevkifat satırı bir hesap adlandırana kadar bekler. Bu sürüm hesap adlandırmaz.
