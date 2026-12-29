# Reporting a vulnerability

[Report a vulnerability privately on GitHub](https://github.com/Solganis/Desilt/security/advisories/new). Sign in, fill out the advisory form and submit it to the maintainer over HTTPS. Keep details out of public issues and pull requests.

If you cannot use GitHub, email Solganis at <solganis.dev@gmail.com> to arrange a private exchange. Do not send sensitive material by unencrypted email.

Include your Desilt version or commit, operating system, potential impact, and steps to reproduce with sample files. If a cleanup rule is involved, include its name and source. Remove personal paths, credentials, and other sensitive data before sending.

## Response process

Solganis reviews reports privately, acknowledges receipt and asks for missing details. The maintainer reproduces the issue using disposable files, assesses affected platforms and versions, and coordinates a fix and disclosure with the reporter. Confirmed fixes receive regression tests. The maintainer documents the impact, affected versions, mitigations and corrected version in the advisory or release notes. Reporters receive credit with their consent.

## Security boundaries

Desilt runs with the current user's permissions. It aims to restrict cleanup to the selected scope, leave protected files alone and record operations before removal. Use a regular account and keep a separate backup of important files. Desilt cannot determine whether every file is valuable to you.

| Boundary | Risk and controls | What to verify |
| --- | --- | --- |
| Rules and local paths | A rule can be overbroad. Desilt parses supported operations, limits automatic selection and applies [protected names](crates/core/src/protect.rs). Load only trusted rules and review the results. | [Rule review policy](crates/core/src/reviewed.rs) |
| Scan and cleanup | A directory may change while it is being read. The scanner rejects incomplete listings, avoids following links and checks identity and size before removing listed files. File identity is not a content hash. | [File selection and removal](crates/core/src/scan/walk.rs) |
| Journal and recovery | A failed intent write stops further cleanup. Desilt Trash checks recovery records and refuses to overwrite an existing destination. Permanent deletion is irreversible. | [Journal](crates/core/src/journal.rs) and [recovery](crates/core/src/quarantine.rs) |
| External tools | Package managers and local services control their own data. Their operations require separate confirmation and are outside Desilt Trash. | [Supported operations](rules/README.md#managed-caches) |
| Updates | The rule downloader uses HTTPS and system certificate verification. Application updates use GitHub HTTPS, per-platform manifests and SHA-256 checks. A checksum from the same source cannot independently authenticate the publisher. | [Rule transport](crates/update/src/fetch.rs) and [package checks](crates/gui/src/program/package.rs) |

Local settings and logs can contain personal paths. Protect the account and the data directory. Desilt does not defend against a compromised operating system, publisher account or another process already controlling the user's account.
