#!/usr/bin/env sh
# Shell integration tests for SwipeReaper module scripts in an isolated temp environment.
# Child-shell snippets intentionally retain their own positional expansions.
# shellcheck disable=SC2016
set -eu

case "$0" in
    */*) _sr_self_dir=${0%/*} ;;
    *) _sr_self_dir=. ;;
esac
ROOT_DIR=$(CDPATH='' cd -- "$_sr_self_dir/.." && pwd)
TMP_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/swipereaper-shell-test.XXXXXX")
trap 'rm -rf "$TMP_ROOT"' EXIT INT TERM

# Run every module entrypoint under the interpreter used to invoke this suite.
# An outer BusyBox/dash invocation must not silently delegate coverage back to sh.
SR_TEST_SHELL=$(readlink "/proc/$$/exe")
case "$SR_TEST_SHELL" in
    */busybox) SR_TEST_SHELL_KIND=busybox ;;
    */bash) SR_TEST_SHELL_KIND=posix ;;
    *) SR_TEST_SHELL_KIND=plain ;;
esac
sr_test_shell() {
    if [ "$SR_TEST_SHELL_KIND" = busybox ]; then
        "$SR_TEST_SHELL" sh "$@"
    elif [ "$SR_TEST_SHELL_KIND" = posix ]; then
        "$SR_TEST_SHELL" --posix "$@"
    else
        "$SR_TEST_SHELL" "$@"
    fi
}
printf 'Module test interpreter: %s (%s)\n' "$SR_TEST_SHELL" "$SR_TEST_SHELL_KIND"

STATE_DIR="$TMP_ROOT/state"
MOD_DIR="$TMP_ROOT/mod"
MOCK_BIN="$TMP_ROOT/mockbin"
mkdir -p "$STATE_DIR" "$MOD_DIR/bin" "$MOD_DIR/lib" "$MOD_DIR/defaults" "$MOCK_BIN"

cp "$ROOT_DIR/module/lib/common.sh" "$MOD_DIR/lib/common.sh"
cp "$ROOT_DIR/module/control.sh" "$MOD_DIR/control.sh"
cp "$ROOT_DIR/module/action.sh" "$MOD_DIR/action.sh"
cp "$ROOT_DIR/module/service.sh" "$MOD_DIR/service.sh"
cp "$ROOT_DIR/module/uninstall.sh" "$MOD_DIR/uninstall.sh"
cp "$ROOT_DIR/module/customize.sh" "$MOD_DIR/customize.sh"
cp "$ROOT_DIR/module/defaults/"* "$MOD_DIR/defaults/"
chmod +x "$MOD_DIR/control.sh" "$MOD_DIR/action.sh" "$MOD_DIR/service.sh" "$MOD_DIR/uninstall.sh" "$MOD_DIR/customize.sh"

# Create a tiny mock swipereaperd process wrapper
cat > "$MOD_DIR/bin/swipereaperd" <<'EOF'
#!/usr/bin/env sh
STATE_ARG="/data/adb/swipereaper"
while [ "$#" -gt 0 ]; do
    case "$1" in
        --config-dir) STATE_ARG=$2; shift 2 ;;
        *) shift ;;
    esac
done
printf '%s\n' "$$" > "$STATE_ARG/swipereaper.pid"
trap ':' HUP USR1
trap 'rm -f "$STATE_ARG/swipereaper.pid"; exit 0' TERM INT
while :; do sleep 1; done
EOF
chmod +x "$MOD_DIR/bin/swipereaperd"

# Mock pm command (supports normal list + 450-package scale list)
cat > "$MOCK_BIN/pm" <<'EOF'
#!/usr/bin/env sh
if [ "${MOCK_PM_SCALE:-0}" = "1" ]; then
    if [ "${1:-}" = "list" ] && [ "${2:-}" = "packages" ] && [ "${3:-}" = "-3" ]; then
        i=1
        while [ "$i" -le 150 ]; do
            printf 'package:com.thirdparty.app%s\n' "$i"
            i=$((i + 1))
        done
    elif [ "${1:-}" = "list" ] && [ "${2:-}" = "packages" ]; then
        printf 'package:android\npackage:com.android.systemui\n'
        i=1
        while [ "$i" -le 450 ]; do
            if [ "$i" -le 150 ]; then
                printf 'package:com.thirdparty.app%s\n' "$i"
            else
                printf 'package:com.vendor.sys%s\n' "$i"
            fi
            i=$((i + 1))
        done
    fi
    exit 0
