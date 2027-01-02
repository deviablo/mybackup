# Datenschutz

My Backup verarbeitet deine Dateien ausschließlich auf deinem PC und auf dem Laufwerk, das du auswählst.

- Es gibt kein Konto, keine Werbung und keine Nutzungsstatistik. Die App geht nur ins Internet, wenn du im Info-Fenster „Auf Updates prüfen“ wählst: Dann fragt sie bei GitHub nach der Nummer der neuesten Version. GitHub sieht dabei wie bei jedem Besuch deine IP-Adresse. Es wird nichts heruntergeladen oder installiert.
- Solange du ein Laufwerk auswählst, sucht die App in deinem Heimnetz nach Geräten mit freigegebenen Ordnern. Verbindest du eines, speichert der Schlüsselbund deines Desktops die Anmeldung. Die App selbst speichert kein Passwort.
- Auf dem Backup-Laufwerk speichert die App Kopien deiner ausgewählten Ordner sowie den Namen deines PCs, die Pfade der Ordner, den Pfad deines Benutzerordners und Dateirechte. Das ist nötig, um alles auf einem neuen PC wiederherzustellen.
- Das Backup ist nicht verschlüsselt. Bewahre das Laufwerk sicher auf.
- Einstellungen und Verlauf liegen in `~/.local/share/my-backup`, der Autostart in `~/.config/autostart`. Beides bleibt beim Deinstallieren erhalten, bis du es löschst.
