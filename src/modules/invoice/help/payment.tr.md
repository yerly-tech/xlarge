+++
id = "invoice.payment"
module = "invoice"
lang = "tr"
title = "Tahsilat kaydetmek"
screens = ["invoice.receivables", "invoice.invoice", "invoice.payment", "invoice.aging"]
asks = ["müşteri ödeme yaptı, nereye girerim", "kimlerin borcu gecikmiş", "kısmi ödeme kaydetmek"]
+++
Müşteriden para geldiğinde tahsilatı ilgili faturaya kaydedersiniz. Böylece her faturada ne kadar açık kaldığı ve kimin ödemesinin geciktiği görünür.

## Nasıl yapılır
1. Menüde **Ticari** altında **Tahsilat takibi**'ni açın. Liste açık faturaları vade tarihi ve gecikmesiyle gösterir.
2. Faturanın satırına tıklayın.
3. **Tahsilat kaydet**'e tıklayın; **Tahsilat tarihi**, **Tutar**, **Şekli** (**Havale / EFT**, **Nakit**, **Kart**, **Çek** ya da **Diğer**) ve **Açıklama** girin.
4. Yine **Tahsilat kaydet**'e tıklayın. Faturanın **Tahsilat** durumu **Kısmen ödendi** ya da **Ödendi** olur.
5. Müşteri bazında ne kadarın ne zamandır beklediğini görmek için **Alacak yaşlandırma**'yı açın.

## Bilmeniz gerekenler
- Tahsilat faturanın para birimindedir, faturada açık kalandan fazla olamaz ve ileri bir tarihe yazılamaz.
- Tahsilat değiştirilmez ve silinmez. Yanlış kaydedildiyse sahip ya da yönetici tahsilatın ekranında, gerekçesini yazarak **Tahsilatı iptal et** ile iptal eder; kayıt durur.
- Müşteriye geri verilen para iptal değil, para iadesidir. Kendi gününe kaydedilir ve tahsilat olduğu gibi kalır: ekranında **Geri verilen** ve **Elde kalan** tutar görünür. Fatura o tutar kadar yeniden açılır. Para iadesi olan bir tahsilat artık iptal edilemez; para iadesi değiştirilmez ve silinmez.
- Dövizli bir para iadesi, paranın geri verildiği günün kurunu kullanır. O gün ve öncesi için hiç kur yoksa kaydedilmez ve uyarı para birimini ve günü söyler.
- Vadesi geçip hâlâ açık olan fatura için yöneticilere, otuz günü de geçerse sahibe haber verilir.
- Müşterinin iadesi borcunu aşarsa fark **Müşterilere borcumuz** bölümünde ayrıca görünür.
- Banka ekstresinden onaylanan bir eşleşme de tahsilatı faturaya aynı şekilde kaydeder.
- Ödeme koşulu her taksit için bir yüzde ve gün sayısı belirler. Taslakta bu süre taslağın yazıldığı gün başlar. Fatura kesildiğinde taksit ve erken ödeme iskontosu süreleri kesim gününden başlar. Vade bunların en geç olanıdır. Erken ödeme iskontosu, örneğin 10 gün içinde yüzde 2, bu vadeyle birlikte durur. Her taksit para biriminin en küçük biriminden tam sayıdır; öncekilere düşenden artan, en geç taksite yazılır.
- Euro cinsinden bir faturanın şirketinin tek bir euro banka hesabı varsa, PDF o hesabın ve açık tutarın EPC karekodunu taşır. Başka bir şirketin hesabı asla basılmaz: euro hesabı olmayan ya da iki euro hesabı olan bir şirketin faturasında EPC karekodu çıkmaz.
- Döviz faturasına yapılan tahsilat, tahsilat gününün kurunu ya da kuru olan son önceki günün kurunu ister. Hiç kur yoksa tahsilat kaydedilmez ve uyarı para birimini ve günü söyler: yerine faturanın kuru hiçbir zaman kullanılmaz.
- Liraya çevrildiğinde her tahsilat, faturanın müşteri hesabına yazdığı tutardan kendi payını düşer; son kuruşu kapatan tahsilat hesabı tam sıfırda bırakır, artık kuruş kalmaz. Tahsilat gününün kuru faturanınkinden farklıysa fark kur farkı geliri ya da gideri olarak işlenir. Bir tahsilatın düştüğü ve getirdiği tutar kaydedildiği gibi kalır: sonradan girilen bir kur ya da sonraki bir tahsilat, iade veya alacak dekontu onu değiştirmez.