fi
if [ "${1:-}" = "list" ] && [ "${2:-}" = "packages" ] && [ "${3:-}" = "-3" ]; then
    printf 'package:com.tencent.mm\npackage:com.example.game\npackage:com.hidden.magisk\n'
elif [ "${1:-}" = "list" ] && [ "${2:-}" = "packages" ]; then
    printf 'package:android\npackage:com.android.systemui\npackage:com.tencent.mm\npackage:com.example.game\n'
    printf 'package:com.hidden.magisk\npackage:io.github.a13e300.ksuwebui\n'
    printf 'package:com.android.providers.bad/pkg\npackage:com.bad*glob\npackage:singleword\n'
fi
EOF
chmod +x "$MOCK_BIN/pm"

# Mock magisk command for hidden manager discovery
cat > "$MOCK_BIN/magisk" <<'EOF'
#!/usr/bin/env sh
[ "${MOCK_MAGISK_FAIL:-0}" = 0 ] || exit 1
if [ "${1:-}" = "--sqlite" ]; then
    printf 'value=com.hidden.magisk\n'
fi
EOF
chmod +x "$MOCK_BIN/magisk"

# Mock getprop command for service.sh tests
cat > "$MOCK_BIN/getprop" <<'EOF'
#!/usr/bin/env sh
printf '%s\n' "${MOCK_BOOT_VAL:-1}"
EOF
chmod +x "$MOCK_BIN/getprop"

export SWIPEREAPER_STATE="$STATE_DIR"
export SWIPEREAPER_MODDIR="$MOD_DIR"
export SWIPEREAPER_BIN="$MOD_DIR/bin/swipereaperd"
export SWIPEREAPER_PM_CMD="$MOCK_BIN/pm"
export SWIPEREAPER_MAGISK_CMD="$MOCK_BIN/magisk"
export SWIPEREAPER_GETPROP_CMD="$MOCK_BIN/getprop"
export SWIPEREAPER_ALLOW_NONROOT=1
export SWIPEREAPER_SKIP_PROC_CHECK=1

assert_contains() {
    case "$1" in
        *"$2"*) : ;;
        *)
            printf 'ASSERTION FAILED: expected "%s" in:\n%s\n' "$2" "$1" >&2
            exit 1
            ;;
    esac
}

echo "==> 1. Test customize.sh initializes config without overwriting and rejects symlinks"
MODPATH="$MOD_DIR" ARCH="arm64" sr_test_shell "$MOD_DIR/customize.sh" >/dev/null
test -f "$STATE_DIR/config.conf"
test -f "$STATE_DIR/whitelist.txt"
test -f "$STATE_DIR/blacklist.txt"
printf 'com.keep.existing\n' > "$STATE_DIR/whitelist.txt"
MODPATH="$MOD_DIR" ARCH="arm64" sr_test_shell "$MOD_DIR/customize.sh" >/dev/null
grep -Fxq 'com.keep.existing' "$STATE_DIR/whitelist.txt"

ln -s "$TMP_ROOT" "$TMP_ROOT/symstate"
if SWIPEREAPER_STATE="$TMP_ROOT/symstate" MODPATH="$MOD_DIR" ARCH="arm64" sr_test_shell "$MOD_DIR/customize.sh" >/dev/null 2>&1; then
    echo "Expected customize.sh to reject symlink STATE" >&2
    exit 1
fi
rm -f "$TMP_ROOT/symstate"

