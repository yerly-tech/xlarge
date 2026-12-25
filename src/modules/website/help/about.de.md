+++
id = "website.about"
module = "website"
lang = "de"
title = "Wofür die Website da ist"
screens = ["website.list"]
asks = ["wofür ist die website da", "wie veröffentliche ich eine seite"]
+++
Die Website sind die Seiten, die jemand ohne Anmeldung unter der Adresse des Arbeitsbereichs liest. Eine Seite hat eine Adresse, einen Titel und einen Schalter Veröffentlicht. Solange sie nicht veröffentlicht ist, steht sie nicht auf der Website, nicht in der Sitemap und nicht in robots.txt. Eine Seite weglegen archiviert sie; sie wird nicht gelöscht.

Das öffentliche Profil eines Mitglieds steht unter /members und seiner Kennung. Es zeigt Name, Bild, den Tag des Beitritts, die Karma-Punkte und die Abzeichen. Es steht nur auf der Website, wenn das Mitglied es einschaltet.

Der Blockeditor ist ein Formular. Jeder Block wandert nach oben oder nach unten oder wird entfernt. Ein Zeiger zieht einen Block an eine neue Stelle oder eine Art aus der Palette auf die Seite. Die Knöpfe Nach oben und Nach unten und die Artenliste tun dasselbe. Ein neuer Block ist eine der Arten, die die Website schon zeichnet. Die Vorschau ist dieselbe Seite. Speichern schreibt die Blöcke, aus denen die Seite gezeichnet wird. Loslassen speichert nicht.

Ein Formularblock ist das Kontaktformular. Es fragt eine kleine Summe, die dieser Server prüft. Die Seite lädt kein fremdes Skript.

Der Shop listet ein veröffentlichtes Produkt mit seinen Bildern und seiner Webkategorie. Ein Entwurf steht weder in der Liste noch auf seiner Seite. Die Produktseite zeigt auch die Website-Beschreibung des Produkts, seine Bildergalerie und seine Alternativen und sein Zubehör. Eine leere Galerie zeigt nichts. Die Liste filtert nach einem Attributwert: `/shop?a=<Wert>` behält ein Produkt, wenn eine aktive Variante jeden genannten Wert trägt. Ein Produkt mit nur seiner Standardvariante bleibt auf der Liste, bis ein Wert genannt wird.

Eine veröffentlichte Lieferart steht auf der Produktseite, mit Gebühren nach Gewicht, nach Betrag oder als Pauschale, in ganzen Zahlen der kleinsten Einheit der Währung (Kuruş, Yen, Fils). Von dieser Seite wird nichts bestellt.

Der Warenkorb ist /shop/cart. Ein Besucher behält einen Warenkorb in einem Cookie und braucht kein Konto. Ein angemeldeter Kunde behält seinen eigenen, und die Anmeldung fügt den Warenkorb des Besuchers hinzu. Der Kunde nennt eine Lieferadresse und eine Lieferart. Die Gebühr ist eine Regel: ein Betragsband, wenn die Ware es erreicht, sonst ein Gewichtsband, sonst die Pauschale. Vor dem Zahlen setzt der Kunde zwei Häkchen. Eines verweist auf den Fernabsatzvertrag und eines auf das Vorabinformationsformular, beides veröffentlichte Seiten dieser Site. Die Bestellung wird einmal geschrieben, wenn die Zahlung fertig ist oder eine Überweisung gewählt wird. Ein Warenkorb, den jemand mit einer E-Mail und dem Wunsch nach Angeboten liegen lässt, bekommt nach der Wartezeit des Arbeitsbereichs (vier Stunden, wenn nichts anderes gilt) eine Erinnerung.

Eine Lieferart kann Abholstellen nennen: ein Ort, eine Stadt und eine Adresse. Eine veröffentlichte Stelle einer veröffentlichten Art steht auf der Produktseite. Die Wahl nennt die Bestellung, zu der abgeholt wird. Die Bestellung zeigt den Ort. Von der Seite wird nichts bezahlt.

Ein angemeldeter Portal-Kunde kann ein veröffentlichtes Produkt auf eine Wunschliste setzen. Die Liste gehört nur ihm. Ein Fremder und eine Personalsitzung sehen sie nicht. Ein Kunde kann verlangen, benachrichtigt zu werden, wenn ein gemerktes Produkt wieder auf Lager ist, und erhält dann eine Mail.

Ein veröffentlichtes Angebot mit einem Preis steht im Produkt-Feed, als XML und als CSV. Die Produktseite zeigt diesen Preis nicht.

Ein veröffentlichtes Forum listet Fragen. Ein Portal-Kunde fragt, antwortet, stimmt einmal ab und nimmt eine Antwort an. Eine verborgene Frage oder Antwort steht nicht auf der Seite. Eine Frage trägt höchstens fünf Schlagwörter und das Brett filtert nach einem. Karma zählt angenommene Antworten und Stimmen; ein Kunde liest sein eigenes.

Eine veröffentlichte Stelle steht auf der Stellenseite. Ein Besucher bewirbt sich mit einem Namen und kann eine E-Mail, eine Telefonnummer, eine Notiz und einen Lebenslauf angeben. Der Lebenslauf ist ein PDF oder DOCX von höchstens 2 MB und wird beim Bewerber aufbewahrt. Die Bewerbung wird ein Bewerber der Öffnung, die die Stelle nennt. Ein Entwurf bleibt von der Seite.

Ein gelisteter Händler hat eine Seite: Name, Stadt und Stufe. Die Liste filtert nach Stadt und hat keine Karte. Ein nicht gelisteter Händler steht nicht darauf. Die Seite zeigt keinen Preis.

Eine Mailvorlage ist eine Liste derselben Blöcke wie eine Seite. Die Vorschau ist mailfestes HTML: kein Skript und kein Formular. Speichern behält die Vorlage. Von ihr wird nichts gesendet.

Ein Abonnieren-Block fragt nach einer E-Mail. Die Adresse wartet, bis die Person den Bestätigungslink aus der Mail sendet. Die Mail trägt auch einen Link zum Beenden. Die Zeile behält die Quelle und, nach der Bestätigung, die Zeit. Es wird nichts bezahlt.

Ein veröffentlichtes Produkt und ein veröffentlichter Beitrag haben je eine teilbare Karte, ein SVG des Namens. Sie zeigt keinen Preis. Ein Entwurf hat keine.

Der Blog listet veröffentlichte Beiträge mit Datum und Schlagwörtern und bietet RSS und Atom. Ein Kommentar bleibt unsichtbar, bis ihn jemand freigibt.
