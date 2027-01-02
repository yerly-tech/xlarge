+++
id = "payment.about"
module = "payment"
lang = "tr"
title = "Tahsilat almak"
screens = ["payment.settings", "payment.refunds", "payment.return_payment"]
asks = ["ödeme sağlayıcısını nasıl açarım", "iyzico anahtarı nerede durur", "iyzico'ya hangi adresi vereceğim", "ödeme neden iyzico bekleniyor", "PayTR için ne gerekir", "PayTR'ye hangi adresi vereceğim", "müşterim PayTR ile nasıl öder", "ödeme neden PayTR bekleniyor diyor"]
+++
Bir çalışma alanı, teklif, fatura, mağaza sepeti veya herkese açık bir kursta kendi sağlayıcısıyla tahsilat alır. Kart buraya yazılmaz. Kartlar ve terminal ekranında kayıtlı kartı adı ve son dört rakamıyla seçin. Yalnızca ayarlı sağlayıcılar görünür, kredi alırken de sadece paket bedelini tahsil edebilenler listelenir. Terminalde sadece lira ile ödeme başlatılır.

## Nasıl yapılır
1. **Ticari** altında **Ödeme**'yi açın.
2. **Demo**'yu yalnızca çalışma alanı denemedeyken **Demoyu kaydet** ile açın.
3. **Havale**'yi **Havaleyi kaydet** ile açın. Bir **Para birimi** ve şirketinizin banka hesaplarından birinin **IBAN**'ını seçin. Her şirket kendi IBAN'ını, para birimi başına bir tane adlandırır.
4. **iyzico** için **Açık**'ı işaretleyin. **API anahtarı** ve **Sır** değerlerini girip **iyzico'yu kaydet**'e tıklayın. Sonraki değişikliklerde ikisini boş bırakırsanız kayıtlı değerler korunur.
5. Aynı ekrandaki **iyzico'ya verilecek adres**i kopyalayın ve iyzico panelinde Ayarlar > Firma Ayarları > İşyeri Bildirimleri bölümüne yapıştırın. Sonra entegrasyon@iyzico.com adresine yazıp bildirimlerin imzalı gönderilmesini (X-IYZ-SIGNATURE-V3) isteyin. İmzasız bildirim kabul edilmez.
6. **PayTR** için **Açık**'ı işaretleyin. PayTR mağaza panelindeki Bilgi sayfasından mağaza numarasını, parolayı ve gizli anahtarı girin. **PayTR'yi kaydet**'e tıklayın. Sonraki değişikliklerde parolayı ve anahtarı boş bırakırsanız kayıtlı değerler korunur.
7. Aynı ekrandaki **PayTR bildirim adresi**ni PayTR mağaza panelindeki Bildirim URL alanına kopyalayın. PayTR bir ödeme bitince bu adresi çağırır.
8. **Canlı** kapalıyken bir faturayı kendiniz ödeyin. Sayfa bunun test olduğunu söyler ve para çekilmez. PayTR mağazanızı canlıya geçirince **Canlı**'yı açıp kaydedin.
9. Kesilmiş ve borcu kalan bir faturayı veya gönderdiğiniz bir teklifi açın. **PayTR ödeme bağlantısı aç**'a tıklayıp **Ödeyenin sayfası**'nı müşterinize gönderin. Bu belge için daha önce ödeme başlatıldıysa düğme görünmez.

