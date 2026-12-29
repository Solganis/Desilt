# Using Desilt

## Install and start

Desilt 1.0.0 is in development. To try it now, clone [the repository](https://github.com/Solganis/Desilt), install the [build prerequisites](CONTRIBUTING.md#build) and run this command from the checkout.

```sh
cargo run --release --locked -p desilt-gui
```

Cargo builds the desktop app in `target/release` and starts it. For future binary downloads use [GitHub Releases](https://github.com/Solganis/Desilt/releases). Match your operating system and CPU. Check the file against the SHA-256 in `SHA256SUMS` before opening it.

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

## Startup options

You can pass these options to the Desilt desktop app. When running from source, put them after `cargo run --release --locked -p desilt-gui --`.

| Option | Effect |
| --- | --- |
| `--rules FILE` | Use one INI file in place of the rule bases enabled in Settings |
| `--own-rules FILE` | Add rules from an INI or CleanerML XML file and replace rules with matching names |
| `--smoke [FRAMES]` | Scan immediately, scroll through the largest rule, print timings and exit. The default is 240 frames |
| `--help` | Show the available options |
| `--version` | Show the app version |
