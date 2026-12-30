+++
id = "bank.cheques"
module = "bank"
lang = "de"
title = "Schecks verfolgen"
screens = ["bank.cheques", "bank.cheque", "bank.account", "bank.cheque_book"]
asks = ["Kundenscheck eintragen", "Scheck ist geplatzt", "welche Schecks werden bald fällig"]
+++
Die Liste zeigt offene Schecks nach Fälligkeit. Anzahl und Summe darüber umfassen alle Schecks je Art, Status und Währung. Geben Sie neue Schecks in türkischer Lira ein.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Schecks** und klicken Sie auf **Scheck hinzufügen**.
2. Wählen Sie die **Art**, **Erhalten** oder **Ausgestellt**; geben Sie **Geschäftspartner**, **Bank**, **Betrag** und **Fällig** ein. Ein erhaltener Scheck braucht die **Nummer** auf dem Papier. Ein ausgestellter Scheck nimmt die nächste Nummer der Nummernserie des Unternehmens, wenn keine getippt wird. Klicken Sie erneut auf **Scheck hinzufügen**.
3. Öffnen Sie den Scheck in der Liste. **Scheck weiterbewegen** zeigt nur die möglichen Folgezustände. Gibt es keine, fehlt die Schaltfläche.
4. Wählen Sie unter **Nach**, was geschehen ist, und bestätigen Sie.

## Ein vornummeriertes Scheckbuch
1. Der Inhaber oder ein Manager öffnet im Bankkonto **Scheckdruck-Einstellungen**, aktiviert **Vornummeriertes Scheckbuch** und legt die nächste Blattnummer, die Positionen in Millimetern und den Druck des Abschnitts fest.
2. Wählen Sie beim Erfassen eines ausgestellten Schecks dieses Konto unter **Bankkonto**.
3. Öffnen Sie am Konto das **Scheckbuch**. **Scheckstapel drucken** erscheint nur bei aktiver Vornummerierung. Vergleichen Sie die vorgeschlagene erste Blattnummer mit dem Papier und korrigieren Sie sie bei Bedarf. Nach Ihrer Bestätigung nummeriert XL alle ausgestellten Schecks dieses Kontos ohne zugeordnetes Blatt nach Fälligkeit.
4. Um ein bereits erfasstes Blatt zu stornieren, wählen Sie **Scheckblatt stornieren**, geben Sie die Nummer ein und bestätigen Sie. Das Blatt bleibt als storniert erhalten und seine Nummer wird nie wieder vergeben. Der Scheck wird in späteren Stapeln übersprungen und erhält keine neue Blattnummer.

## Gut zu wissen
- Ein erhaltener Scheck beginnt **Im Bestand**. Von dort geht er **Bei der Bank**, wird **Indossiert** oder **Zurückgegeben**; ein Scheck bei der Bank wird **Eingelöst** oder **Geplatzt**.
- Ein ausgestellter Scheck beginnt als **Ausgestellt** und wird dann **Eingelöst** oder **Geplatzt**.
- Ein Scheck bewegt sich nur auf diesen Wegen. Hat ihn jemand anderes bewegt, während Sie hinsahen, wird Ihre Änderung abgelehnt; öffnen Sie die Seite neu.
- Jeden Morgen prüft XL, welche offenen Schecks innerhalb einer Woche fällig sind. Inhaber und Buchhaltung erhalten je eine Nachricht pro Scheck.
- Derselbe Scheck kann nicht zweimal erfasst werden. Ein Scheck wird nie gelöscht.
- **Scheckblatt drucken** lädt den Scheck als PDF herunter, mit Nummer, Empfänger, Betrag und Fälligkeit.
- Das Weiterbewegen eines Schecks bucht nichts. Dass eine Rechnung per Scheck bezahlt wurde, erfassen Sie auf der Rechnung mit **Zahlung erfassen** und **Scheck** unter **Zahlungsart**.

Der Scheckbetrag in Worten richtet sich nach der Währung. Yen stehen ohne Bruchteil auf dem Scheck, türkische Lira mit Hundertsteln und kuwaitische Dinar mit Tausendsteln.
