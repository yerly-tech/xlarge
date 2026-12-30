+++
id = "manufacturing.operations"
module = "manufacturing"
lang = "tr"
title = "Operasyonlar, yük ve partinin nelerden yapıldığı"
screens = ["manufacturing.order", "manufacturing.load"]
asks = ["Bir operasyonun ne kadar sürdüğünü nasıl yazarım?", "Gelecek hafta hangi iş merkezi aşırı yüklü?", "Bu partiye hangi hammadde partisi girdi?"]
+++
Bir emrin operasyonları işin yapıldığı yerde tek tek kaydedilir, iş merkezlerinin yükü önümüzdeki iki haftayı gösterir ve bir partinin ekranı nelerden yapıldığını ve nelere girdiğini gösterir.

## Operasyon kaydetmek
1. Onaylı bir emirde **Operasyona başla**'ya tıklayın ve hazır bir operasyonu numarası ve adıyla seçin. İlkini başlatmak emri başlatır.
2. İş bitince **Operasyon bitti**'ye tıklayın, başlattığınız operasyonu seçin ve **Süren dakika** değerini girin. Devam eden emirde gerekmeyen ve henüz başlamamış bir operasyon için **Operasyonu atla**'yı kullanın.
3. Açık bir koşu veya başlamış ve bitmemiş bir operasyon varken emir tamamlanmaz. Operasyon maliyeti gerçekten süren dakikaları kullanır; atlanan bir şeye mal olmaz.

## Yük
- **İş merkezi yükü**, her merkez ve önümüzdeki iki haftanın her günü için açık emirlerin orada planladığı dakikaları merkezin günlük dakikasının yanında gösterir. Aşan gün işaretlenir.

## Partinin nelerden yapıldığı
- Bir partinin ekranında **Nelerden yapıldı**, emrinin kullandığı partileri, burada üretildikleri kadar aşağı listeler; **Nelere girdi** kullanıldığı partileri listeler. Bir partinin kodunu taramak o ekranı açar.
