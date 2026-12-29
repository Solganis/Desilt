This is a temporary test release for verifying downloads and updates on Windows, Linux and macOS. The files and tag may be removed after testing.

## At a glance

| Feature | What to try |
|---|---|
| [Scan and review](https://github.com/Solganis/Desilt/blob/main/USAGE.md#scan-and-clean) | Scan a test profile and inspect the file list before selecting anything |
| [Desilt Trash](https://github.com/Solganis/Desilt/blob/main/USAGE.md#scan-and-clean) | Move a disposable file to Desilt Trash, then restore it from History |
| [Developer rules](https://github.com/Solganis/Desilt/blob/main/rules/README.md#developer-tools) | Enable Developer in Settings and review tool caches and old build artifacts |

Use a disposable profile. Permanent deletion cannot be undone. The stable update channel excludes prereleases.

## Verify a download

Download the file and its matching `.sigstore.json` bundle. With [Cosign](https://docs.sigstore.dev/cosign/system_config/installation/) installed, set `file` to your download in Bash and run

```bash
file=Solganis.Desilt-win-Portable.zip
cosign verify-blob --bundle "$file.sigstore.json" \
  --certificate-identity https://github.com/Solganis/Desilt/.github/workflows/release.yml@refs/heads/main \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com "$file"
```

You can verify `SHA256SUMS` the same way before comparing the checksums. The signatures are separate from native operating system code signing.