# Filling missing defaults must not overwrite a concurrently saved policy.
cat > "$TMP_ROOT/init-runner" <<'EOF'
. "$SWIPEREAPER_MODDIR/lib/common.sh"
sr_atomic_copy_file() {
    if [ "${2##*/}" = config.conf ]; then
        : > "$STATE/initializing"
        sleep 0.3
    fi
    cp "$1" "$2"
}
sr_ensure_state_dir
EOF
SWIPEREAPER_STATE="$TMP_ROOT/init-state" sr_test_shell "$TMP_ROOT/init-runner" &
INIT_PID=$!
_init_wait=0
while [ ! -f "$TMP_ROOT/init-state/initializing" ]; do
    _init_wait=$((_init_wait + 1))
    [ "$_init_wait" -lt 50 ] || exit 1
    sleep 0.02
done
SWIPEREAPER_STATE="$TMP_ROOT/init-state" sr_test_shell "$MOD_DIR/control.sh" set-config MODE blacklist >/dev/null
wait "$INIT_PID"
grep -Fxq 'MODE=blacklist' "$TMP_ROOT/init-state/config.conf"

echo "==> 2. Test update-binary calls install_module and enforces MAGISK_VER_CODE"
MOCK_MAGISK_DIR="$TMP_ROOT/magisk_mock"
mkdir -p "$MOCK_MAGISK_DIR"
cat > "$MOCK_MAGISK_DIR/util_functions.sh" <<EOF
MAGISK_VER_CODE=\${MOCK_MAGISK_VER:-27000}
install_module() {
    printf 'installed\n' > "$TMP_ROOT/update_binary_installed"
}
EOF
sed "s|/data/adb/magisk/util_functions.sh|$MOCK_MAGISK_DIR/util_functions.sh|g" \
    "$ROOT_DIR/module/META-INF/com/google/android/update-binary" > "$TMP_ROOT/test_update_binary"
chmod +x "$TMP_ROOT/test_update_binary"
MOCK_MAGISK_VER=27000 sr_test_shell "$TMP_ROOT/test_update_binary" 3 1 "$TMP_ROOT/fake.zip" >/dev/null
test -f "$TMP_ROOT/update_binary_installed"
rm -f "$TMP_ROOT/update_binary_installed"
if MOCK_MAGISK_VER=19000 sr_test_shell "$TMP_ROOT/test_update_binary" 3 1 "$TMP_ROOT/fake.zip" >/dev/null 2>&1; then
    echo "Expected update-binary to fail for old MAGISK_VER_CODE" >&2
    exit 1
fi
test ! -f "$TMP_ROOT/update_binary_installed"

echo "==> 3. Test MODDIR resolution when \$0 has no /"
NO_SLASH_OUT=$(cd "$MOD_DIR" && unset SWIPEREAPER_MODDIR && sr_test_shell control.sh status)
printf '%s' "$NO_SLASH_OUT" | node -e "const fs=require('fs'); const d=JSON.parse(fs.readFileSync(0,'utf8')); if(!d.ok) process.exit(1);"

echo "==> 4. Test control.sh status, JSON control chars, state unescaping, and TSV tabs"
cat > "$STATE_DIR/state.json" <<'EOF'
{
  "running": false,
  "pid": 0,
  "version": "v1.0.0",
  "paused": false,
  "mode": "whitelist",
  "startedAt": 1700000000,
  "stopCount": 5,
  "skippedCount": 2,
  "taskCount": 1,
  "activeFg": "com.tencent.mm",
  "lastEventAt": 1700000010,
  "lastStoppedPkg": "com.example.game",
  "lastError": "decoy \"stopCount\": 999 \\ bad\"quote",
  "protectedLauncher": "com.android.launcher3",
  "protectedImes": ["com.google.android.inputmethod.latin"]
}
EOF
printf '1700000001\t2026-12-02 18:00:00\tcom.example.game\t\tstopped\tok\n' > "$STATE_DIR/history.tsv"
printf '1700000002\t2026-12-02 18:00:01\tcom.example.two\tremoveTask\tskipped\tno_newline' >> "$STATE_DIR/history.tsv"
printf '[2026-12-02] \033[31mwarn\033[0m & "quoted" \\ slash\b\f\n' > "$STATE_DIR/swipereaper.log"

