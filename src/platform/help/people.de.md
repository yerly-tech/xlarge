+++
id = "identity.people"
module = "identity"
lang = "de"
title = "Personen einladen, und Rollen"
screens = ["identity.people", "identity.invite"]
asks = ["neuen Benutzer anlegen", "welche Rechte haben die Rollen", "Kollegin per E-Mail dazuholen"]
+++
Der Bildschirm **Personen** zeigt alle, die sich im Arbeitsbereich anmelden dürfen, mit Rolle und Status. Inhaber und Manager laden hier neue Personen ein.

## So geht es
1. Öffnen Sie **Personen** in der Gruppe **System** und drücken Sie **Einladen**.
2. Geben Sie **E-Mail**, **Name** und **Rolle** der Person ein und drücken Sie **Einladen**.
3. Ist der Mailversand eingerichtet, kommt die Einladung per E-Mail. Andernfalls kopieren Sie die einmalig angezeigte Adresse und den Code und geben Sie beides vertraulich weiter. Der Code gilt zehn Minuten. Läuft der Code vor der ersten Anmeldung ab, öffnen Sie die Person und wählen Sie **Neuen Code anzeigen**. Der bisherige Code wird ungültig.
4. Öffnen Sie eine Person, um ihre Rolle zu ändern. Als Inhaber können Sie nach einer Berechtigung suchen und diese hinzufügen.

## Gut zu wissen
- Rollen: Ein **Inhaber** darf alles; ein **Manager** führt das Geschäft und lädt Personen ein, besitzt den Arbeitsbereich aber nicht; **Bearbeiter** und **Buchhaltung** erledigen ihre Arbeit und sehen die Personen, ändern sie aber nicht; **Mitarbeiter** sehen nur.
- Nur ein Inhaber kann jemand anderen zum Inhaber machen.
- Ändert sich die Rolle einer Person, enden ihre offenen Sitzungen; sie meldet sich mit der neuen Rolle neu an.
- Mit der Rolle enden auch alle vorher ausgegebenen Codes. Darf die neue Rolle mehr, endet auch ein Passwort, das jemand anderes gesetzt hat. Es endet auch, wenn Sie eine Berechtigung hinzufügen oder eine Vollmacht erteilen, außer ein Inhaber hat es gesetzt. Dasselbe gilt für alles, was in einer Sitzung mit einem solchen Passwort oder mit einem Ihnen angezeigten Code entstanden ist: ein neues Passwort, ein Passkey, eine Authenticator-App, ein API-Schlüssel, ein verbundenes Programm; Benachrichtigungen im Browser hören auf, geplante Berichte und Regeln werden angehalten. Ohne Mailversand endet deshalb auch ein Passwort, das nach einem angezeigten Code gewählt wurde. Was nach einem Code an die eigene E-Mail-Adresse entstanden ist, bleibt. Ein verbundenes Programm bekommt nie mehr, als die Person bei ihrer Zustimmung durfte. Öffnen Sie die Person: Die Seite sagt, wie sie sich jetzt anmeldet.
- Wer nicht mehr Inhaber ist oder wessen Konto geschlossen oder gelöscht wird, verliert die API-Schlüssel, die er für andere erstellt hat, und die Passwörter, die er für Personen mit mehr Rechten als Mitarbeiter gesetzt hat.
- Einen API-Schlüssel erstellen Sie für sich selbst oder, als Inhaber, für jemanden, der kein Inhaber ist.
- Wer den Status **Geschlossen** hat, kann sich nicht anmelden und erhält keine Erinnerungsmail und keine Browserbenachrichtigung.
- Dem letzten Inhaber, der sich anmelden kann, kann die Rolle nicht genommen und das Konto nicht geschlossen werden. Ein anderer Inhaber braucht zuerst einen Zugang, den Sie nicht kennen.
