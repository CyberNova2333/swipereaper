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

“Swipe” means removing the app's Recents card. Home, switching apps, and opening Recents do not trigger a stop. The action is a package-level force-stop for the explicit Android user, using the same system API level as Settings → Force stop. Detection requires an identifiable removal reason; reasonless legacy events, internal task cleanup, and unverified ROM variants are skipped. See the [event guide](repo-docs/modules/event-stream-and-guard.md) for compatibility and device-validation limits.

---

## Browser Interaction Demo

The public demo shares the native WebUI app-list, policy, and activity pages. Original fictional device data lets you search, apply drafts, pause sample state, view logs, and reset. Changes stay in page memory and disappear on reload. It does not connect to Android, execute root commands, or access real devices, files, or the clipboard. Native module installation and behavior remain separate.

See the [demo build and publication guide](repo-docs/modules/public-demo.md) and [manual Pages workflow](https://github.com/CyberNova2333/swipereaper/actions/workflows/public-demo.yml). The initial deployment uses the actual default URL returned by GitHub Pages; a custom demo domain is not announced before its DNS and HTTPS are verified. Exact source identity, file digests, and project license texts accompany the static artifact.

## Architecture & Zero-Polling Design

```mermaid
flowchart TD
  Logcat["logcat -b events -v threadtime,uid -T 1 -s tags"] -->|"Blocking read + UID 1000 auth"| TaskMap["TaskMap (512-entry LRU)"]
  TaskMap --> RemoveEv["Identify explicit card-removal request"]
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
   - **Multi-User & Audio Guards**: Schedules stops keyed by `(user_id, package)`, cancels immediately if the user switches back before expiry, re-checks `dumpsys activity activities` and `SKIP_ACTIVE_AUDIO` (including PackageManager UID ownership resolution on Android 10–12 `dumpsys audio` and `media_session` checks with 300ms batch caching during consecutive swipes).
   - Stops always specify the Android user, including user 0. Failed or incomplete protection queries skip the action. Current launcher/IME/hidden-manager protection is reconfirmed before allowing a stop, and cancellation, foreground state, and configuration are checked again after slow queries. UID authentication never falls back to an unverified event format.
3. **Cross-Framework Compatibility & Storage Safety**:
   - Pure POSIX `sh` scripts (`mksh`, BusyBox `ash`, `dash` compatible) with BusyBox auto-detection across Magisk, KernelSU, and APatch.
   - Shared `$STATE/io.lock` coordination, `O_NOFOLLOW` atomic writes, `512KB` log rotation (`swipereaper.log`), and threshold-based compaction of `history.tsv` to the newest 200 entries (the WebUI shows the newest 80).

---

## Project Layout

- `daemon/`: Zero-dependency Rust 2021 native daemon (`swipereaperd`), compiled to stripped static `aarch64-linux-android` ELF.
- `module/`: Module payload (`module.prop`, `skip_mount`, `META-INF/.../update-binary`, `customize.sh`, async bounded `service.sh`, `action.sh`, `uninstall.sh`, `control.sh`, `lib/common.sh`, `defaults/*`, and `webroot/`).
- `public-demo/`: Original sample data and an in-memory adapter for the shared UI; excluded from the native ZIP.
- `tests/`: Rust unit tests (`daemon/src/*.rs`), POSIX shell integration tests (`tests/shell_test.sh`), and Node WebUI tests (`tests/webui.test.mjs`).
- `.github/workflows/`: Modular `checks.yml`, `release.yml`, and `sync-assets-licenses.yml`.
- `build.sh` / `Makefile`: Local NDK cross-compilation and flashable ZIP packaging (`dist/SwipeReaper-v1.2.0.zip`).

---

## WebUI Console

Bundled Material Design 3 + KernelSU Monet WebUI (`module/webroot/`) works across KernelSU, KSU Next, APatch, and MMRL:

- **App List Home**: The home tab contains app and whitelist/blacklist management; policy controls live in the Policy tab. Browse MD3 app cards with icons (`ksu://icon/` + tonal monogram fallback), compact version/UID/status tags, a system-app visibility toggle, search, sorting/reversing, manual package entry, and progressive `+200` pagination.
- **Independent List and Policy Drafts**: App switches, manual additions, and removals stage locally. The six policy fields have a separate draft. Apply and Refresh sit at the bottom of each tab and affect that tab's draft. Apply sends one validated batch and requests hot reload; background reads, conflicts, timeouts, and failed saves retain edits. Applying one draft does not discard the other.
- **Explicit Refresh Scope**: The header refresh updates runtime and app metadata while retaining both drafts. Each tab's Refresh discards its draft only after confirmation and a successful read. List actions use the applied mode and system-app permission; if these change, the old list draft remains available with a request to refresh and choose again. Closing the WebUI discards unapplied drafts. Runtime controls such as Start and Pause remain immediate.

---

## Build & Local Verification

Building requires Rust with the `aarch64-linux-android` target, Android NDK r26+, `zip`, and host `flock`. The full test suite also uses Python 3, ShellCheck, Node.js, Dash, and BusyBox.

```sh
make test    # Rust unit tests + shell integration tests + WebUI tests
make lint    # ShellCheck POSIX sh lint
./build.sh   # Cross-compile static arm64-v8a binary & package dist/SwipeReaper-v1.2.0.zip
```

---

## Device Debugging Checklist (`adb shell`)

1. Inspect card-removal request events and the sender UID across ROMs:
   ```sh
   adb shell su -c "logcat -b events -v threadtime,uid -s wm_finish_activity am_finish_activity wm_destroy_activity wm_task_removed am_remove_task wm_task_created wm_create_task am_create_task wm_create_activity wm_set_resumed_activity"
   ```
   Preserve the complete event sequence and reason. Verified request signals are `remove-task` in `wm_finish_activity` / `am_finish_activity`, and `finish-imm:remove-task` in `wm_destroy_activity`; precise `wm_task_removed` reasons provide a complementary path. Reasonless `am_remove_task`, generic `removeTask`, internal cleanup, and automatic Recents trimming cannot authorize a stop by themselves. Collect separate Home, app-switch, and card-removal samples before proposing support for an unknown ROM format. The event guide links the AOSP source evidence.
2. Verify `dumpsys` initialization and guard probes:
   ```sh
   adb shell su -c "dumpsys activity recents | grep -E 'Recent #|Task\{|realActivity=|mActivityComponent=|userId='"
   adb shell su -c "cmd package resolve-activity --brief -c android.intent.category.HOME -a android.intent.action.MAIN"
   adb shell su -c "settings get secure default_input_method; settings get secure enabled_input_methods"
   ```
3. Check daemon memory footprint (`VmRSS`), `state.json`, and log tail:
   ```sh
   adb shell su -c "cat /data/adb/swipereaper/state.json && tail -n 40 /data/adb/swipereaper/swipereaper.log"
   ```
4. On a device, use an eligible third-party test app with no active audio. Home, app switching, and opening Recents while retaining its card must not schedule a stop. Remove the card, wait for the debounce, and before relaunching the target app check `stopped=true` for the correct user in `dumpsys package`, plus the Force stop button in App info. Host tests and a successful command return do not establish this device result.

---

`RELEASE_VERSION` overrides the default in `module/module.prop` and accepts an optional `v` prefix plus full SemVer. Packaging uses one resolved version for the ZIP name, staged `module.prop`, daemon and toolchain record; source templates, `Cargo.toml` and `Cargo.lock` remain unchanged. Direct Cargo development builds fall back to the Cargo package version.

Use `RELEASE_VERSION=v1.2.3 ./build.sh` for a stable override. `RELEASE_VERSION_CODE` accepts canonical decimal values from 0 to 2147483647. An unchanged version preserves the template code; other stable versions use `major * 10000 + minor * 100 + patch` when minor/patch are below 100 and the result fits. A prerelease override or a version outside these ranges requires an explicit code, for example `RELEASE_VERSION=1.2.4-rc.1+build.7 RELEASE_VERSION_CODE=1204001 ./build.sh`. Continue using increasing explicit codes after adopting a custom numbering series. The Release workflow exposes the same `tag` and `version_code` inputs; prerelease tag pushes require matching version/code in the source template, or a manual dispatch with an explicit code. CI verifies packaged metadata and uploads only the exact ZIP and checksum file for that release.

Packaging checks zero warnings and a static ARM64 ELF, and includes the asset register plus notices from the exact Android and Rust toolchains. Missing required notice files fail the build. WebUI writes use explicit list membership and pause targets so a late successful operation is safe to retry.

Within one checkout, `build.sh` holds a fixed `.build.lock` through compilation and packaging; the descriptor lock is released on process exit, and the lock file must not be deleted. Release builds use `daemon/target/module-build/`, separate from ordinary Cargo development output. A ZIP is compressed in a private directory under `dist/` and atomically replaces the final path only on success. Compiler/compressor failure or normal signal interruption leaves the previous complete package available. `python3 tests/build_pipeline_test.py` checks these paths with an isolated toolchain and does not require the NDK.

## License

- First-party code, daemon, shell scripts, WebUI (except vendored dependencies), tests, and documentation are licensed under **GNU Affero General Public License v3.0 (`AGPL-3.0-only`)** — see [LICENSE](LICENSE).
- **Additional Terms & Manifest**: Subject to [`LICENSE-ADDITIONAL_TERMS-zh-CN.md`](LICENSE-ADDITIONAL_TERMS-zh-CN.md) (v1.6.7-r4, authoritative Chinese text; English reference translation in [`LICENSE-ADDITIONAL_TERMS-en.md`](LICENSE-ADDITIONAL_TERMS-en.md)), engineering guide in [`IMPLEMENTATION-GUIDE.zh-en.md`](IMPLEMENTATION-GUIDE.zh-en.md), and contributor/third-party/asset inventory in [`ASSETS_LICENSES.md`](ASSETS_LICENSES.md).
- **Third-Party Vendored Files**: `module/webroot/vendor/kernelsu.mjs` (`kernelsu@3.3.0`) remains unmodified under [Apache-2.0](module/webroot/vendor/LICENSE-kernelsu.txt) (see [NOTICE.txt](module/webroot/vendor/NOTICE.txt)).