STATUS_OUT=$(sr_test_shell "$MOD_DIR/control.sh" status)
printf '%s' "$STATUS_OUT" | node -e '
const fs = require("fs");
const d = JSON.parse(fs.readFileSync(0, "utf8"));
if (!d.ok || d.daemon.stopCount !== 5) process.exit(1);
if (d.daemon.lastError !== "decoy \"stopCount\": 999 \\ bad\"quote") process.exit(2);
if (d.history.length !== 2) process.exit(3);
if (d.history[0].reason !== "" || d.history[0].outcome !== "stopped") process.exit(4);
if (d.history[1].pkg !== "com.example.two" || d.history[1].detail !== "no_newline") process.exit(5);
if (!d.logs[0].includes("& \"quoted\" \\ slash")) process.exit(6);
'

echo "==> 5. Test control.sh apps protection, wildcard safety, and 450-package scale"
APPS_OUT=$(sr_test_shell "$MOD_DIR/control.sh" apps)
printf '%s' "$APPS_OUT" | node -e '
const fs = require("fs");
const d = JSON.parse(fs.readFileSync(0, "utf8"));
const byPkg = new Map(d.apps.map(a => [a.pkg, a]));
if (!d.ok || !byPkg.get("com.tencent.mm")?.thirdParty) process.exit(1);
if (!byPkg.get("android")?.coreProtected) process.exit(2);
if (!byPkg.get("com.hidden.magisk")?.coreProtected) process.exit(3);
if (!byPkg.get("io.github.a13e300.ksuwebui")?.coreProtected) process.exit(4);
if (byPkg.has("com.android.providers.bad/pkg") || byPkg.has("com.bad*glob") || byPkg.has("singleword")) process.exit(5);
'

SCALE_OUT=$(MOCK_PM_SCALE=1 sr_test_shell "$MOD_DIR/control.sh" apps)
printf '%s' "$SCALE_OUT" | node -e '
const fs = require("fs");
const d = JSON.parse(fs.readFileSync(0, "utf8"));
if (!d.ok || d.apps.length < 450) process.exit(1);
'

# External query failures must settle the bridge and preserve protection policy.
if SWIPEREAPER_PM_CMD=/bin/false sr_test_shell "$MOD_DIR/control.sh" apps >/dev/null; then
    echo "Expected failed package query to return a bridge error" >&2
    exit 1
fi
if MOCK_MAGISK_FAIL=1 sr_test_shell "$MOD_DIR/control.sh" list-add blacklist com.example.query >/dev/null; then
    echo "Expected unknown manager protection to block list additions" >&2
    exit 1
fi
printf 'com.example.query\n' >> "$STATE_DIR/blacklist.txt"
MOCK_MAGISK_FAIL=1 sr_test_shell "$MOD_DIR/control.sh" list-remove blacklist com.example.query >/dev/null
# A genuinely stalled probe must be terminated, not just hidden by a JS timer.
sr_test_shell -c '
    . "$1/lib/common.sh"
    if sr_run_query 1 /bin/sleep 30; then exit 1; fi
' _ "$MOD_DIR"

echo "==> 6. Test config updates, indented-comment preservation, normalization, and reset-config"
printf '  # MODE=whitelist\n  MY_MODE=keep\nMODE = BLACKLIST\nDELAY_MS = 50\nSKIP_ACTIVE_AUDIO = Yes\nLOG_LEVEL = warning\n' > "$STATE_DIR/config.conf"
NORM_STATUS=$(sr_test_shell "$MOD_DIR/control.sh" status)
printf '%s' "$NORM_STATUS" | node -e '
const fs = require("fs");
const d = JSON.parse(fs.readFileSync(0, "utf8"));
if (d.config.mode !== "blacklist" || d.config.delayMs !== 100 || d.config.skipActiveAudio !== true || d.config.logLevel !== "warn") process.exit(1);
'

sr_test_shell "$MOD_DIR/control.sh" set-config MODE whitelist >/dev/null
grep -Fxq '  # MODE=whitelist' "$STATE_DIR/config.conf"
grep -Fxq '  MY_MODE=keep' "$STATE_DIR/config.conf"
grep -Fxq 'MODE=whitelist' "$STATE_DIR/config.conf"

