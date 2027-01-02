# Contributing

Thank you for helping. Bug reports, translations and pull requests are welcome. Please write them in English.

## Reporting a bug

Say which distribution and desktop you use, which file system the backup drive has, what you did and what happened. The history of the app often shows the reason. Remove private file names before you post it.

## Changing code

1. Install the tools as described in the [README](README.md#building).
2. Read [docs/architecture.md](docs/architecture.md). It explains the rules that keep files safe.
3. Try your change with `--demo`, never on your real files.
4. Run the same checks as the build server:

```sh
tools/test.sh
cargo clippy --all --locked -- -D warnings
```

Changes to `core` need a test: **this app must not lose files.** Do not run the tests as root, some of them rely on missing permissions.

To test against another file system, for example an exFAT stick:

```sh
BACKUP_TEST_DRIVES=/path/on/the/stick BACKUP_TEST_FORMAT=exfat tools/test.sh -p backup-core
```

The tests create folders of their own there and remove them afterwards.

## Texts and translations

The English text in the source code is the key; `app/languages/xx.json` holds the other languages. In code, write `t("Plain text")` or `f("{0} files", &[&n])`.

- **New or changed text:** update it in every language file. A test lists what is missing or no longer used.
- **Better translation:** change only the value on the right. Keep placeholders such as `{0}` or `{0:N0}`, and leading commas and spaces.
- **New language:** add a JSON file with all keys, then add it to `FILES` in `app/src/l10n.rs`, to the `--lang` help in `app/src/main.rs` and the man page, and to the launcher and metainfo files in `data`.

The name “My Backup” is not translated.

The guides for users have a German version next to them (`README.de.md`, `PRIVACY.de.md`). Change both together.

## Style

Follow the code around you. Comments are in English and say why, not what. The code is not formatted with `rustfmt`, so please do not reformat files.
