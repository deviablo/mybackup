# My Backup for Linux

Automatic backup for Linux. It copies your folders every day to a second hard drive, an external drive, a USB stick or a network drive (NAS, router, another PC). Without any cloud.

*Deutsche Fassung: [README.de.md](README.de.md)*

## Download

| Your system | File |
| --- | --- |
| Ubuntu, Linux Mint, Pop!_OS, Debian | **[Download .deb](https://github.com/deviablo/mybackup/releases/download/v1.0.0/my-backup_1.0.0_amd64.deb)** |
| Fedora, openSUSE | **[Download .rpm](https://github.com/deviablo/mybackup/releases/download/v1.0.0/my-backup-1.0.0-1.x86_64.rpm)** |

Not sure how to go on? See [Installing](#installing).

![Overview](data/screenshots/overview.png)

## What it does

- **Setup in two steps:** choose folders, choose a drive and a time, done.
- **Copies only differences:** new and changed files, detected by size and modification date.
- **Checks every copy:** each written file is read back from the drive and compared. On every run the app also compares some older copies with their originals and replaces damaged ones.
- **30-day safety net:** deleted files and older versions are kept for 30 days.
- **Runs by itself:** starts after you sign in, catches up on missed backups and resumes interrupted ones.
- **Or only by hand:** the schedule can be switched off. The app then reminds you after 14 days without a backup.
- **New PC:** recognizes an existing backup and puts all files back where they belong, also a backup of the Windows version.
- **Updates:** “Check for updates” in the about window says whether there is a newer version and leads to GitHub. The app never looks by itself and installs nothing.
- **No proprietary format:** the backup consists of normal files you can open without the app.

Languages: English, German, Spanish, French, Italian, Portuguese (Brazil).

## Installing

Requires GTK 4.14 and libadwaita 1.5, for example Ubuntu 24.04, Debian 13, Fedora 40 or later.

1. [Download](#download) the file for your system. It ends up in your `Downloads` folder.
2. Open the file with a double click and choose “Install”. If that does not work, open a terminal and run the command for your system:

```sh
sudo apt install ~/Downloads/my-backup_1.0.0_amd64.deb        # Ubuntu, Linux Mint, Pop!_OS, Debian
sudo dnf install ~/Downloads/my-backup-1.0.0-1.x86_64.rpm     # Fedora
sudo zypper install --allow-unsigned-rpm ~/Downloads/my-backup-1.0.0-1.x86_64.rpm  # openSUSE
```

3. Open “My Backup” from the app menu.

All versions are on the [releases page](https://github.com/deviablo/mybackup/releases), under “Assets”.

Made for GNOME. It also works on COSMIC, Cinnamon and KDE Plasma, where it uses the colours of the desktop as long as they are readable.

When you close the window, the app keeps running in the background. Start it again to see it; quit it from the menu.

## What is special about Linux

- **File permissions** are kept in `permissions.json` next to the files. Scripts stay executable and SSH keys private, even if the drive (exFAT, NTFS, network) knows no permissions.
- **Names** such a drive cannot store are rewritten in a readable way: `Note 12:30?.txt` is stored as `Note 12：30？.txt` and comes back unchanged.
- **Upper and lower case:** if two names differ only in case and the drive cannot tell them apart, one of the files is reported as skipped.
- **New drives with a Linux file system** belong to the administrator. After asking, the app creates a folder on them for you.
- **Network drives** are mounted by the desktop (GVfs). The password is in your keyring, not in the app.

## Layout of a backup

```
/media/anna/Backup drive/Backup/my-pc/
  backup.json                          description: which PC, which folders, when last
  permissions.json                     file permissions that differ from the usual ones
  Files/Pictures/...                   current state
  Deleted/2026-12-27_20-00-00/
    deleted/Pictures/...               deleted in the original
    version/Documents/...              earlier version of a changed file
```

If the app runs in German when the backup is created, the folders are called `Dateien` and `Geloescht`. Both kinds work in every language. Details: [docs/architecture.md](docs/architecture.md).

## What is not backed up

- Symbolic links, empty folders, pipes, sockets and devices.
- Other drives mounted inside a folder. Choose them as a folder of their own.
- Trash folders, LibreOffice lock files, `Thumbs.db` and the like.
- Linux and the programs themselves.
- “Everything else” leaves out data and caches of programs: `.config`, `.local`, `.cache`, `.var`, `snap`, `.nuget`, `.gradle`, `.m2`, `.npm`, `.cargo`, `.rustup`. You can add them as a folder of your own.

Owners, groups, extended attributes and ACLs are not kept. The backup is not encrypted. Whoever has the drive can read the files.

## Building

```sh
sudo apt install rustup build-essential libgtk-4-dev libadwaita-1-dev rpm
rustup default stable
tools/test.sh               # all tests
cargo run --release         # start
packaging/build.sh          # .deb and .rpm in dist/
```

To try it without touching real files:

```sh
tools/make-demo.sh /tmp/demo
cargo run --release -- --demo /tmp/demo
```

While developing, always start the app with `--demo`. Without it the app works on your real folders, and once it is set up it enters the program you just built into your autostart.

| Folder | Content |
| --- | --- |
| `core` | Comparing, copying, restoring, scheduling. No user interface, fully testable. |
| `app` | User interface (GTK 4, libadwaita) |
| `app/languages` | Translations, one JSON file per language. The English text is the key. |
| `data` | Icon, launcher, description |
| `docs` | How the app works inside |
| `packaging` | Builds the packages |
| `tools` | Tests, demo data |

## Contributing

Bug reports, translations and pull requests are welcome, see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

My Backup for Linux is open source under the [MIT license](LICENSE): you may use, change and share it. Privacy: [PRIVACY.md](PRIVACY.md).