if sr_test_shell "$MOD_DIR/control.sh" set-config DELAY_MS 10 >/dev/null 2>&1; then
    echo "Expected out-of-range DELAY_MS to fail" >&2
    exit 1
fi
if sr_test_shell "$MOD_DIR/control.sh" list-add whitelist "bad;id" >/dev/null 2>&1; then
    echo "Expected invalid package injection to fail" >&2
    exit 1
fi

# A malformed later duplicate must not change the daemon's last valid value.
printf 'MODE=blacklist\nMODE=invalid\nDELAY_MS=00800\nDELAY_MS=invalid\nSKIP_ACTIVE_AUDIO=false\nSKIP_ACTIVE_AUDIO=invalid\n' > "$STATE_DIR/config.conf"
NORM_STATUS=$(sr_test_shell "$MOD_DIR/control.sh" status)
printf '%s' "$NORM_STATUS" | node -e '
const fs = require("fs");
const d = JSON.parse(fs.readFileSync(0, "utf8"));
if (d.config.mode !== "blacklist" || d.config.delayMs !== 800 || d.config.skipActiveAudio !== false) process.exit(1);
'
printf 'ALLOW_SYSTEM_APPS=" true "\nSKIP_ACTIVE_AUDIO=" false "\nPURGE_ON_UNINSTALL=" yes "\n' > "$STATE_DIR/config.conf"
QUOTED_STATUS=$(sr_test_shell "$MOD_DIR/control.sh" status)
printf '%s' "$QUOTED_STATUS" | node -e '
const fs = require("fs");
const d = JSON.parse(fs.readFileSync(0, "utf8"));
if (!d.config.allowSystemApps || d.config.skipActiveAudio || !d.config.purgeOnUninstall) process.exit(1);
'
for invalid_delay in 00800 9999999999999999999999999999999999999999; do
    if sr_test_shell "$MOD_DIR/control.sh" set-config DELAY_MS "$invalid_delay" >/dev/null 2>&1; then
        echo "Expected non-canonical or overflowing DELAY_MS to fail" >&2
        exit 1
    fi
done

sr_test_shell "$MOD_DIR/control.sh" reset-config >/dev/null
grep -Fxq 'MODE=whitelist' "$STATE_DIR/config.conf"
grep -Fxq 'DELAY_MS=800' "$STATE_DIR/config.conf"

echo "==> 7. Test list-toggle/add/remove and core/dynamic protection guards"
printf 'com.keep.first' > "$STATE_DIR/whitelist.txt"
sr_test_shell "$MOD_DIR/control.sh" list-add whitelist com.keep.second >/dev/null
grep -Fxq 'com.keep.first' "$STATE_DIR/whitelist.txt"
grep -Fxq 'com.keep.second' "$STATE_DIR/whitelist.txt"

sr_test_shell "$MOD_DIR/control.sh" list-add blacklist com.example.game >/dev/null
grep -Fxq 'com.example.game' "$STATE_DIR/blacklist.txt"
sr_test_shell "$MOD_DIR/control.sh" list-toggle blacklist com.example.game >/dev/null
if grep -Fxq 'com.example.game' "$STATE_DIR/blacklist.txt"; then
    echo "Expected list-toggle to remove com.example.game" >&2
    exit 1
fi

for prot_pkg in com.android.systemui com.hidden.magisk com.android.launcher3 com.google.android.inputmethod.latin; do
    if sr_test_shell "$MOD_DIR/control.sh" list-add blacklist "$prot_pkg" >/dev/null 2>&1; then
        echo "Expected list-add to reject protected pkg $prot_pkg" >&2
        exit 1
    fi
    if sr_test_shell "$MOD_DIR/control.sh" list-toggle whitelist "$prot_pkg" >/dev/null 2>&1; then
        echo "Expected list-toggle add to reject protected pkg $prot_pkg" >&2
        exit 1
    fi
