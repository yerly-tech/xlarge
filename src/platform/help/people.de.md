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
- Mit der Rolle enden auch alle vorher ausgegebenen Codes. Darf die neue Rolle mehr, endet auch ein Passwort, das jemand anderes gesetzt hat, mit den Passkeys, Authenticator-Apps, API-Schlüsseln und verbundenen Programmen, die nach der Anmeldung damit oder mit einem Ihnen angezeigten Code hinzugefügt wurden; Benachrichtigungen, geplante Berichte und Regeln der Person hören auf. Eine Berechtigung oder eine Vollmacht bewirkt dasselbe, außer ein Inhaber hat das Passwort gesetzt. Was nach einem Code an die eigene E-Mail-Adresse entstanden ist, bleibt. Öffnen Sie die Person: Die Seite sagt, wie sie sich jetzt anmeldet.
- Ist jemand nicht mehr Inhaber, enden die für andere erstellten API-Schlüssel. Bei Personen mit mehr Rechten als Mitarbeiter enden auch die ihnen angezeigten, noch unbenutzten Codes und die für sie gesetzten Passwörter. Ein Passwort, das nach der Anmeldung mit einem solchen Passwort oder Code gewählt wurde, bleibt, außer ein anderer Inhaber hat die Rolle geändert oder das Konto geschlossen. Wer das tut, behält die eigenen Anmeldewege.
- Einen API-Schlüssel erstellen Sie für sich selbst oder, als Inhaber, für jemanden, der kein Inhaber ist.
- Wer den Status **Geschlossen** hat, kann sich nicht anmelden und erhält keine Erinnerungsmail und keine Browserbenachrichtigung.
- So übergeben Sie den Arbeitsbereich: Machen Sie jemanden zum Inhaber, lassen Sie die Person sich anmelden und ein eigenes Passwort wählen, und ändern Sie dann Ihre eigene Rolle. Dem letzten Inhaber, der sich anmelden kann, kann die Rolle nicht genommen und das Konto nicht geschlossen werden.
