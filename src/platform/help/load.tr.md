+++
id = "imports.load"
module = "imports"
lang = "tr"
title = "Elektronik tablodan yüklemek"
screens = ["imports.jobs", "imports.new", "imports.paste", "imports.job", "imports.rejected"]
asks = ["Excel'den müşteri listesi aktarmak", "ürünleri toplu nasıl yüklerim", "içeri aktarırken bazı satırlar reddedildi"]
+++
Müşteri, ürün gibi kayıtları tek tek girmek yerine bir CSV dosyasından, bir `.xlsx` çalışma kitabından ya da yapıştırdığınız satırlardan topluca yükleyebilirsiniz. Her satır, elle girilseydi geçeceği kontrollerden geçer.

## Nasıl yapılır
1. Menüde **Sistem** grubundan **İçe aktarma**'yı açın ve **Elektronik tablo yükle** deyin; ya da satırları kopyaladıysanız **Satır yapıştır**'ı kullanın.
2. **Dosyanın içinde ne var** alanından neyi yüklediğinizi seçin ve dosyayı ekleyin.
3. **Dosyayı kontrol et** deyin: her satır denenir, reddedilenler nedeniyle listelenir.
4. Sonuç uygunsa **Satırları yükle** deyin; vazgeçerseniz **Bundan vazgeç**.

## Bilmeniz gerekenler
- Yalnız elle yapmaya yetkiniz olan kayıtları yükleyebilirsiniz.
- **Bu yükleme** ekranı yüklenen, bekleyen ve reddedilen satırları ve her reddin nedenini gösterir.
- Reddedilen satırları düzeltip yeniden yükleyebilirsiniz; yüklenenler ikinci kez yazılmaz.
- Aynı banka ekstresi her şirkete bir kez yüklenebilir. Birden çok şirkete üyeyseniz yüklemeniz hepsi için sayılır. Müşteri gibi ortak kayıtları içeren bir dosya çalışma alanına bir kez yüklenir.
- Bir yüklemeyi yalnızca kayıtların yüklendiği tüm şirketlere üye olanlar görebilir ve sürdürebilir. Ortak kayıtları yükleme yetkisi olan herkes bu yüklemeleri görebilir. Yüklemeyi sürdürmek için kaynak dosyaya da erişebilmeniz gerekir. Erişiminiz yoksa dosyanın artık bulunmadığını belirten bir ileti görürsünüz.
- **Yüklenemeyen satırları dosya olarak geri ver** seçeneğini işaretleyip dilini seçin: yükleme bitince **Yüklenemeyen satırları indir**, onları her birinin nedeniyle geri verir; düzeltip yeniden yükleyebilirsiniz. Ortak kayıtlarda da reddedilen satırları yalnızca kaynak dosyanın ait olduğu şirketin üyeleri indirebilir.
