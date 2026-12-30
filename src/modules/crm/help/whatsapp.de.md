+++
id = "crm.whatsapp"
module = "crm"
lang = "de"
title = "WhatsApp am Lead und am Deal"
screens = ["crm.whatsapp", "crm.lead", "crm.deal"]
asks = ["wie antworte ich einem Kunden auf WhatsApp", "wie lange kann ich auf eine WhatsApp-Nachricht antworten", "wer bezahlt WhatsApp-Nachrichten", "wie richte ich WhatsApp ein", "warum sehe ich die Schaltfläche Senden nicht"]
+++
WhatsApp zeigt die Nachrichten eines Kunden am Lead, zu dem die Nummer gehört, und am Deal, den dieser Lead geöffnet hat. Eine Nummer, die der Arbeitsbereich nicht kennt, wird ein Lead in der ersten Stufe mit der Quelle **WhatsApp**, und die Verantwortlichen werden einmal benachrichtigt. Derselbe Verlauf erscheint nicht an einem anderen Deal.

## Einrichten
1. Im Menü unter **System** **WhatsApp** öffnen.
2. Eine Führungskraft oder der Inhaber setzt das Häkchen bei **Eingeschaltet**. Tragen Sie die HTTPS-Adresse unter **Öffentliche Adresse dieses Servers** ein. Übernehmen Sie von Meta **Telefonnummer-ID**, **Zugriffstoken** und **App-Geheimnis**. Legen Sie das **Prüftoken** selbst fest und tragen Sie denselben Wert in den Webhook-Einstellungen bei Meta ein. Klicken Sie auf **Speichern**.
3. Nach dem Speichern bleiben Token und App-Geheimnis verborgen. Kann der Server sie nicht sicher speichern, fehlt das Einrichtungsformular. Bei ausgeschalteter Verbindung ist **Auf WhatsApp schreiben** verfügbar, wenn eine Telefonnummer vorliegt.

## Wer bezahlt
- Der Arbeitsbereich zahlt direkt an Meta, auf dem WhatsApp-Business-Konto, das er geöffnet hat. XL verkauft keine Nachrichten und schickt die Worte eines Kunden nie über ein Konto von Yerly.
- Der Arbeitsbereich braucht eine Zahlungsmethode im Meta-Konto, sonst werden seine Antworten vielleicht nicht zugestellt.
- Laut Einrichtungsseite sind seit dem 1. Oktober 2026 je Nummer die ersten 1.000 Antworten im Monat kostenlos. Weitere Antworten berechnet Meta. Nachrichten des Kunden sind kostenlos.
- Die Tarife können sich jedes Quartal ändern. Prüfen Sie **Metas Tariftabelle** auf der Einrichtungsseite.
- Meta verlangt, dass der Kunde seine Nummer gegeben und der Nachricht zugestimmt hat. Diese Zustimmung ist die Pflicht des Arbeitsbereichs.

## Das 24-Stunden-Fenster
- Eine Antwort kann nur innerhalb von 24 Stunden nach der letzten Nachricht des Kunden gehen. Jede neue Nachricht von ihm öffnet das Fenster wieder.
- Öffnen Sie den Lead oder den zugehörigen Deal. Bei aktiver Verbindung zeigt die Karte die Restzeit. Schreiben Sie Ihre Antwort und klicken Sie auf **Senden**. Nach Ablauf der Frist verschwindet das Formular. Sie können hier dann nicht mehr antworten.
- Für die erste Nachricht oder nach 24 Stunden öffnet **Auf WhatsApp schreiben** WhatsApp, sofern eine Nummer vorliegt.

## Wer geschrieben hat
- Meta nennt die Person über die Telefonnummer, über eine betriebsgebundene Benutzer-ID oder über beides. Der Verlauf hält beides. Eine später eintreffende Nummer wird in denselben Verlauf und Lead geschrieben und öffnet keinen zweiten.
- Eine Antwort geht an die Benutzer-ID, wenn der Verlauf eine hat, sonst an die Nummer.
- Ein Verlauf ohne Nummer zeigt den Profilnamen, den die Nachricht trägt, und zeichnet keinen Link **Auf WhatsApp schreiben**, weil dieser Link eine Nummer braucht.

## Persönliche Daten
- Die Nummer, die Benutzer-ID, der von der Nachricht getragene Profilname und der Text sind persönlich. Sie werden erklärt, in einem Export mitgeführt und mit dem Lead gelöscht; der Titel des Leads bleibt.
- Die Kette hält fest, dass eine Nachricht empfangen oder gesendet wurde, niemals ihre Worte.

Nur eine Person kann eine Antwort senden. Sie wird nie automatisch verschickt.
