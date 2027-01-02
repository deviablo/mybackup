#!/bin/bash
# Builds dist/*.deb and dist/*.rpm. Needs cargo, libgtk-4-dev, libadwaita-1-dev, dpkg-deb and rpmbuild.
# Build on the oldest system the packages should run on: they need at least its C library.
set -euo pipefail
cd "$(dirname "$0")/.."
ID=io.github.deviablo.mybackup
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
MACHINE=$(uname -m); case $MACHINE in x86_64) ARCH=amd64;; aarch64) ARCH=arm64;; *) echo "unknown machine $MACHINE"; exit 1;; esac
umask 022
cargo build --release --locked -p my-backup
BIN=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')/release/my-backup
rm -rf dist; mkdir dist
WORK=$(mktemp -d); trap 'rm -rf "$WORK"' EXIT
ROOT=$WORK/root

install -Dm755 "$BIN" "$ROOT/usr/bin/my-backup"
install -Dm644 data/$ID.desktop -t "$ROOT/usr/share/applications"
install -Dm644 data/$ID.metainfo.xml -t "$ROOT/usr/share/metainfo"
install -Dm644 data/icons/$ID.svg -t "$ROOT/usr/share/icons/hicolor/scalable/apps"
install -Dm644 data/icons/$ID-symbolic.svg -t "$ROOT/usr/share/icons/hicolor/symbolic/apps"
install -Dm644 data/my-backup.1 -t "$ROOT/usr/share/man/man1"; gzip -9n "$ROOT/usr/share/man/man1/my-backup.1"

# ---- .rpm
mkdir -p "$WORK/rpm"
cat > "$WORK/my-backup.spec" <<SPEC
Name: my-backup
Version: $VERSION
Release: 1
Summary: Automatic daily backup of your folders
License: MIT
URL: https://github.com/deviablo/mybackup
Requires: (gtk4 >= 4.14 or libgtk-4-1 >= 4.14)
Requires: (libadwaita >= 1.5 or libadwaita-1-0 >= 1.5)
Recommends: (gvfs-smb or gvfs-backend-samba)
Recommends: gvfs-fuse
Recommends: udisks2
Recommends: polkit
%description
Copies your folders every day to a second drive, a USB stick or a network
drive. Reads back every copy, keeps deleted files for 30 days and brings
everything back on a new PC. Backups are normal files, without any cloud.
%install
cp -a $ROOT/. %{buildroot}
install -Dm644 $PWD/LICENSE %{buildroot}/usr/share/licenses/my-backup/LICENSE
%files
/usr/bin/my-backup
/usr/share/applications/$ID.desktop
/usr/share/metainfo/$ID.metainfo.xml
/usr/share/icons/hicolor/*/apps/*
/usr/share/man/man1/my-backup.1.gz
%license /usr/share/licenses/my-backup
SPEC
rpmbuild -bb --quiet --target "$MACHINE" --define "_topdir $WORK/rpm" --define "_rpmdir $PWD/dist" --define "_rpmfilename %%{NAME}-%%{VERSION}-%%{RELEASE}.%%{ARCH}.rpm" --define "_build_id_links none" --define "debug_package %{nil}" "$WORK/my-backup.spec"

# ---- .deb
DOC=$ROOT/usr/share/doc/my-backup
mkdir -p "$DOC" "$ROOT/DEBIAN"
{ printf 'Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\nUpstream-Name: My Backup\nSource: https://github.com/deviablo/mybackup\n\nFiles: *\nCopyright: 2026 My Backup for Linux contributors\nLicense: Expat\n'; tail -n +5 LICENSE | sed 's/^$/./; s/^/ /'; } > "$DOC/copyright"
printf 'my-backup (%s) stable; urgency=medium\n\n  * See https://github.com/deviablo/mybackup/releases\n\n -- Deviablo <noreply@github.com>  %s\n' "$VERSION" "$(date -R -d 2027-01-02)" | gzip -9n > "$DOC/changelog.gz"
GLIBC=$(objdump -T "$BIN" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -Vu | tail -1)
cat > "$ROOT/DEBIAN/control" <<CONTROL
Package: my-backup
Version: $VERSION
Architecture: $ARCH
Maintainer: Deviablo <noreply@github.com>
Installed-Size: $(du -sk --exclude=DEBIAN "$ROOT" | cut -f1)
Depends: libc6 (>= $GLIBC), libgcc-s1, libgtk-4-1 (>= 4.14), libadwaita-1-0 (>= 1.5)
Recommends: gvfs-backends, gvfs-fuse, udisks2, pkexec
Section: utils
Priority: optional
Homepage: https://github.com/deviablo/mybackup
Description: Automatic daily backup of your folders
 Copies your folders every day to a second drive, a USB stick or a network
 drive. Reads back every copy, keeps deleted files for 30 days and brings
 everything back on a new PC. Backups are normal files, without any cloud.
CONTROL
(cd "$ROOT" && find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums)
dpkg-deb --root-owner-group -Zxz --build "$ROOT" "dist/my-backup_${VERSION}_$ARCH.deb" >/dev/null
ls -l dist