## Bilmekte fayda var
- Anahtar, sır ve PayTR gizli anahtarı mühürlenir. Ekran, dışa aktarma ve günlük onları göstermez. **Sır saklı** yalnızca birinin durduğunu söyler.
- Mağaza numarası ve gizli anahtar sorulmadan önce kurulan PayTR, anahtarını korur. Ekran ikisinden hangisinin ekleneceğini söyler.
- Müşteri kartını PayTR'nin sayfasına yazar, buraya değil. PayTR onaylayana kadar ikiniz de PayTR'nin beklendiğini okursunuz; PayTR'nin sayfası başarılı demiş olsa bile.
- PayTR kartı reddederse müşteri aynı sayfadan yeniden deneyebilir. Aynı bağlantıyı açan iki kişi tek bir PayTR sayfasına gider, bu yüzden fatura bir kez ödenir. Sayfada belgeyi düzenleyen şirketin adı yazar. Göndermediğiniz ya da reddedilen bir teklif ödenemez.
- PayTR'nin bildirimi gelmezse PayTR'ye kendiliğinden sorulur, ilk kez beş dakika sonra. Belirsiz kalanlar, ödemeye uymayan bir bildirim, PayTR'nin iki kez tahsil ettiği para ve alındığı halde faturaya kaydedilemeyen para **İncelenecek ödemeler** altında listelenir; en yeni 50 tanesi gösterilir.
- Faturasına henüz kaydedilmeyen para birkaç dakikada bir yeniden denenir. Parayı PayTR'nin panelinden iade ettiyseniz ya da başka türlü çözdüyseniz sipariş numarasını seçip **Halledildi olarak işaretle**'ye basın. Ödeme listeden çıkar ve sonradan faturaya kaydedilmez. Ekran kimin, ne zaman işaretlediğini saklar.
- PayTR'nin bildirimiyle gelen bir fatura tahsilatında kaydeden olarak **Sistem (bir kişi değil)** yazar.
- Test modunda yapılan bir PayTR ödemesi **Test, para yok** diye görünür ve faturadaki referansı TEST ile başlar.
- Test ödemesi de faturasını gerçek para gibi kapatır. Geri almak için faturadan tahsilatı açın: sahip ya da yönetici gerekçesini yazıp **Tahsilatı iptal et**'e basar ve fatura yeniden açılır. Ödeme bağlantısı kullanılmış kalır; bu yüzden testi, müşterinizin PayTR ile ödemeyeceği bir faturayla yapın.
- Bir PayTR ödemesi PayTR'nin kendi panelinden iade edilir. İadeyi ödeme faturaya kaydedildikten sonra yaparsanız burada haberiniz olmaz: faturadaki tahsilatı kendiniz iptal edin, yalnız bir kısmını iade ettiyseniz sizde kalan tutarı kartla tahsilat olarak yeniden girin. PayTR iadeyi daha önce bildirirse ödeme **İncelenecek ödemeler** altında listelenir ve faturaya kendiliğinden kaydedilmez.
- Müşteri iyzico'nun sayfasında ödeyince iyzico bunu kendisi bildirir. Müşteri sayfayı kapatmış olsa bile stant, kurs, bilet ya da sipariş verilir. Bildirim yalnızca iyzico'ya sormamız için bir işarettir; geçerli olan iyzico'nun cevabıdır.
- Bildirim gelmezse iyzico'ya kendiliğinden sorulur: ilk kez beş dakika sonra, ardından yaklaşık üç gün boyunca giderek seyrekleşerek. **iyzico'ya şimdi sor** hemen sorar.
- iyzico'nun hâlâ incelediği bir ödeme ne ödenmiş ne de başarısız sayılır. iyzico onaylayınca kaydedilir.
- iyzico'dan gelip artık yerine oturmayan para, nedeniyle birlikte **İncelenecek ödemeler** altında listelenir: yer başkasına gitmiştir, tutar farklıdır ya da aynı şey iki kez ödenmiştir. Parayı iyzico panelinden iade edin, sonra **Halledildi olarak işaretle**'ye basın.
- Canlı bir çalışma alanı Demo'yu açamaz.
- **Canlı**, iyzico'yu canlı adresine gönderir. Kapalıyken deneme adresi kullanılır.
- Havale, teklifin ya da faturanın ait olduğu şirketin IBAN'ını gösterir, hiçbir zaman başka bir şirketinkini göstermez. Yalnızca üyesi olduğunuz bir şirket için IBAN adlandırabilirsiniz.
- Bir şirketin bir para birimi için adlandırdığı ilk IBAN hemen kullanılır. Onu başka bir hesaba çevirmek, başka biri evet diyene kadar **Onaylar**'da bekler; çalışma alanınız başka bir kademe koymadıysa bu bir yöneticidir.
- Bir havale hazırlandığı IBAN'ı korur. Yeni IBAN yalnızca değişiklik onaylandıktan sonra hazırlanan havalelerde görünür.
- **Komisyon profili**, sağlayıcının komisyonunu taşıyacak kayıt profilidir. O profil bir hesap adlandırana kadar komisyon saklanır ve kaydedilmez.
- Bir fatura ödemesinin iadesi, parayı geri verdiğiniz güne ve o günün kuruyla kaydedilir; ödemenin kendisi olduğu gibi kalır. Faturasından başka bir para birimiyle alınan ödeme buradan iade edilemez, çünkü çevrim yapılmaz. İşlem yarıda kaldıysa iadeden önce tahsilat ilk işlem tarihiyle kaydedilir. Fatura iptal edilmişse veya ödeme açık tutarı aşıyorsa iade yalnızca ödeme işlemine kaydedilir.