done
# Pre-seeded protected package can still be removed via list-toggle / list-remove
printf 'com.android.launcher3\n' >> "$STATE_DIR/whitelist.txt"
sr_test_shell "$MOD_DIR/control.sh" list-toggle whitelist com.android.launcher3 >/dev/null
if grep -Fxq 'com.android.launcher3' "$STATE_DIR/whitelist.txt"; then
    echo "Expected list-toggle remove to clean up pre-seeded protected pkg" >&2
    exit 1
fi

echo "==> 8. Test toggle-pause guard, start-daemon paused clearing, action.sh, and clear-logs"
printf '1\n' > "$STATE_DIR/paused"
if sr_test_shell "$MOD_DIR/control.sh" toggle-pause >/dev/null 2>&1; then
    echo "Expected toggle-pause to fail when daemon is stopped" >&2
    exit 1
fi
sr_test_shell "$MOD_DIR/control.sh" start-daemon >/dev/null
test -f "$STATE_DIR/swipereaper.pid"
test ! -f "$STATE_DIR/paused"

ACT1=$(sr_test_shell "$MOD_DIR/action.sh")
assert_contains "$ACT1" "已暂停划卡自动强停"
test -f "$STATE_DIR/paused"
ACT2=$(sr_test_shell "$MOD_DIR/action.sh")
assert_contains "$ACT2" "已恢复监听"
test ! -f "$STATE_DIR/paused"

# Desired pause state is idempotent when a caller retries a timed-out request.
sr_test_shell "$MOD_DIR/control.sh" set-paused true >/dev/null
sr_test_shell "$MOD_DIR/control.sh" set-paused true >/dev/null
test -f "$STATE_DIR/paused"
sr_test_shell "$MOD_DIR/control.sh" set-paused false >/dev/null
sr_test_shell "$MOD_DIR/control.sh" set-paused false >/dev/null
test ! -f "$STATE_DIR/paused"
if sr_test_shell "$MOD_DIR/control.sh" set-paused yes >/dev/null 2>&1; then
    echo "Expected non-boolean set-paused to fail" >&2
    exit 1
fi
if SWIPEREAPER_DISABLE_FLOCK=1 sr_test_shell "$MOD_DIR/control.sh" clear-logs >/dev/null 2>&1; then
    echo "Expected clear-logs to refuse operation without a shared flock" >&2
    exit 1
fi
test -s "$STATE_DIR/history.tsv"

sr_test_shell "$MOD_DIR/control.sh" clear-logs >/dev/null
test ! -s "$STATE_DIR/swipereaper.log"
test ! -s "$STATE_DIR/history.tsv"

echo "==> 9. Test mkdir locking, stale owner recovery, and unpublished-owner exclusion"
mkdir -p "$STATE_DIR/.ctl.lock"
printf '99999999\n' > "$STATE_DIR/.ctl.lock/pid"
SWIPEREAPER_DISABLE_FLOCK=1 sr_test_shell "$MOD_DIR/control.sh" set-config DELAY_MS 900 >/dev/null
grep -Fxq 'DELAY_MS=900' "$STATE_DIR/config.conf"
test ! -d "$STATE_DIR/.ctl.lock"

# Unknown owners must remain busy, even if initialization or recovery is slow.
mkdir "$STATE_DIR/.ctl.lock"
SWIPEREAPER_DISABLE_FLOCK=1 sr_test_shell -c '
    . "$1/lib/common.sh"
    sr_sleep_tick() { return 0; }
    if sr_lock_acquire; then exit 1; fi
    [ -d "$STATE/.ctl.lock" ]
' _ "$MOD_DIR"
rmdir "$STATE_DIR/.ctl.lock"
mkdir "$STATE_DIR/.ctl.lock" "$STATE_DIR/.ctl.lock.reap"
printf '99999999\n' > "$STATE_DIR/.ctl.lock/pid"
SWIPEREAPER_DISABLE_FLOCK=1 sr_test_shell -c '
    . "$1/lib/common.sh"
    sr_sleep_tick() { return 0; }
    if sr_lock_acquire; then exit 1; fi
    [ -d "$STATE/.ctl.lock.reap" ]
' _ "$MOD_DIR"
rm -rf "$STATE_DIR/.ctl.lock" "$STATE_DIR/.ctl.lock.reap"

