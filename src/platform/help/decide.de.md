+++
id = "approvals.decide"
module = "approvals"
lang = "de"
title = "Freigeben, und vertreten lassen"
screens = ["approvals.waiting", "approvals.request", "approvals.decide_form", "approvals.delegations"]
asks = ["wo genehmige ich offene Anträge", "Urlaubsvertretung für Genehmigungen einrichten", "warum kann ich meinen eigenen Antrag nicht genehmigen"]
+++
Manche Arbeit wartet auf das Ja eines anderen: ein Auftrag über einem Betrag, eine Inventurdifferenz. Der Bildschirm **Freigaben** zeigt, was auf Ihre Entscheidung wartet.

## So geht es
1. Öffnen Sie **Freigaben** in der Gruppe **Tagesgeschäft**.
2. Die Liste zeigt **Was** angefragt ist, **Angefragt von** wem und welche Rolle es **Benötigt**. Öffnen Sie eine Zeile.
3. Auf der Karte können Sie einen Grund angeben. Wählen Sie für Ihren eigenen Antrag **Zurückziehen**, sonst **Ablehnen**, und bestätigen Sie. Zur Freigabe öffnen Sie in der Liste **Entscheiden**, wählen den Antrag und dann **Freigeben**.
4. Gehen Sie in Urlaub? Unter **Vertretungen** überträgt **Meine Freigabebefugnis übertragen** Ihre Befugnis für gewählte Tage; **Jetzt beenden** beendet sie früher.

## Gut zu wissen
- Ihren eigenen Antrag können Sie nicht selbst genehmigen. Löst Ihre Aktion eine automatische Anfrage aus, zeigt die Karte, wer entscheiden kann. Jeder Schritt braucht eine andere Person. Sie dürfen nur entscheiden, wenn sonst niemand infrage kommt oder alle anderen für spätere Schritte gebraucht werden. Diese Ausnahme wird im Verlauf vermerkt. Wer eine Regel erstellt oder ein Skript freigegeben hat, darf über Anfragen entscheiden, die andere ausgelöst haben.
- Wenn Sie den Vorschlag Ihres eigenen Assistenten annehmen oder einen allein gestarteten Import laden, gilt das als eigener Antrag.
- Sie können einen offenen Antrag ablehnen, wenn Sie ihn ausgelöst haben, einen früheren Schritt freigegeben haben oder einen der offenen Schritte übernehmen könnten. Scheidet jemand aus, zeigt die Karte, welche Rolle eine weitere Person braucht.
- Wenn eine freigegebene Aktion eine weitere Freigabe braucht, gilt dieselbe Ausnahme für alle, die sie zuvor beantragt oder genehmigt haben. Nur aktive, nicht gesperrte Konten mit Zugriff auf die App in diesem Unternehmen zählen. Ein Besuch ohne Anmeldung erscheint als „Ein Besucher der Website“.
- Ein Auftrag, den niemand angestoßen hat, erscheint als „Automatische Anfrage“. Bei Regeln und Skriptabonnements aus der Zeit vor dem Update ist unbekannt, wer sie angefordert hat.
- Ab welchem Betrag eine Freigabe nötig ist, legt der Inhaber unter **Freigabestufen** fest. Eine Stufe kann auch jede Schreibaktion des Builds als Gegenstand nennen und ihren ersten Schritt aus einer **Regeltabelle** lesen.
- Jede Freigabe und Ablehnung bleibt mit der entscheidenden Person im Prüfprotokoll.
- Auch eine Lagerausgabe kann auf ein Ja warten: Geben Sie unter **Freigabestufen** der **Lagerausgabe** eine Stufe ab der Menge, die eines braucht. Darunter und ohne Stufe geht die Ware sofort hinaus.

Unter Meine Anträge finden Sie Ihre eigenen Anträge und die Anträge, die Sie ausgelöst haben. Abgeschlossene Anträge bleiben 30 Tage in der Liste. Solange Zeilen auf Genehmigung warten, erreichen Sie die Liste auch über den Import.

Die Begründung steht auf der Antragskarte und unter Meine Anträge. Bei einer Ablehnung erhält die antragstellende Person den Grund. Bei einer Rücknahme werden alle benachrichtigt, die bereits zugestimmt haben oder gerade entscheiden sollen. Nach Ablehnung oder Rücknahme ist die Bestellung wieder ein Entwurf. Wenn Sie die Bestellung auf Entwurf zurücksetzen, wird der Antrag zurückgezogen.
