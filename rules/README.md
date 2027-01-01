# Rules

`Winapp2.ini` is a copy of the community rule file from https://github.com/MoscaDotTo/Winapp2, version 260915, licensed under CC BY-SA 4.0. It is not part of this project's own code.

[reviewed-junk.txt](reviewed-junk.txt) lists the Winapp2 rules reviewed for automatic selection. [reviewed-junk.ini](reviewed-junk.ini) contains the corresponding entries from [Winapp2.ini](Winapp2.ini) under the same CC BY-SA 4.0 license. Desilt preselects files only when the entire rule matches its reviewed entry. Additional checks limit which files can be selected automatically.

`Winapp3.ini`, the aggressive set of the same project, is not kept here and does not come with the program. Its authors ask to be asked before anyone passes it on, so the window downloads it from their repository when the user says so.

`Desilt.ini` is this project's own and is built into the program: rules that need what no rule base can say. One rule empties the Recycle Bin of the user's account on every fixed drive, and it takes the place of the rule of that name in `Winapp2.ini`, which knows the system drive only. The other empties the Recycle Bin folders that accounts without a profile on this computer left on those drives: a removed account, an earlier or another installation of Windows, another computer the drive was used in. An account whose profile was deleted while the account stayed counts as one of them. Both rules take only what is named as an item of a Recycle Bin. They use three variables of this program: `%FixedDrive%` for every drive that stays in the machine, `%UserSid%` for the id of the account the program runs as, and `%RemovedSid%` for the ids of the accounts without a profile. Own rules may use them too.

## Selection of Winapp2 files

Only ordinary cache directories at known browser profile locations are eligible for preselection. Select all can include extra browser data, settings and recovery files. Review the selected items before confirming cleanup. View selection in the confirmation window groups personal data, additional files and developer rules with their warnings. Rules flagged as dangerous by their authors still require explicit approval.

## Linux and macOS

Desilt ships its own system and application catalogs for [Linux](linux/README.md) and [macOS](macos/README.md). Only the system catalog is enabled by default. Application caches need manual selection. To import supported CleanerML rules from a local XML file, open Settings → Own rules → Add. Imported options start unchecked. Their warnings are available under View selection before cleanup.

## Developer tools

`Developer.ini` ships with Desilt. It is off by default. Each rule starts unticked. Selected developer files are included in the main cleanup confirmation. Desilt leaves tools open. Let builds and installs finish before clearing their caches to avoid interrupting work. Removing caches can break offline builds. Other rule bases may have their own rules for the same tools.

The 24 rules use Winapp2 syntax with a Desilt extension. Keep `DesiltFilter` with each rule. It narrows the file masks by checking directory structure, names and, where appropriate, timestamps at scan and cleanup. Older Desilt versions skip rules with an unknown key.

* Cargo archives, Go build objects, npm content and index entries, pip HTTP responses, sccache objects, vcpkg archives and Yarn Classic v6 packages are limited to known cache layouts. Extracted Cargo sources, pip wheels, Yarn Berry, uv and ccache are outside this set.
* Gradle daemon logs must be unchanged for at least 14 days. npm debug logs have their own rule.
* JetBrains caches, rotated logs and temporary files are separate choices. Temporary files must be unchanged for at least 7 days. An IDE directory with a port or lock marker is skipped. Markers may outlive a process and their absence does not prove the IDE is closed.
* npx installations must have a recognized layout and pass a whole-tree check. Recent directory writes or file creation, modification or access within 90 days disqualify the installation. Windows may delay or omit access timestamps. An old timestamp does not prove a package is unused.

* NuGet HTTP response files in recognized feeds, VS Code logs under timestamped sessions and incomplete rustup downloads with a digest name require 30 days without writes.
* Project rules inspect only roots added in Preferences with Developer enabled. They require an appropriate project manifest, an old artifact directory and no recent activity recorded for root files or files inside the artifact for 90 days. A link, unreadable child, protected name or nested repository disqualifies the artifact. Python build and dist rules match only object files, bytecode and distribution archives. Review every path, especially environments and archives.

To preview matches, enable Developer in Settings and select Scan. Review the file list for each rule before choosing what to clean.

## Managed caches

Enable Developer in Settings, then open Preferences → Managed caches. Choose Inspect for one tool. Desilt shows the result before offering a separate irreversible action. Automatic scans and the main Clean action never launch these tools. These operations bypass Desilt Trash. Their requests and outcomes appear in History. Close builds and package managers first.

| Tool | Preview and operation |
| --- | --- |
| uv | The preview shows the full cache size. [Prune](https://docs.astral.sh/uv/concepts/cache/) can remove unused entries and cached environments. Desilt refuses to prune when it detects a nonempty environment store. |
| Conda | Desilt previews [cached package archives](https://docs.conda.io/projects/conda/en/stable/commands/clean.html) in the selected installation's `pkgs` directory. Only those archives are eligible. |
| Docker | Desilt checks the local engine for build cache and reports its total size. [Builder prune](https://docs.docker.com/reference/cli/docker/builder/prune/) is limited to dangling build cache. Desilt never requests removal of images, containers or volumes. |
| Ollama | Desilt lists [local models](https://docs.ollama.com/api/tags) and checks [loaded models](https://docs.ollama.com/api/ps). Select one inactive model to request its removal. Other names for a loaded model are also unavailable for removal. |

The preview is repeated before dispatch. The tool decides which cache entries qualify when it runs. The displayed size is no guarantee of free space. A timeout or error can leave a partially completed action. Inspect again before retrying.

Only standard local installations are discovered. Custom package paths, remote Docker contexts, rootless sockets and custom Ollama hosts are outside this integration. The Ollama service must be running on the local loopback address at port 11434. If a command is unavailable or returns an unknown format, Desilt does not fall back to direct file deletion.
