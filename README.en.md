<h1 align="center">SwipeReaper (<code>swipereaper</code>)</h1>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg" alt="License: AGPL-3.0-only" /></a>
  <a href="#architecture--zero-polling-design"><img src="https://img.shields.io/badge/Daemon-Rust%20arm64--v8a%20Static-DE542C.svg" alt="Rust arm64-v8a Static" /></a>
  <a href="#project-layout"><img src="https://img.shields.io/badge/Root-Magisk%20%C2%B7%20KernelSU%20%C2%B7%20APatch-2E7D32.svg" alt="Magisk / KernelSU / APatch" /></a>
  <a href="#webui-console"><img src="https://img.shields.io/badge/WebUI-MD3%20%2B%20Monet-6750A4.svg" alt="MD3 Monet WebUI" /></a>
</p>

<p align="center">
  <a href="README.md">简体中文</a> | <strong>English</strong> · <a href="repo-docs/README.md">Chinese Guide (repo-docs)</a> · <a href="#device-debugging-checklist-adb-shell">Device Debugging</a> · <a href="#license">License</a>
</p>

A lightweight, zero-polling Android root module (**Magisk / KernelSU / APatch**, `arm64-v8a` statically linked Rust daemon) that automatically runs `am force-stop` when you swipe an app card away from Recents—after configurable debouncing, multi-user foreground re-verification, audio playback checks, and hardcoded system-critical exemptions.

---

## Architecture & Zero-Polling Design

```mermaid
flowchart TD
  Logcat["logcat -b events -v threadtime,uid -T 1 -s tags"] -->|"Blocking read + UID 1000 auth"| TaskMap["TaskMap (512-entry LRU)"]
  TaskMap --> RemoveEv["Detect user wm_task_removed"]
  ConfigDir["/data/adb/swipereaper/{config.conf, whitelist.txt, blacklist.txt, paused}"] -->|"inotify + pipe2 + poll(-1) hot reload"| ConfigStore["ConfigStore"]
  RemoveEv --> Queue["Condvar debounce queue (DELAY_MS)"]
  ConfigStore --> Queue
  Queue --> Guard["Foreground check + Safety guards + Audio check"]
  Guard -->|"Allowed"| Stop["am force-stop"]
  Guard -->|"Resumed / Protected / Playing audio"| Skip["Skip and log to history.tsv"]
```

1. **Blocking Event Stream (Zero Polling)**:
   - Reads `/system/bin/logcat -b events -v threadtime,uid -T 1 -s ...` with source-side tag filtering and `stderr` discarded (`Stdio::null()`); automatically reconnects with exponential backoff (`1s -> 2s -> 4s -> 8s -> 15s -> 30s`) on `logd` restarts and re-seeds `TaskMap` via `dumpsys activity recents`.
   - Watches `/data/adb/swipereaper/` with `inotify_init1` + self-pipe `poll(-1)` for instant zero-CPU hot reload of `config.conf`, `whitelist.txt`, `blacklist.txt`, and `paused`.
   - Uses a `Condvar`-backed delayed execution queue (`DELAY_MS`, default `800ms`) so worker threads sleep with zero CPU until a due swipe event arrives.
2. **Trust Boundaries & Safety Guards**:
   - **System UID Validation**: Verifies sender UID `1000` / `system` from `logcat -v threadtime,uid` on `wm_*` / `am_*` lines and excludes app-emitted `*_on_resume_called`, preventing unprivileged apps from spoofing resumes or triggering unauthorized force-stops.
   - **Hardcoded + Dynamic Protections**: Always skips `android`, `com.android.systemui`, `com.android.phone`, `com.android.settings`, `com.android.providers.*`, `com.google.android.gms`, root/hook managers (Magisk including hidden package discovery via `magisk --sqlite`, KernelSU, KSU WebUI, APatch, MMRL, LSPosed), plus dynamically resolved default Launcher and all enabled IMEs.
   - **Multi-User & Audio Guards**: Schedules stops keyed by `(user_id, package)`, cancels immediately if the user switches back before expiry, re-checks `dumpsys activity activities` and `SKIP_ACTIVE_AUDIO` (including `u/pid` resolution on Android 10–12 `dumpsys audio` and `media_session` checks with 300ms batch caching during "Clear All").