# A POSIX background block must publish its own PID rather than the exited parent.
SWIPEREAPER_DISABLE_FLOCK=1 sr_test_shell -c '
    . "$1/lib/common.sh"
    {
        sr_lock_acquire || exit 1
        read -r actual_pid rest < /proc/self/stat
        read -r owner_pid < "$STATE/.ctl.lock/pid"
        [ "$actual_pid" = "$owner_pid" ] || exit 2
        sr_lock_release
    } &
    wait
' _ "$MOD_DIR"

# Deterministic contention while one valid owner is delayed before publishing PID.
cat > "$TMP_ROOT/lock-runner" <<'EOF'
. "$SWIPEREAPER_MODDIR/lib/common.sh"
sr_sleep_tick() { sleep 0.02; return 0; }
_sr_write_lock_pid() {
    if [ "$SR_LOCK_TEST_ROLE" = slow ]; then
        : > "$STATE/slow-initializing"
        sleep 0.3
    fi
    read -r actual_pid rest < /proc/self/stat
    printf '%s\n' "$actual_pid" > "$1/pid"
}
if ! sr_lock_acquire; then exit 0; fi
if mkdir "$STATE/critical" 2>/dev/null; then
    sleep 0.3
    rmdir "$STATE/critical"
else
    : > "$STATE/overlap"
fi
sr_lock_release
EOF
SWIPEREAPER_DISABLE_FLOCK=1 SR_LOCK_TEST_ROLE=slow sr_test_shell "$TMP_ROOT/lock-runner" &
SLOW_LOCK_PID=$!
_lock_wait=0
while [ ! -f "$STATE_DIR/slow-initializing" ]; do
    _lock_wait=$((_lock_wait + 1))
    [ "$_lock_wait" -lt 50 ] || exit 1
    sleep 0.02
done
SWIPEREAPER_DISABLE_FLOCK=1 SR_LOCK_TEST_ROLE=fast sr_test_shell "$TMP_ROOT/lock-runner" &
FAST_LOCK_PID=$!
wait "$SLOW_LOCK_PID"
wait "$FAST_LOCK_PID"
test ! -f "$STATE_DIR/overlap"
test ! -d "$STATE_DIR/.ctl.lock"

# An executable named flock may not implement file-descriptor locking.
cat > "$MOCK_BIN/flock" <<'EOF'
#!/usr/bin/env sh
exit "${MOCK_FLOCK_EXIT:-2}"
EOF
chmod +x "$MOCK_BIN/flock"
for MOCK_FLOCK_EXIT in 0 2; do
MOCK_FLOCK_EXIT="$MOCK_FLOCK_EXIT" PATH="$MOCK_BIN:$PATH" sr_test_shell -c '
    . "$1/lib/common.sh"
    SR_BB=""
    SR_BB_APPLETS=""
    if _sr_has_flock; then exit 1; fi
    sr_lock_acquire || exit 2
    [ "$_SR_LOCK_MODE" = mkdir ] || exit 3
    sr_lock_release
' _ "$MOD_DIR"
done
rm -f "$MOCK_BIN/flock"

echo "==> 10. Test service.sh disable guard, bounded timeout, and boot start"
sr_test_shell "$MOD_DIR/uninstall.sh"
touch "$MOD_DIR/disable"
SWIPEREAPER_BOOT_DELAY=0 SWIPEREAPER_BOOT_WAIT_MAX=1 sr_test_shell "$MOD_DIR/service.sh"
sleep 1
test ! -f "$STATE_DIR/swipereaper.pid"
rm -f "$MOD_DIR/disable"

MOCK_BOOT_VAL=0 SWIPEREAPER_BOOT_DELAY=0 SWIPEREAPER_BOOT_WAIT_MAX=1 sr_test_shell "$MOD_DIR/service.sh"
sleep 3
test ! -f "$STATE_DIR/swipereaper.pid"

MOCK_BOOT_VAL=1 SWIPEREAPER_BOOT_DELAY=0 SWIPEREAPER_BOOT_WAIT_MAX=2 sr_test_shell "$MOD_DIR/service.sh"
_w=0
while [ "$_w" -lt 20 ] && [ ! -f "$STATE_DIR/swipereaper.pid" ]; do
    sleep 0.1
    _w=$((_w + 1))
