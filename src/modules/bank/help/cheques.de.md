+++
id = "bank.cheques"
module = "bank"
lang = "de"
title = "Schecks verfolgen"
screens = ["bank.cheques", "bank.cheque", "bank.account", "bank.cheque_book"]
asks = ["Kundenscheck eintragen", "Scheck ist geplatzt", "welche Schecks werden bald fällig"]
+++
Der Scheckbestand hält erhaltene und ausgestellte Schecks mit Status und Fälligkeit an einem Ort. Oben auf der Seite stehen Anzahl und Summe der Schecks je Art und Status.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Schecks** und klicken Sie auf **Scheck hinzufügen**.
2. Wählen Sie die **Art**, **Erhalten** oder **Ausgestellt**; geben Sie **Geschäftspartner**, **Bank**, **Betrag** und **Fällig** ein. Ein erhaltener Scheck braucht die **Nummer** auf dem Papier. Ein ausgestellter Scheck nimmt die nächste Nummer der Serie, wenn keine getippt wird. Klicken Sie erneut auf **Scheck hinzufügen**.
3. Geschieht etwas mit einem Scheck, öffnen Sie ihn in der Liste und klicken auf **Scheck weiterbewegen**.
4. Wählen Sie unter **Nach**, was geschehen ist, und bestätigen Sie.

## Ein vornummeriertes Scheckbuch
1. Öffnen Sie das Bankkonto und wählen Sie **Scheckdruck-Einstellungen**. Aktivieren Sie **Vornummeriertes Scheckbuch** und legen Sie die nächste Blattnummer, die Feldpositionen in Millimetern und den Druck des Scheckabschnitts fest.
2. Wählen Sie beim Erfassen eines ausgestellten Schecks dieses Konto unter **Bankkonto**.
3. Öffnen Sie am Konto das **Scheckbuch** und wählen Sie **Scheckstapel drucken**. Die erste Blattnummer wird vorgeschlagen; ändern Sie sie, wenn das Papier anderweitig beginnt. Jeder wartende ausgestellte Scheck erhält in Fälligkeitsreihenfolge die nächste Nummer.
4. Um ein physisches Blatt zu stornieren, wählen Sie **Scheckblatt stornieren** und geben seine Nummer ein. Das Blatt bleibt als storniert erhalten und seine Nummer wird nie wieder vergeben.

## Gut zu wissen
- Ein erhaltener Scheck beginnt **Im Bestand**. Von dort geht er **Bei der Bank**, wird **Indossiert** oder **Zurückgegeben**; ein Scheck bei der Bank wird **Eingelöst** oder **Geplatzt**.
- Ein ausgestellter Scheck beginnt als **Ausgestellt** und wird dann **Eingelöst** oder **Geplatzt**.
- Ein Scheck bewegt sich nur auf diesen Wegen. Hat ihn jemand anderes bewegt, während Sie hinsahen, wird Ihre Änderung abgelehnt; öffnen Sie die Seite neu.
- Jeden Morgen werden Inhaber und Buchhaltung über Schecks informiert, die in der kommenden Woche fällig sind.
- Derselbe Scheck kann nicht zweimal erfasst werden. Ein Scheck wird nie gelöscht.
- **Scheckblatt drucken** lädt den Scheck als PDF herunter, mit Nummer, Empfänger, Betrag und Fälligkeit.
- Das Weiterbewegen eines Schecks bucht nichts. Dass eine Rechnung per Scheck bezahlt wurde, erfassen Sie auf der Rechnung mit **Zahlung erfassen** und **Scheck** unter **Zahlungsart**.

Der Scheckbetrag in Worten richtet sich nach der Währung. Yen stehen ohne Bruchteil auf dem Scheck, türkische Lira mit Hundertsteln und kuwaitische Dinar mit Tausendsteln.