3. **Cross-Framework Compatibility & Storage Safety**:
   - Pure POSIX `sh` scripts (`mksh`, BusyBox `ash`, `dash` compatible) with BusyBox auto-detection across Magisk, KernelSU, and APatch.
   - Shared `$STATE/io.lock` coordination, `O_NOFOLLOW` atomic writes, `512KB` log rotation (`swipereaper.log`), and bounded 200-entry `history.tsv`.

---

## Project Layout

- `daemon/`: Zero-dependency Rust 2021 native daemon (`swipereaperd`), compiled to stripped static `aarch64-linux-android` ELF.
- `module/`: Module payload (`module.prop`, `skip_mount`, `META-INF/.../update-binary`, `customize.sh`, async bounded `service.sh`, `action.sh`, `uninstall.sh`, `control.sh`, `lib/common.sh`, `defaults/*`, and `webroot/`).
- `tests/`: Rust unit tests (`daemon/src/*.rs`), POSIX shell integration tests (`tests/shell_test.sh`), and Node WebUI tests (`tests/webui.test.mjs`).
- `.github/workflows/`: Modular `checks.yml`, `release.yml`, and `sync-assets-licenses.yml`.
- `build.sh` / `Makefile`: Local NDK cross-compilation and flashable ZIP packaging (`dist/SwipeReaper-v1.0.0.zip`).

---

## WebUI Console

Bundled Material Design 3 + KernelSU Monet WebUI (`module/webroot/`) works across KernelSU, KSU Next, APatch, and MMRL:
- **Direct Quick-Config & APP Card Range Picker**: Adjust `MODE` (`whitelist` / `blacklist`), `DELAY_MS`, audio protection, and `ALLOW_SYSTEM_APPS` directly above the app picker (synced with the Policy tab); browse segmented MD3 APP cards with app icons (`ksu://icon/` + tonal monogram fallback), compact version/UID/status tags, default-hidden system apps with one-tap Show/Hide toggle, an overflow menu for sorting/reversing/manual package entry, and progressive `+200` pagination.

---

## Build & Local Verification

```sh
make test    # Rust unit tests + shell integration tests + WebUI tests
make lint    # ShellCheck POSIX sh lint
./build.sh   # Cross-compile static arm64-v8a binary & package dist/SwipeReaper-v1.0.0.zip
```

---

## Device Debugging Checklist (`adb shell`)

1. Inspect `wm_task_removed` / `am_remove_task` format and UID field across ROMs:
   ```sh
   adb shell su -c "logcat -b events -v threadtime,uid -s wm_task_removed am_remove_task wm_task_created wm_create_activity wm_set_resumed_activity"
   ```
2. Verify `dumpsys` initialization and guard probes:
   ```sh
   adb shell su -c "dumpsys activity recents | grep -E 'Recent #|Task\{|realActivity=|userId='"
   adb shell su -c "cmd package resolve-activity --brief -c android.intent.category.HOME -a android.intent.action.MAIN"
   adb shell su -c "settings get secure default_input_method; settings get secure enabled_input_methods"
   ```
3. Check daemon memory footprint (`VmRSS`), `state.json`, and log tail:
   ```sh
   adb shell su -c "cat /data/adb/swipereaper/state.json && tail -n 40 /data/adb/swipereaper/swipereaper.log"
   ```

---

## License

- First-party code, daemon, shell scripts, WebUI (except vendored dependencies), tests, and documentation are licensed under **GNU Affero General Public License v3.0 (`AGPL-3.0-only`)** — see [LICENSE](LICENSE).
- **Additional Terms & Manifest**: Subject to [`LICENSE-ADDITIONAL_TERMS-zh-CN.md`](LICENSE-ADDITIONAL_TERMS-zh-CN.md) (v1.6.7-r4, authoritative Chinese text; English reference translation in [`LICENSE-ADDITIONAL_TERMS-en.md`](LICENSE-ADDITIONAL_TERMS-en.md)), engineering guide in [`IMPLEMENTATION-GUIDE.zh-en.md`](IMPLEMENTATION-GUIDE.zh-en.md), and contributor/third-party/asset inventory in [`ASSETS_LICENSES.md`](ASSETS_LICENSES.md).
- **Third-Party Vendored Files**: `module/webroot/vendor/kernelsu.mjs` (`kernelsu@3.3.0`) remains unmodified under [Apache-2.0](module/webroot/vendor/LICENSE-kernelsu.txt) (see [NOTICE.txt](module/webroot/vendor/NOTICE.txt)).
