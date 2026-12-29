# Contributing to Desilt

Use [GitHub Issues](https://github.com/Solganis/Desilt/issues) for bugs and feature requests. For bugs, include your operating system, Desilt version or commit, steps to reproduce, and expected and actual results. [Report vulnerabilities privately](SECURITY.md).

## Governance

[Solganis](https://github.com/Solganis) is the sole maintainer. Contributors propose changes through issues and pull requests. The maintainer reviews proposals, decides scope and acceptance, handles private security reports and prepares releases. If a decision needs another look, add new evidence to the original discussion. The [code of conduct](CODE_OF_CONDUCT.md) applies throughout.

## Roadmap for 2027

The priorities for the next year are reliable cleanup and recovery on Windows, Linux and macOS, broader application and Developer rules, and lower memory use during large scans. Changes to rules should preserve user exclusions and keep sensitive choices explicit. Advertising, telemetry and mandatory background services are outside the plan.

## Architecture

The [desktop app](crates/gui) keeps user preferences and scan selections. The [core](crates/core) parses rules, resolves paths, scans files and records cleanup operations. It uses native filesystem handles on Windows and descriptor-relative operations on Unix. Developers can build [desilt-cli](crates/cli) from source to test the core. Release packages include only the desktop app.

The [rule updater](crates/update) downloads rule data. The [application updater](crates/gui/src/program.rs) uses Velopack to check and install compatible application packages. The two update settings are independent. See [security boundaries](SECURITY.md#security-boundaries).

## Small contributions

Good first tasks include checking one translated dialog at a narrow window size, adding a parser test for a skipped rule or verifying a [startup option](USAGE.md#startup-options). Include the steps and result in the pull request.

## Build

Install [rustup](https://rustup.rs/). The repository [pins the Rust toolchain](rust-toolchain.toml).

- Windows requires the MSVC C++ build tools and Windows SDK.
- On Ubuntu, install the [native dependencies used by CI](.github/ci/setup.sh) and `fonts-noto-cjk` for language tests.
- On macOS, install the Xcode Command Line Tools with `xcode-select --install`.

Run `cargo build --workspace --locked` from the repository root on any of these platforms.

## Test and submit

Follow the [Rust Style Guide](https://doc.rust-lang.org/style-guide/) and the workspace Clippy configuration. New features must include automated tests. Add a regression test for each bug fix. Test deletion only in an isolated temporary directory. Use `scan` on real data. For cleanup rules, follow the [rules guide](rules/README.md).

Install [cargo-nextest](https://nexte.st/) and run the checks from a desktop session. Windows filesystem tests need NTFS.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo nextest run --workspace --locked
```

## Rule import tests

The [Fuzz workflow](.github/workflows/fuzz.yml) checks Winapp2 diagnostics and CleanerML import decisions in memory. It runs weekly for five minutes per format or manually for one minute per format. Each run starts with the examples in `fuzz/seeds` and reuses the previous successful corpus when available.

For a short run on Linux x64, use the project Rust toolchain and a C++ compiler.

```sh
cargo install cargo-fuzz --version 0.13.2 --locked
cargo fetch --manifest-path fuzz/Cargo.toml --locked
for target in winapp2 cleanerml; do
    mkdir -p "fuzz/corpus/$target"
    cargo fuzz run --dev --sanitizer none --target x86_64-unknown-linux-gnu \
        "$target" "fuzz/corpus/$target" "fuzz/seeds/$target" -- \
        -dict="fuzz/$target.dict" -max_len=4096 -runs=2048 -seed=12345
done
```

To replay a failing input, pass its path in place of the two corpus directories. Add a focused regression test to `desilt-core` when fixing a mismatch.

## Review

Open a focused pull request against `main`. Describe the change, the platforms you tested, and the results. Update the user guide when behavior changes. The maintainer reviews the diff, reproduction steps, tests, documentation and [CI results](.github/workflows/ci.yml), including line and function coverage. For cleanup changes, demonstrate what stays on disk as well as what is removed. Address unresolved safety concerns and failing checks before acceptance. The maintainer can also push changes directly to `main`.