done
test -f "$STATE_DIR/swipereaper.pid"

echo "==> 11. Test uninstall.sh preserves user config, ignores non-daemon PID, and honors mixed-case purge"
sr_test_shell "$MOD_DIR/uninstall.sh"
test ! -f "$STATE_DIR/swipereaper.pid"
test -f "$STATE_DIR/config.conf"

printf '%s\n' "$$" > "$STATE_DIR/swipereaper.pid"
SWIPEREAPER_SKIP_PROC_CHECK=0 sr_test_shell "$MOD_DIR/uninstall.sh"
test ! -f "$STATE_DIR/swipereaper.pid"

# A marker in an unrelated executable's name cannot establish daemon identity.
cp /bin/sleep "$TMP_ROOT/not-swipereaperd"
"$TMP_ROOT/not-swipereaperd" 20 &
UNRELATED_PID=$!
if SWIPEREAPER_SKIP_PROC_CHECK=0 sr_test_shell -c '. "$1/lib/common.sh"; sr_pid_is_daemon "$2"' _ "$MOD_DIR" "$UNRELATED_PID"; then
    kill "$UNRELATED_PID" 2>/dev/null || true
    wait "$UNRELATED_PID" 2>/dev/null || true
    echo "Expected unrelated executable to be rejected" >&2
    exit 1
fi
kill "$UNRELATED_PID" 2>/dev/null || true
wait "$UNRELATED_PID" 2>/dev/null || true

# Upgrade may unlink the running binary; the exact old executable still belongs to us.
cp /bin/sleep "$TMP_ROOT/upgrade-daemon"
"$TMP_ROOT/upgrade-daemon" 20 &
UPGRADE_PID=$!
_upgrade_wait=0
while [ "$(readlink "/proc/$UPGRADE_PID/exe" 2>/dev/null || true)" != "$TMP_ROOT/upgrade-daemon" ]; do
    _upgrade_wait=$((_upgrade_wait + 1))
    if [ "$_upgrade_wait" -ge 20 ]; then
        kill "$UPGRADE_PID" 2>/dev/null || true
        wait "$UPGRADE_PID" 2>/dev/null || true
        echo "Expected upgrade fixture to start" >&2
        exit 1
    fi
    sleep 0.05
done
rm -f "$TMP_ROOT/upgrade-daemon"
if ! SWIPEREAPER_SKIP_PROC_CHECK=0 SWIPEREAPER_BIN="$TMP_ROOT/upgrade-daemon" sr_test_shell -c '. "$1/lib/common.sh"; sr_pid_is_daemon "$2"' _ "$MOD_DIR" "$UPGRADE_PID"; then
    kill "$UPGRADE_PID" 2>/dev/null || true
    wait "$UPGRADE_PID" 2>/dev/null || true
    echo "Expected exact deleted executable to remain recognized" >&2
    exit 1
fi
kill "$UPGRADE_PID" 2>/dev/null || true
wait "$UPGRADE_PID" 2>/dev/null || true

mkdir "$TMP_ROOT/other-state"
printf '99999999\n' > "$TMP_ROOT/other-state/swipereaper.pid"
ln -s "$TMP_ROOT/other-state" "$TMP_ROOT/uninstall-link"
if SWIPEREAPER_STATE="$TMP_ROOT/uninstall-link" sr_test_shell "$MOD_DIR/uninstall.sh"; then
    echo "Expected uninstall to reject a symlink state directory before cleanup" >&2
    exit 1
fi
test -f "$TMP_ROOT/other-state/swipereaper.pid"

sr_test_shell "$MOD_DIR/control.sh" set-config PURGE_ON_UNINSTALL true >/dev/null
printf 'PURGE_ON_UNINSTALL=Yes\n' > "$STATE_DIR/config.conf"
sr_test_shell "$MOD_DIR/uninstall.sh"
test ! -d "$STATE_DIR"

echo "All shell integration tests passed."
