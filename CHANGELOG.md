# Changelog

Notable changes to rakazo-stack. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-15

This is the first stable release of rakazo-stack. It includes the features and fixes from all three release candidates.

### Added

- Run `rakazo-stack lemonade` to manage the Instance's voice models in a browser on the same computer. Open the temporary URL it prints, then press Ctrl+C when you're done. Lemonade keeps running. On a Mac, the command downloads and caches the official browser app on first use for each Lemonade version. ([#145](https://github.com/kamui/rakazo-stack/pull/145))

## [0.1.0-rc.3] - 2026-12-14

### Added

- Setup now asks you to choose a Model provider separately for Rakazo chat and Hindsight memory. You can share one API key, use different keys at the same provider, or choose different providers. For a chat subscription, choose **Configure in Rakazo** and give Hindsight its own API key. ([#136](https://github.com/kamui/rakazo-stack/pull/136), [#138](https://github.com/kamui/rakazo-stack/pull/138), [#140](https://github.com/kamui/rakazo-stack/pull/140))
- Scripted setup accepts separate chat and memory providers and keys. Existing scripts can keep using `RAKAZO_STACK_MODEL_PROVIDER`. ([#140](https://github.com/kamui/rakazo-stack/pull/140))
- `rakazo-stack uninstall` removes an Instance and what setup put on the computer. ([#123](https://github.com/kamui/rakazo-stack/pull/123))
- Every command writes a run log, and `rakazo-stack logs` shows it. ([#122](https://github.com/kamui/rakazo-stack/pull/122))
- Setup's memory checks count the Owner's account copy of memory. ([#127](https://github.com/kamui/rakazo-stack/pull/127))

### Fixed

- On Rakazo v0.18.0, setup connects memory to the default Space instead of the account, and the Checklist's memory steps connect one Space. ([#124](https://github.com/kamui/rakazo-stack/pull/124), [#131](https://github.com/kamui/rakazo-stack/pull/131))
- When memory is off, the Checklist points each Space at its own settings on Rakazo v0.17.0 and later, and lists only Spaces on the Instance's own Hindsight. ([#132](https://github.com/kamui/rakazo-stack/pull/132), [#133](https://github.com/kamui/rakazo-stack/pull/133))
- Setup fixes for problems found in the Apple-silicon test run. ([#117](https://github.com/kamui/rakazo-stack/pull/117))
- On Windows, a program listening on Rakazo's web port at another address, such as Tailscale Serve on the tailnet address, no longer stops setup, update and restore. ([#134](https://github.com/kamui/rakazo-stack/pull/134))

## [0.1.0-rc.2] - 2026-11-27

### Added

- `rakazo-stack backup` writes one encrypted, self-checked Backup file. ([#102](https://github.com/kamui/rakazo-stack/pull/102))
- `rakazo-stack restore` brings an Instance back from a Backup. ([#103](https://github.com/kamui/rakazo-stack/pull/103))
- `rakazo-stack update` moves Components to newer releases behind a Backup, with Holds and a nudge when an update is available. It installs a newer program first, moves Postgres across major versions, and rolls a failed Update back. ([#104](https://github.com/kamui/rakazo-stack/pull/104), [#107](https://github.com/kamui/rakazo-stack/pull/107), [#108](https://github.com/kamui/rakazo-stack/pull/108))
- Setup runs Hindsight and connects the default Space to memory. ([#96](https://github.com/kamui/rakazo-stack/pull/96))
- Setup adds the computer-egress sidecar and checks that bot computers can't reach your computer or home network. ([#99](https://github.com/kamui/rakazo-stack/pull/99))
- On a Mac, the Instance's own Lemonade runs as a LaunchAgent. ([#100](https://github.com/kamui/rakazo-stack/pull/100))
- Setup connects the Owner's OpenAI or Gemini chat. ([#101](https://github.com/kamui/rakazo-stack/pull/101))
- README and user docs for v1. ([#114](https://github.com/kamui/rakazo-stack/pull/114))

### Fixed

- Ctrl-C during a Backup starts Rakazo again. ([#105](https://github.com/kamui/rakazo-stack/pull/105))
- A restore from another OS moves the Owner's voice to this OS's Whisper model. ([#116](https://github.com/kamui/rakazo-stack/pull/116))

## [0.1.0-rc.1] - 2026-11-27

### Added

- The `rakazo-stack` program, with `--version`, the lock, the Docker driver and preflight checks. ([#84](https://github.com/kamui/rakazo-stack/pull/84), [#85](https://github.com/kamui/rakazo-stack/pull/85))
- `rakazo-stack setup` starts Rakazo on localhost, creates the Owner and prints the Checklist. ([#86](https://github.com/kamui/rakazo-stack/pull/86), [#89](https://github.com/kamui/rakazo-stack/pull/89))
- The Lemonade relay, and voice through Lemonade connected for the Owner. ([#87](https://github.com/kamui/rakazo-stack/pull/87), [#95](https://github.com/kamui/rakazo-stack/pull/95))
- `install.sh` and the release workflow. ([#88](https://github.com/kamui/rakazo-stack/pull/88))
- Setup asks for the Model provider, checks its key and probes ZDR only. ([#91](https://github.com/kamui/rakazo-stack/pull/91))
- Setup puts the Instance on Tailscale or a bring-your-own URL. ([#92](https://github.com/kamui/rakazo-stack/pull/92))
- Setup asks for a Composio key and turns integrations on. ([#94](https://github.com/kamui/rakazo-stack/pull/94))
- `GITHUB_TOKEN` or `GH_TOKEN`, when set, is sent to GitHub's API. ([#97](https://github.com/kamui/rakazo-stack/pull/97))

### Fixed

- Ctrl-C at the password prompt restores the terminal. ([#90](https://github.com/kamui/rakazo-stack/pull/90))
- Shell variables stay out of Compose, and a stale model override is gone. ([#93](https://github.com/kamui/rakazo-stack/pull/93))

[Unreleased]: https://github.com/kamui/rakazo-stack/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/kamui/rakazo-stack/compare/v0.1.0-rc.3...v0.1.0
[0.1.0-rc.3]: https://github.com/kamui/rakazo-stack/compare/v0.1.0-rc.2...v0.1.0-rc.3
[0.1.0-rc.2]: https://github.com/kamui/rakazo-stack/compare/v0.1.0-rc.1...v0.1.0-rc.2
[0.1.0-rc.1]: https://github.com/kamui/rakazo-stack/releases/tag/v0.1.0-rc.1
