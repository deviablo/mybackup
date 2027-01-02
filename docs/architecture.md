# How My Backup works

The project has two parts. `core` works on files and knows no user interface. `app` is the GTK window around it.

## Modules

| File | Purpose |
| --- | --- |
| `core/src/service.rs` | Decides when to back up, finds drives, remembers settings and history, takes over backups on a new PC |
| `core/src/engine.rs` | One run: compare, plan, copy, check older copies |
| `core/src/copy.rs` | Copies one file and verifies it |
| `core/src/restore.rs` | Brings files back |
| `core/src/set.rs` | The backup on the drive: layout, permissions, deleted files |
| `core/src/scan.rs` | Reads a folder tree |
| `core/src/names.rs` | Rewrites names that a drive cannot store |
| `core/src/paths.rs` | The `Pc` trait: everything the core needs to know about the PC |
| `core/src/linux.rs` | `Pc` for a real Linux system: mount table, sysfs, udev, XDG folders |
| `core/src/schedule.rs` | The next daily time, correct across clock changes |
| `app/src/net.rs` | Finds and mounts network drives through GVfs |
| `app/src/ui/mod.rs` | State of the window and what happens on a click |
| `app/src/ui/model.rs` | What the pages say, without widgets |
| `app/src/ui/pages.rs` | The pages themselves |
| `app/src/update.rs` | Asks GitHub for the newest version, only when the user wants it |
| `app/src/look.rs` | Replaces accent colours of a desktop that cannot be read |
| `app/src/demo.rs` | A pretend PC and network for `--demo` |

`BackupService` lives on the thread of the window. File work runs on other threads and reports its progress back. Tests and the demo replace the real PC by implementing `Pc`.

## One run

1. **Compare.** The originals and the backup are both read afresh. Files are equal if size and date match, within two seconds. There is no database, so an interrupted run simply continues the next time.
2. **Check the space.** If the new files do not fit, nothing is changed.
3. **Clean up.** Deleted files and older versions that are more than 30 days old are removed. After a long break or a jump of the clock they stay for one more run, unless the space is needed.
4. **Move aside.** Files that no longer exist in the original move to the folder for deleted files.
5. **Copy.** See below.
6. **Check older copies.** For up to 5 minutes, or 10 seconds in runs the user starts, older copies are compared with their originals byte by byte. Bad ones are replaced. The next run goes on where this one stopped.

## Copying one file

A file is written under a temporary name and flushed. It is then read back, past the cache of the PC where the file system allows it, and compared by SHA-256. Only then does it move to its place. The previous version moves aside first. If the original changes meanwhile, the app tries again, up to three times.

## Rules that keep files safe

- **Doubt never means “deleted”.** A folder that is missing or cannot be read is reported, and its copies stay.
- **Nothing is overwritten by moving.** `copy::move_new` fails if there is a file already.
- **An empty mount point is not a drive.** Nothing is written if the folder of the backup is gone.
- **One owner.** `backup.json` names the installation that writes to a backup. If another PC takes it over, the first one stops.
- **Recovery comes first.** On a new PC nothing is backed up until the files are back, or the user decides to go on. Files that could not come back are listed in `Waiting` and never count as deleted.

## Format of a backup

```
Backup/<PC>/
  backup.json          description, see BackupInfo in core/src/models.rs
  backup.json.bak      the previous one, in case the first is damaged
  permissions.json     permissions that differ from the usual ones
  Files/<folder>/…     current state
  Deleted/<time>/
    deleted/<folder>/… deleted in the original
    version/<folder>/… earlier versions
  .tmp/                only during a run
```

The format is shared with the Windows version, so changes must stay compatible:

- `Names` says which folder names a backup uses. `en` means `Files`, `Deleted` and `deleted`; `de` means `Dateien`, `Geloescht` and `geloescht`. It is chosen when the backup is created and never changes. If it is missing, it means `de`.
- `Encoded` says that names are rewritten as in `core/src/names.rs`, because the drive has the rules of Windows.
- `Waiting` uses backslashes in paths, as on Windows.
- Unknown entries are kept as they are.

## Desktops

The app is made for GNOME and only uses what other desktops know as well: XDG autostart, GIO notifications and GVfs. Two things need a fallback, and neither is used on GNOME:

- Without the session manager of GNOME, `systemd-inhibit` keeps the PC awake during a backup.
- If the accent colour of the desktop cannot be read, `look.rs` uses blue.

## Files on the PC

| Place | Content |
| --- | --- |
| `~/.local/share/my-backup/config.json` | Settings and state |
| `~/.local/share/my-backup/log.json` | The last 100 entries of the history |
| `~/.config/autostart/io.github.deviablo.mybackup.desktop` | Start after signing in |
