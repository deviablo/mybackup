# Privacy

My Backup processes your files only on your PC and on the drive you choose.

- There is no account, no advertising and no usage statistics. The app only goes online when you choose “Check for updates” in the about window: then it asks GitHub for the number of the newest version. GitHub sees your IP address, as with every visit. Nothing is downloaded or installed.
- While you choose a drive, the app looks for devices with shared folders in your home network. If you connect one, the keyring of your desktop stores the sign-in. The app itself stores no password.
- On the backup drive the app stores copies of the folders you selected, the name of your PC, the paths of the folders, the path of your home folder and file permissions. This is needed to restore everything on a new PC.
- The backup is not encrypted. Keep the drive in a safe place.
- Settings and history are in `~/.local/share/my-backup`, the autostart entry is in `~/.config/autostart`. Both stay after uninstalling until you delete them.
