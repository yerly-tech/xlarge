+++
id = "stats.studies"
module = "stats"
lang = "tr"
title = "Ölçüm, yeterlilik ve deneyler"
screens = ["stats.studies", "stats.msa", "stats.capabilities", "stats.capability", "stats.experiments", "stats.experiment"]
asks = ["ölçüm çalışması açmak", "yeterlilik göstergesini okumak", "bir faktöriyelin etkilerini okumak"]
+++
Bir **ölçüm çalışması** aynı parçaları, aynı operatörlerle, birden çok kez ölçer. Bir **yeterlilik çalışması** bir özelliği sınırlarıyla karşılaştırır. Bir **deney** tam faktöriyeldir: faktörlerin her kombinasyonu, aynı sayıda.

## Nasıl yapılır
1. **Ölçüm çalışmaları** altında **Çalışma aç**'a basın. **Ad** ve **Özellik** girin. Her satıra sırasıyla operatör, parça, tekrar ve değeri yazın. Örneğin A, 1, 1, 0.29. Her operatör ve parça için aynı tekrarları kullanın.
2. Çalışmayı açın. Sınırlar **%GRR** için geçerlidir. 10'un altı kabul edilir, 10 ile 30 arası koşullu kabul edilir, 30'un üstü kabul edilmez. **Ayrı kategori** ayrı bir sayıdır.
3. **Proses yeterliliği** altında **Yeterlilik çalışması aç**'a basın. Adı, özelliği, en az bir sınırı ve her satıra bir ölçüm değeri girin. Cpk, Ppk ve histogram için çalışmayı açın. Cp ve Pp için iki sınır da gerekir.
4. **Faktöriyel deneyler** altında **Deney aç**'a basın. Adı ve faktörleri girin, örneğin A, B, C. Her satıra önce yanıtı, sonra her faktörün düzeyini (-1 veya 1) virgülle ayırarak yazın. Ortalama ve etkileri görmek için deneyi açın.

## Bilmekte yarar var
- Rakamlar çalışmayı açtığınızda hesaplanır. Saklanmaz.
- Bir deneyin koşuları açılışta bir kez sıraya konur ve o sıra kalır.
- Buradaki bir faktöriyel tam 2^k'dir, iki faktörden altıya kadar. Eksik bir kombinasyon reddedilir.
