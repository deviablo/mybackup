#!/bin/bash
# Creates a pretend PC with example files for "my-backup --demo FOLDER".
set -e
[ -n "$1" ] || { echo "make-demo.sh FOLDER"; exit 2; }
[ -e "$1" ] && { echo "$1 already exists."; exit 1; }
mkdir -p "$1"; cd "$1"
RANDOM=1
file() { mkdir -p "PC/$(dirname "$1")"; head -c $(($2 * 1024 + RANDOM % 900)) /dev/zero > "PC/$1"; touch -d "$((20 + RANDOM % 380)) days ago" "PC/$1"; }
file 'Desktop/Shopping list.txt' 1; file Desktop/Screenshot.png 420
file Documents/Resume.odt 84; file 'Documents/Household budget.ods' 61; file Documents/Notes.txt 2; file 'Documents/Taxes 2025.pdf' 910; file Documents/Contracts/Lease.pdf 640; file Documents/Contracts/Insurance.pdf 380
file Pictures/Family.jpg 2800; file 'Pictures/Summer vacation/IMG_2041.jpg' 3100; file 'Pictures/Summer vacation/IMG_2042.jpg' 2950; file 'Pictures/Summer vacation/Beach/IMG_2050.jpg' 3300
file Videos/Wedding.mp4 90000; file 'Videos/Vacation 2025.mp4' 52000; file 'Music/Favorites/Song 1.mp3' 5200; file 'Music/Favorites/Song 2.mp3' 4700
file Downloads/Manual.pdf 1200; file Projects/Quote.odt 45; file Projects/Website/index.html 12
file .config/internal.dat 5
mkdir -p 'Drives/D Data drive' 'Drives/E Backup drive' 'Drives/F Transfer' Network/NAS/{Backup,Family}