**İadeler** bölümünde ödemeyi seçip kalan tutarı kontrol edin. Son parçayla birlikte tutarın tamamını iade ettiğinizde kullanılmamış bilet iptal edilir, yer ve stant boşalır, kursa erişim kapanır ve kullanılmamış krediler düşülür. Kısmi iadede veya müşteri ürünü ya da hizmeti kullandıysa **Geri al** ya da **Müşteride kalsın** seçeneğini seçin. Giriş kayıtları, kursta kaydedilen ilerleme ve harcanan krediler korunur. Stok ve kasa iadelerini kendi ekranlarından yapın.

15 lira için **15** veya **15,00** yazın. Ödeme kuruluşunun yaptığı iadelerde **Kararınız bekleniyor** yazan ödemeyi açın. Seçiminizi kaydettiğinizde müşteriye ikinci kez para gönderilmez. Kullanım durumu değiştiyse iadeyi yeniden açıp son durumu kontrol edin.

Yalnızca ödeme kuruluşunun panelinde daha önce yaptığınız iadeyi kaydedin. Buradan müşteriye para gönderilmez.
- Siparişte ve bekleyen ödemeler listesinde istenen ön ödemeyi, gelen tutarı ve kalanı görebilirsiniz. Sipariş onaylanana kadar iade ettiğiniz tutar yeniden borca eklenir. Talep kapandıktan sonra ödeme gelirse siparişi kontrol edip **Siparişe işle** düğmesine basın. Sipariş iptal edildiyse veya ödendiyse parayı iade etmeden önce ödemeyi kontrol edin.
- Ön ödeme faturasına yapılan ödemeler de siparişe sayılır. Siparişi değiştirdiğinizde gelen para ön ödemeyi karşılıyorsa sipariş otomatik olarak onaylanır ve ödeme talebi kapanır. Geç gelen ödemeyi siparişe işlediğinizde müşteri kalan tutarı ödeyebilir. İptal edilen siparişlerin iade bekleyen ödemeleri listede kalır.
- İptal ettiğiniz tahsilat ön ödemeden düşülür. Yerine girdiğiniz tahsilat bir kez sayılır. Ödeme işlenmeden önce faturaya tahsilat girdiyseniz bekleyen ödemeler listesinde iki tutarı kontrol edin. Para bir kez geldiyse **Aynı ödeme** seçeneğine basın. Yalnızca faturadaki tahsilat sayılır. İki kez geldiyse **Ayrı ödeme** seçeneğine basın. Faturanın kalan borcunu aşan tutar müşterinin alacağı olur.
- Siparişin para birimini değiştirseniz de aldığınız tutarları kendi para birimlerinde görürsünüz. Yalnızca siparişin para birimindeki ödemeler ön ödemeye sayılır.
- Aynı ödeme seçeneğiyle kart ödemesini kapatırsınız. Kart ödemesi ön ödemeye sayılmaz. Bu işlemi geri alamazsınız.
