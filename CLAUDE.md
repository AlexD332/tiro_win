# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

Tiro records Meetings, transcribes them as they happen and summarizes them. The desktop app is a tray app for KDE Plasma (Fedora) and Windows; the Android app records in-person Meetings. Both are one Tauri 2 app (Rust + Svelte 5 + TypeScript). [README.md](README.md) covers user-facing behaviour, build prerequisites, signing and releases.

## Commands

```sh
npm install
npm run tauri dev           # run the desktop app (local transcription on CPU; add `-- --features vulkan` for GPU)
cargo test                  # Rust tests, both workspace crates
npm test                    # UI tests (node --test on tests/ui/*.test.ts, so Node must run TypeScript directly)
npm run check               # svelte-check / TypeScript
scripts/check-android.sh    # does it still cross-compile for the phone? (needs the NDK)
```

Single tests:

```sh
cargo test -p tiro-core --test chunker             # one file in crates/core/tests/
cargo test -p tiro-core --test chunker some_name   # tests whose name contains some_name
node --test tests/ui/back.test.ts
```

- `TIRO_LIVE_TESTS=1` also runs the tests that call OpenRouter with the real key file (they cost money).
- The tests that load a real Whisper model are ignored by default: `TIRO_TEST_MODEL=~/.local/share/tiro/models/ggml-large-v3-turbo-q8_0.bin cargo test --release -p tiro-core --features vulkan --test local_transcriber -- --ignored`
- `scripts/build-rpm.sh` **bumps the version** in `Cargo.toml` and `package.json` on every run (`--apk` also builds the Android APK; `scripts/build-apk.sh` builds the APK without bumping). To build an RPM without bumping: `npm run tauri build -- --bundles rpm --features vulkan`.
- The first build downloads ONNX Runtime (`ort`) and compiles whisper.cpp, so it needs network access and takes minutes.

## Architecture

Three layers:

- `crates/core` (`tiro-core`): everything testable without PipeWire, Tauri or the network: chunking, transcription, Transcript assembly, the Meeting store, Search, Ask, Summaries, Spend. Most logic and nearly all tests live here (integration tests in `crates/core/tests/`, with HTTP faked by `wiremock`). New logic belongs here when it can.
- `src-tauri`: the shell. Capture processes, tray, KWin/D-Bus, notifications, background jobs, and the Tauri commands.
- `src`: the Svelte UI. `src/lib/api.ts` is the only boundary with the shell; `tests/ui` covers the plain `.ts` modules, not components.

### Recording pipeline

Read `crates/core/src/pipeline.rs` first. Each Track is a reader of 16 kHz mono s16le → VAD Chunker (Silero) → OGG/Opus file in the Meeting's `chunks/` → `TranscriptionQueue` (retry/backoff) → `TranscriptBuilder` (overlap and echo dedupe) → `transcript.jsonl` plus `PipelineEvent`s to the UI. Stopping a recording means ending the readers (on the desktop, killing `pw-record`); the queue then drains on its own. A Chunk file left on disk marks the Meeting incomplete and is what Retry picks up.

Cloud (OpenRouter) and Local (whisper.cpp) transcription both implement the `Transcriber` trait and return timed words, so nothing downstream knows which ran. Local never falls back to Cloud.

### Storage

The per-Meeting folders are the source of truth and `index.sqlite` is a disposable cache: it is never migrated, only dropped and rebuilt (ADR-0005, which also specifies the file formats, Search Passages, embeddings and the append-only `spend.jsonl`). The exception to "everything is rebuildable" is `spend.jsonl`, which is only ever appended to.

### Platforms

- The supported targets are Linux, Windows and Android. The shell's desktop parts are gated on `cfg(any(target_os = "linux", windows))` and the phone's on `cfg(target_os = "android")`. Where Linux and Windows differ, one module name maps to two files, `src-tauri/src/x.rs` and `src-tauri/src/win/x.rs` (`capture`, `grabber`, `signals`, `single_instance`), which must keep the same interface. `tiro-core` gates its desktop-only modules on `not(android)`, and its Unix file modes (`keyfile.rs`) on `unix`.
- What differs per platform is passed into the core at startup as `tiro_core::platform::Platform` (data folder, config folder, `SecretStore`).
- The phone's native half is Kotlin in `src-tauri/gen/android/app/src/main/java/app/tiro/`. Despite the `gen/` path it is hand-maintained and checked in. `src-tauri/src/android.rs` calls it.
- The UI switches to the phone layout below 480 px wide and always on Android.

### Shell ↔ UI contract

Types, command names and event names are kept in step by hand: structs in Rust, mirrored in `src/lib/api.ts`, with "Matches …" comments pointing each way. A new command goes in `src-tauri/src/commands.rs`, in `generate_handler!` in `src-tauri/src/lib.rs` (with its `cfg` if platform-specific), and in `api.ts`. The CSP in `tauri.conf.json` limits what the webview can load.

### Vendored crates

`vendor/` holds patched copies of `tray-icon`, `libappindicator` and `whisper-rs-sys`, wired up by `[patch.crates-io]`. Read each `PATCHED.md` before upgrading them.

## Agent skills

### Issue tracker

Issues are tracked as local markdown files under `.scratch/<feature>/` (gitignored, so absent from a fresh clone). "ticket NN" in comments and commit messages refers to these. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five-label vocabulary (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`) plus a local `on-hold` for parked tickets. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: one `GLOSSARY.md` + `docs/adr/` at the repo root. Use the glossary's terms in names, tests and UI text. See `docs/agents/domain.md`.
