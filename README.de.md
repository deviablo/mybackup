# My Backup für Linux

Automatisches Backup für Linux. Sichert deine Ordner jeden Tag auf eine zweite Festplatte, eine externe Festplatte, einen USB-Stick oder ein Netzlaufwerk (NAS, FRITZ!Box, anderer PC). Ohne Cloud.

*English version: [README.md](README.md)*

## Herunterladen

| Dein System | Datei |
| --- | --- |
| Ubuntu, Linux Mint, Pop!_OS, Debian | **[.deb herunterladen](https://github.com/deviablo/mybackup/releases/download/v1.0.0/my-backup_1.0.0_amd64.deb)** |
| Fedora, openSUSE | **[.rpm herunterladen](https://github.com/deviablo/mybackup/releases/download/v1.0.0/my-backup-1.0.0-1.x86_64.rpm)** |

Du weißt nicht, wie es weitergeht? Siehe [Installieren](#installieren).

![Übersicht](data/screenshots/overview.png)

## Was die App macht

- **Einrichtung in zwei Schritten:** Ordner auswählen, Laufwerk und Uhrzeit festlegen, fertig.
- **Kopiert nur Unterschiede:** neue und geänderte Dateien, erkannt an Größe und Änderungsdatum.
- **Prüft jede Kopie:** Jede geschriebene Datei wird vom Laufwerk zurückgelesen und verglichen. Zusätzlich vergleicht die App bei jedem Lauf einen Teil der älteren Kopien mit dem Original und ersetzt beschädigte.
- **30 Tage Sicherheitsnetz:** Gelöschte Dateien und alte Versionen bleiben 30 Tage erhalten.
- **Läuft von allein:** startet nach dem Anmelden, holt verpasste Sicherungen nach und setzt unterbrochene fort.
- **Oder nur von Hand:** Der Zeitplan lässt sich abschalten. Die App erinnert dann nach 14 Tagen ohne Sicherung.
- **Neuer PC:** erkennt ein vorhandenes Backup und bringt alle Dateien an ihren Platz zurück, auch ein Backup der Windows-Version.
- **Updates:** „Auf Updates prüfen“ im Info-Fenster sagt, ob es eine neuere Version gibt, und führt zu GitHub. Von allein sucht die App nie, und sie installiert nichts.
- **Kein eigenes Format:** Das Backup besteht aus normalen Dateien und ist auch ohne die App lesbar.

Sprachen: Englisch, Deutsch, Spanisch, Französisch, Italienisch, Portugiesisch (Brasilien).

## Installieren

Benötigt GTK 4.14 und libadwaita 1.5, also zum Beispiel Ubuntu 24.04, Debian 13, Fedora 40 oder neuer.

1. [Lade](#herunterladen) die Datei für dein System herunter. Sie liegt danach im Ordner `Downloads`.
2. Öffne die Datei mit einem Doppelklick und wähle „Installieren“. Klappt das nicht, öffne ein Terminal und führe den Befehl für dein System aus:

```sh
sudo apt install ~/Downloads/my-backup_1.0.0_amd64.deb        # Ubuntu, Linux Mint, Pop!_OS, Debian
sudo dnf install ~/Downloads/my-backup-1.0.0-1.x86_64.rpm     # Fedora
sudo zypper install --allow-unsigned-rpm ~/Downloads/my-backup-1.0.0-1.x86_64.rpm  # openSUSE
```

3. Öffne „My Backup“ im App-Menü.

Alle Versionen findest du auf der [Release-Seite](https://github.com/deviablo/mybackup/releases) unter „Assets“.

Gemacht für GNOME. Die App läuft auch unter COSMIC, Cinnamon und KDE Plasma und übernimmt dort die Farben des Desktops, solange sie lesbar sind.

Wird das Fenster geschlossen, läuft die App im Hintergrund weiter. Zum Anzeigen startest du sie einfach noch einmal, zum Beenden dient das Menü.

## Was unter Linux besonders ist

- **Dateirechte** stehen in `permissions.json` neben den Dateien. So bleiben Skripte ausführbar und SSH-Schlüssel privat, auch wenn das Laufwerk (exFAT, NTFS, Netzwerk) keine Rechte kennt.
- **Namen**, die ein solches Laufwerk nicht speichern kann, werden lesbar umgeschrieben: `Notiz 12:30?.txt` heißt dort `Notiz 12：30？.txt` und kommt unverändert zurück.
- **Groß- und Kleinschreibung:** Unterscheiden sich zwei Namen nur darin und kann das Laufwerk das nicht, wird eine der Dateien als übersprungen gemeldet.
- **Neue Platten mit Linux-Dateisystem** gehören dem Administrator. Die App legt darauf nach Rückfrage einen eigenen Ordner für dich an.
- **Netzlaufwerke** bindet der Desktop ein (GVfs). Das Passwort liegt im Schlüsselbund, nicht in der App.

## Aufbau des Backups

```
/media/anna/Backup-Platte/Backup/mein-pc/
  backup.json                          Beschreibung: welcher PC, welche Ordner, wann zuletzt
  permissions.json                     Dateirechte, die vom Üblichen abweichen
  Dateien/Bilder/...                   aktueller Stand
  Geloescht/2026-12-27_20-00-00/
    geloescht/Bilder/...               im Original gelöscht
    version/Dokumente/...              frühere Fassung einer geänderten Datei
```

Wird das Backup angelegt, während die App nicht auf Deutsch läuft, heißen die Ordner `Files` und `Deleted`. Die App versteht beides.

## Was nicht gesichert wird

- Verknüpfungen (Symlinks), leere Ordner, Pipes, Sockets und Geräte.
- Andere Laufwerke, die innerhalb eines Ordners eingehängt sind. Wähle sie als eigenen Ordner aus.
- Papierkörbe, Sperrdateien von LibreOffice, `Thumbs.db` und Ähnliches.
- Linux und die Programme selbst.
- „Alles Weitere“ lässt Daten und Zwischenspeicher von Programmen aus: `.config`, `.local`, `.cache`, `.var`, `snap`, `.nuget`, `.gradle`, `.m2`, `.npm`, `.cargo`, `.rustup`. Du kannst sie als eigenen Ordner hinzufügen.

Eigentümer, Gruppen, erweiterte Attribute und ACLs werden nicht gemerkt. Das Backup ist nicht verschlüsselt. Wer das Laufwerk hat, kann die Dateien lesen.

## Selbst bauen

```sh
sudo apt install rustup build-essential libgtk-4-dev libadwaita-1-dev rpm
rustup default stable
tools/test.sh               # alle Tests
cargo run --release         # starten
packaging/build.sh          # .deb und .rpm nach dist/
```

Ausprobieren, ohne echte Dateien anzufassen:

```sh
tools/make-demo.sh /tmp/demo
cargo run --release -- --demo /tmp/demo
```

Starte die App beim Entwickeln immer mit `--demo`. Sonst arbeitet sie mit deinen echten Ordnern und trägt nach der Einrichtung das selbst gebaute Programm in den Autostart ein.

| Ordner | Inhalt |
| --- | --- |
| `core` | Abgleich, Wiederherstellung, Zeitplan. Ohne Oberfläche, vollständig testbar. |
| `app` | Oberfläche (GTK 4, libadwaita) |
| `app/languages` | Übersetzungen, eine JSON-Datei je Sprache. Der englische Text ist der Schlüssel. |
| `data` | Symbol, Starter, Beschreibung |
| `docs` | Aufbau und Funktionsweise (Englisch) |
| `packaging` | Pakete bauen |
| `tools` | Tests, Demo-Daten |

Mit `BACKUP_TEST_DRIVES=/pfad BACKUP_TEST_FORMAT=exfat tools/test.sh -p backup-core` laufen die Tests gegen ein anderes Dateisystem.

## Mitmachen

Fehlerberichte, Übersetzungen und Pull Requests sind willkommen, am besten auf Englisch. Mehr dazu in [CONTRIBUTING.md](CONTRIBUTING.md).

## Lizenz

My Backup für Linux ist Open Source unter der [MIT-Lizenz](LICENSE): Du darfst die App nutzen, ändern und weitergeben. Hinweise zum Datenschutz: [PRIVACY.de.md](PRIVACY.de.md).
