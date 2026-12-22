+++
id = "mail.sent"
module = "mail"
lang = "de"
title = "Gesendete E-Mails: was der Arbeitsbereich verschickt hat, und Entwürfe"
screens = ["mail.list", "mail.one"]
asks = ["hat der Kunde den Bericht bekommen", "warum wurde eine E-Mail nicht gesendet", "E-Mail erneut senden", "Entwurf vor dem Senden korrigieren", "wie viele E-Mails dürfen wir senden", "wohin gehen Antworten"]
+++
Jede E-Mail, die der Arbeitsbereich an jemanden außerhalb sendet, steht hier, die neueste oben: etwa ein Prüfbericht an einen Kunden. Diesen Bildschirm öffnen der Inhaber und die Manager.

## So geht es
1. Öffnen Sie im Menü unter **System** **Gesendete E-Mails**. Oben sehen Sie, wie viele in dieser Stunde und in diesem Monat gingen, mit den Grenzen, wo es welche gibt.
2. Drücken Sie auf eine E-Mail, um sie zu öffnen: ihre Adresse, ihr Text, wie oft sie versucht wurde und warum sie scheiterte, falls sie scheiterte.
3. Ein **Entwurf** wartet auf Sie. Drücken Sie **Korrigieren**, um Adresse, Betreff oder Text zu ändern, dann **Senden**.
4. Eine **aufgegebene** oder **zurückgehaltene** E-Mail wird mit **Erneut senden** wieder gesendet.
5. Damit Antworten der Kunden an Ihre eigene Adresse gehen, drücken Sie **Antwortadresse** und geben sie ein. Sie gilt für die Firma, in der Sie gerade arbeiten: Nur deren E-Mails tragen sie.

## Gut zu wissen
- Ist der Mailserver nicht erreichbar, wartet eine E-Mail und wird nach einer Minute, zehn Minuten, einer Stunde und sechs Stunden erneut versucht; nach dem fünften Versuch wird sie aufgegeben und der Inhaber benachrichtigt.
- Sagt ein Mailserver, dass eine Adresse nicht existiert, wird sie zurückgehalten: Spätere E-Mails an sie gehen erst, wenn Sie eine erneut senden.
- Derselbe Bericht geht nie zweimal an dieselbe Adresse.
- Eine Adresse wird 90 Tage nach dem Versand aus dieser Liste gelöscht; wird die Person gelöscht, für die sie bestimmt ist, verschwinden Adresse und Text sofort.
- Anmeldecodes und Einladungen stehen nicht hier: Sie gehen sofort.
- Eine E-Mail an einen Alias, dessen App ausgeschaltet oder nur zum Lesen ist, wird nicht abgelegt: Sie wartet im Postfach und wird abgelegt, sobald die App wieder offen ist.
- Ändert sich das Ziel eines Alias, während eine E-Mail wartet, kann der Inhaber sie für das nächste Einlesen freigeben. Hat die E-Mail bereits einen Datensatz angelegt, kommen ihre Anhänge zu diesem Datensatz. Solange die E-Mail wartet, kann der Inhaber auch nach der Freigabe auf die weitere Verarbeitung verzichten.
- Eine Datei in einer eingehenden E-Mail, die so nicht gespeichert werden kann, etwa ein halb abgeschnittenes Foto, wird ausgelassen: Die E-Mail wird mit ihren übrigen Anhängen abgelegt, und an der Stelle dieser Datei steht eine kurze Textdatei mit demselben Namen und angehängtem `.txt`, die sagt, warum sie ausgelassen wurde. Die Datei selbst wird nicht gespeichert.
- Eine E-Mail, die aus einem eigenen Grund nicht abgelegt werden kann, hält die E-Mails danach nicht auf: Sie werden beim selben Einlesen abgelegt, und diese E-Mail wird beim nächsten Einlesen erneut versucht. Das Einlesen zählt sie als fehlgeschlagen.
- Jede E-Mail gehört zu einer Firma: zur Firma des Datensatzes, um den es geht, sonst zur Firma, in der der Absender gerade arbeitete. Ein Manager einiger Firmen sieht, korrigiert und sendet nur die E-Mails dieser Firmen; der Inhaber sieht die aller Firmen.
- Jede Firma des Arbeitsbereichs hat ihre eigene Antwortadresse. Ein Manager setzt sie nur für eine Firma, der er angehört, nie für eine andere; jede E-Mail geht mit der Adresse der Firma, zu der sie gehört.
