# Using Desilt

## Install and start

Desilt 1.0.0 is in development. To try it now, clone [the repository](https://github.com/Solganis/Desilt), install the [build prerequisites](CONTRIBUTING.md#build) and run the following commands from the checkout.

```sh
cargo build --release --locked --workspace
cargo run --release --locked -p desilt-gui
```

The executables are in `target/release`. For future binary downloads use [GitHub Releases](https://github.com/Solganis/Desilt/releases). Match your operating system and CPU. Check the file against the SHA-256 in `SHA256SUMS` before opening it.

| Platform | Package | Start |
| --- | --- | --- |
| Windows x64 | Installer or portable ZIP | Run Setup or extract the whole ZIP and use the top-level Desilt launcher |
| Linux x64 or ARM64 | AppImage | Make the file executable with `chmod +x` and run it from a writable folder |
| macOS Intel or Apple silicon | ZIP | Extract Desilt.app and move it to a writable Applications folder |

## Scan and clean

1. Run as your regular user. Close applications whose files you plan to clean.
2. Select **Scan**. Review each selected rule and its file list. Scanning does not remove files.
3. Clear anything you want to keep. Use **Settings → Preferences** to exclude files and folders across scans. The information icon beside the selected size explains automatic selection.
4. Before cleaning, choose whether to use **Desilt Trash**. Review the final selection and confirm only the intended operation.

Permanent deletion cannot be undone in Desilt. Keep a separate backup of important data. Desilt Trash keeps eligible files on the same volume and does not free space until you delete them permanently. Open **Settings → History** to restore a file or discard it. To restore, the original folder must still exist and the original name must be available. History also shows the cleanup journal. Review paths and remove personal information before sharing a log.

Automatic checks for rule and application updates are off by default. Review [rule sources and Developer operations](rules/README.md) before enabling them. Only load rules from sources you trust. Actions through external tools require a separate confirmation and do not use Desilt Trash.

## Command line

The GUI accepts `--rules FILE` to replace the enabled bases and `--own-rules FILE` to add or override rules. `--smoke [FRAMES]` runs a timed scan and exits. Use `--help` or `--version` for command help or the build version.

The separate `desilt-cli` executable uses its own selection. GUI exclusions and Desilt Trash do not apply. Run these read-only examples from a Windows checkout. On Linux and macOS, use `scan --base system --files` for the built-in rules.

```sh
cargo run --locked -p desilt-cli -- rules check rules/Winapp2.ini
cargo run --locked -p desilt-cli -- scan --rules rules/Winapp2.ini --class junk --files
```

| Command | Result |
| --- | --- |
| `rules check FILE` | Reports parsed rules and diagnostics for INI or CleanerML XML without scanning |
| `scan` | Lists matches and totals without deleting anything |
| `clean` | Requires at least one `--rule` or `--class`. Previews results unless `--confirm` is present |

Both `scan` and `clean` support the following options.

| Option | Meaning |
| --- | --- |
| `--rules FILE` | Select an INI base. Required on Windows. Repeat for multiple bases, with earlier names taking precedence |
| `--base NAME` | Linux and macOS only. Choose `system` (default), `applications` or `developer` instead of `--rules` |
| `--own-rules FILE` | Add or override rules from INI or supported CleanerML XML |
| `--rule NAME`, `--class CLASS`, `--except NAME` | Include rules by name or class, then exclude named rules. Each option can be repeated. Classes are `junk`, `personal` and `unsorted` |
| `--files` | Include individual file paths and sizes |

Only `clean` accepts `--confirm` for permanent deletion and `--journal FILE` for a new log file. Confirmed cleanup evaluates current files again. Name each sensitive, Developer, Winapp3 or CleanerML rule individually. Read the report for skipped paths or failures.

Reports go to standard output. Errors go to standard error. Exit codes are 0 for success, 1 for a command failure, 2 for invalid arguments and 3 for partial cleanup.
