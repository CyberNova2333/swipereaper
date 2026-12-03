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
    printf 'package:com.resukisu.resukisu\n'
elif [ "${1:-}" = "list" ] && [ "${2:-}" = "packages" ]; then
    printf 'package:android\npackage:com.android.systemui\npackage:com.tencent.mm\npackage:com.example.game\n'
    printf 'package:com.hidden.magisk\npackage:io.github.a13e300.ksuwebui\n'
    printf 'package:com.resukisu.resukisu\n'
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

echo "==> 0. Test inherited lock descriptors and actual contention"
# Run the real selected interpreter, especially mksh: its persistent exec FDs
# are close-on-exec unless exported on the final external flock invocation.
cat > "$TMP_ROOT/descriptor-lock-runner" <<'EOF'
. "$SWIPEREAPER_MODDIR/lib/common.sh"
if [ "${SR_TEST_FLOCK_PROVIDER:-default}" = toybox ]; then
    SR_BB=""
    SR_BB_APPLETS=""
fi
_sr_has_flock || exit 1
_test_lock="$STATE/descriptor-$1.lock"
case "$1" in
    7) exec 7>>"$_test_lock" ;;
    8) exec 8>>"$_test_lock" ;;
    9) exec 9>>"$_test_lock" ;;
    *) exit 2 ;;
esac
_sr_run_flock -x -n "$1" || exit 3
python3 - "$_test_lock" <<'PY'
import fcntl,sys
with open(sys.argv[1], 'a') as handle:
    try:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        pass
    else:
        raise AssertionError('the parent descriptor must retain the lock after flock exits')
PY
_test_result=$?
[ "$_test_result" = 0 ] || exit "$_test_result"
_sr_run_flock -u "$1" || exit 4
python3 - "$_test_lock" <<'PY'
import fcntl,sys
with open(sys.argv[1], 'a') as handle:
    fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
PY
EOF
for _test_fd in 7 8 9; do
    sr_test_shell "$TMP_ROOT/descriptor-lock-runner" "$_test_fd"
done
if _test_toybox=$(command -v toybox 2>/dev/null); then
    mkdir "$TMP_ROOT/toybox-bin"
    ln -s "$_test_toybox" "$TMP_ROOT/toybox-bin/flock"
    for _test_fd in 7 8 9; do
        PATH="$TMP_ROOT/toybox-bin:$PATH" SR_TEST_FLOCK_PROVIDER=toybox \
            sr_test_shell "$TMP_ROOT/descriptor-lock-runner" "$_test_fd"
    done
fi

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
if (!byPkg.get("com.resukisu.resukisu")?.coreProtected || byPkg.get("com.resukisu.resukisu")?.target) process.exit(6);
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

echo "==> 6b. Test atomic batch configuration, revisions, retries, and concurrent CAS"
node - "$SR_TEST_SHELL" "$SR_TEST_SHELL_KIND" "$MOD_DIR" "$STATE_DIR" <<'JS'
const fs = require('fs');
const path = require('path');
const assert = require('assert/strict');
const { spawn, spawnSync } = require('child_process');
const [shell, kind, mod, state] = process.argv.slice(2);
const prefix = kind === 'busybox' ? ['sh'] : kind === 'posix' ? ['--posix'] : [];
const control = path.join(mod, 'control.sh');
const common = path.join(mod, 'lib/common.sh');
const conf = path.join(state, 'config.conf');
const originalCommon = fs.readFileSync(common, 'utf8');
const traces = {
  locks: path.join(state, 'batch-locks'),
  writes: path.join(state, 'batch-writes'),
  notifications: path.join(state, 'batch-notifications'),
};
const env = { ...process.env, SR_BATCH_FAIL_WRITE: '0', SR_BATCH_FAIL_READ: '0' };
function decode(result) {
  assert.equal(result.error, undefined);
  assert.equal(result.signal, null);
  let data;
  try { data = JSON.parse(result.stdout); }
  catch { assert.fail('Invalid batch response: ' + result.stdout + ' / ' + result.stderr); }
  return { status: result.status, data };
}
function call(args, extraEnv = {}) {
  return decode(spawnSync(shell, [...prefix, control, ...args], {
    env: { ...env, ...extraEnv }, encoding: 'utf8', timeout: 15000,
  }));
}
function readPurgeFlag() {
  const result = spawnSync(shell, [...prefix, '-c',
    '. "$1/lib/common.sh"; sr_read_config_val PURGE_ON_UNINSTALL false', '_', mod], {
    env, encoding: 'utf8', timeout: 15000,
  });
  assert.equal(result.status, 0);
  return result.stdout.trim();
}
function callAsync(args, extraEnv = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(shell, [...prefix, control, ...args], {
      env: { ...env, ...extraEnv }, stdio: ['ignore', 'pipe', 'pipe'],
    });
    let stdout = '', stderr = '';
    child.stdout.on('data', b => { stdout += b; });
    child.stderr.on('data', b => { stderr += b; });
    child.on('error', reject);
    child.on('close', (status, signal) => resolve(decode({ status, signal, stdout, stderr })));
  });
}
function args(base, values) { return ['apply-config', base, ...values.map(String)]; }
function config(values) {
  const [mode, delayMs, skipActiveAudio, allowSystemApps, purgeOnUninstall, logLevel] = values;
  return { mode, delayMs: Number(delayMs), skipActiveAudio: skipActiveAudio === 'true',
    allowSystemApps: allowSystemApps === 'true', purgeOnUninstall: purgeOnUninstall === 'true', logLevel };
}
function revision(values) { return 'v1:' + values.join(':'); }
function snapshot() {
  const stat = fs.statSync(conf, { bigint: true });
  return { text: fs.readFileSync(conf, 'utf8'), ino: stat.ino, mtimeNs: stat.mtimeNs };
}
function resetTraces() { for (const file of Object.values(traces)) fs.writeFileSync(file, ''); }
function count(name) { return fs.readFileSync(traces[name], 'utf8').trim().split('\n').filter(Boolean).length; }
function getStatus() {
  const result = call(['status']);
  assert.equal(result.status, 0);
  assert.equal(result.data.ok, true);
  const c = result.data.config;
  assert.equal(result.data.configRevision, revision([
    c.mode, c.delayMs, c.skipActiveAudio, c.allowSystemApps, c.purgeOnUninstall, c.logLevel,
  ]));
  return result.data;
}
async function race(valuesA, valuesB, extraEnv) {
  const base = getStatus().configRevision;
  resetTraces();
  const results = await Promise.all([
    callAsync(args(base, valuesA), extraEnv),
    callAsync(args(base, valuesB), extraEnv),
  ]);
  const winner = results.findIndex(r => r.status === 0 && r.data.ok && r.data.changed);
  assert.ok(winner >= 0);
  const loser = results[1 - winner];
  assert.equal(loser.status, 1);
  assert.equal(loser.data.code, 'CONFIG_CONFLICT');
  const expected = config(winner === 0 ? valuesA : valuesB);
  assert.deepEqual(getStatus().config, expected);
  assert.deepEqual(loser.data.config, expected);
  assert.equal(count('locks'), 3); // Two writers plus the coherent status snapshot.
  assert.equal(count('writes'), 1);
  assert.equal(count('notifications'), 1);
}
async function main() {
  assert.ok(originalCommon.includes('sr_lock_acquire() {'));
  fs.writeFileSync(common, originalCommon.replace('sr_lock_acquire() {', '_test_original_lock_acquire() {') + [
    '',
    'sr_lock_acquire() {',
    '    printf "lock\\n" >> "$STATE/batch-locks"',
    '    _test_original_lock_acquire',
    '}',
    'sr_signal_daemon() {',
    '    [ "$1" = HUP ] || return 1',
    '    printf "HUP\\n" >> "$STATE/batch-notifications"',
    '}',
    // A shell function also observes BusyBox ash's built-in mv; PATH mocks do not.
    'mv() {',
    '    for _test_mv_dest do :; done',
    '    if [ "$_test_mv_dest" = "$STATE/config.conf" ]; then',
    '        printf "write\\n" >> "$STATE/batch-writes"',
    '        [ "$SR_BATCH_FAIL_WRITE" != 1 ] || return 1',
    '    fi',
    '    command mv "$@"',
    '}',
    'tr() {',
    '    if [ "$SR_BATCH_FAIL_READ" = 1 ] && [ "$1" = "\\000" ]; then',
    '        printf "MODE=blacklist\\n"',
    '        return 1',
    '    fi',
    '    command tr "$@"',
    '}',
    '',
  ].join('\n'));
  try {
    fs.writeFileSync(conf, [
      '  # preserved configuration comment',
      'FUTURE_KEY=keep',
      'MODE=WHITELIST',
      'MODE=invalid',
      'DELAY_MS=00800',
      'SKIP_ACTIVE_AUDIO=" true "',
      'ALLOW_SYSTEM_APPS=false',
      'PURGE_ON_UNINSTALL=false',
      'LOG_LEVEL=info',
      '',
    ].join('\n'));
    const base = getStatus().configRevision;
    assert.equal(base, 'v1:whitelist:800:true:false:false:info');
    const desired = ['blacklist', '1200', 'false', 'true', 'true', 'debug'];
    resetTraces();
    const changed = call(args(base, desired));
    assert.equal(changed.status, 0);
    assert.equal(changed.data.ok, true);
    assert.equal(changed.data.changed, true);
    assert.equal(changed.data.configRevision, revision(desired));
    assert.deepEqual(changed.data.config, config(desired));
    assert.equal(count('locks'), 1);
    assert.equal(count('writes'), 1);
    assert.equal(count('notifications'), 1);
    const lines = fs.readFileSync(conf, 'utf8').split('\n');
    assert.ok(lines.includes('  # preserved configuration comment'));
    assert.ok(lines.includes('FUTURE_KEY=keep'));
    ['MODE', 'DELAY_MS', 'SKIP_ACTIVE_AUDIO', 'ALLOW_SYSTEM_APPS', 'PURGE_ON_UNINSTALL', 'LOG_LEVEL']
      .forEach((key, i) => {
        assert.equal(lines.filter(line => line.startsWith(key + '=')).length, 1);
        assert.ok(lines.includes(key + '=' + desired[i]));
      });
    assert.deepEqual(getStatus().config, config(desired));

    const unchanged = snapshot();
    resetTraces();
    const retry = call(args(base, desired));
    assert.equal(retry.status, 0);
    assert.equal(retry.data.changed, false);
    assert.deepEqual(retry.data.config, config(desired));
    assert.deepEqual(snapshot(), unchanged);
    assert.equal(count('writes'), 0);
    assert.equal(count('notifications'), 0);

    const invalidCalls = [
      args(base, desired).slice(0, -1),
      [...args(base, desired), 'extra'],
      args('v1:whitelist:00800:true:false:false:info', desired),
      args('v1:whitelist:800:true:false:false:info:extra', desired),
      args('v1:whitelist:800:true:false:false:warning', desired),
      args('v1:' + '9'.repeat(256), desired),
      args(base, ['other', ...desired.slice(1)]),
      args(base, ['blacklist', '00800', ...desired.slice(2)]),
      args(base, ['blacklist', '30001', ...desired.slice(2)]),
      args(base, ['blacklist', '9'.repeat(256), ...desired.slice(2)]),
      args(base, ['blacklist', '1200', 'yes', ...desired.slice(3)]),
      args(base, ['blacklist', '1200', 'false', 'true', 'true', 'warning']),
    ];
    for (const invalid of invalidCalls) {
      resetTraces();
      const result = call(invalid);
      assert.equal(result.status, 1);
      assert.equal(result.data.code, 'INVALID_ARGUMENT');
      assert.deepEqual(snapshot(), unchanged);
      assert.equal(count('locks'), 0);
      assert.equal(count('writes'), 0);
      assert.equal(count('notifications'), 0);
    }

    resetTraces();
    const conflict = call(args(base, ['whitelist', '1600', 'true', 'false', 'false', 'warn']));
    assert.equal(conflict.status, 1);
    assert.equal(conflict.data.code, 'CONFIG_CONFLICT');
    assert.deepEqual(conflict.data.config, config(desired));
    assert.equal(conflict.data.configRevision, revision(desired));
    assert.deepEqual(snapshot(), unchanged);
    assert.equal(count('writes'), 0);
    assert.equal(count('notifications'), 0);

    assert.equal(call(['set-config', 'LOG_LEVEL', 'info']).status, 0);
    const afterLegacy = snapshot();
    assert.equal(call(args(revision(desired), desired)).data.code, 'CONFIG_CONFLICT');
    assert.deepEqual(snapshot(), afterLegacy);
    await race(['whitelist', '1300', 'true', 'false', 'false', 'warn'],
      ['whitelist', '1400', 'true', 'false', 'false', 'debug'], {});
    await race(['blacklist', '1500', 'false', 'true', 'false', 'warn'],
      ['blacklist', '1600', 'false', 'true', 'false', 'debug'], { SWIPEREAPER_DISABLE_FLOCK: '1' });

    const finalBase = getStatus().configRevision;
    const finalValues = ['whitelist', '1700', 'true', 'false', 'false', 'info'];
    const beforeFailure = snapshot();
    resetTraces();
    const failed = call(args(finalBase, finalValues), { SR_BATCH_FAIL_WRITE: '1' });
    assert.equal(failed.status, 1);
    assert.equal(failed.data.code, 'CONFIG_WRITE_FAILED');
    assert.deepEqual(snapshot(), beforeFailure);
    assert.equal(count('notifications'), 0);
    assert.ok(!fs.readdirSync(state).some(name => name.startsWith('.config.conf.tmp.')));

    fs.mkdirSync(path.join(state, '.ctl.lock'));
    try {
      resetTraces();
      const busy = call(args(finalBase, finalValues), { SWIPEREAPER_DISABLE_FLOCK: '1' });
      assert.equal(busy.status, 1);
      assert.equal(busy.data.code, 'LOCK_BUSY');
      assert.deepEqual(snapshot(), beforeFailure);
      assert.equal(count('writes'), 0);
      assert.equal(count('notifications'), 0);
    } finally {
      fs.rmdirSync(path.join(state, '.ctl.lock'));
    }

    // Rust trims Unicode White_Space independently of the shell's locale.
    // Every accepted key must also be recognized and replaced by the batch writer.
    const whitespace = [0x09, 0x0b, 0x0c, 0x0d, 0x20, 0x85, 0xa0, 0x1680,
      0x2000, 0x2001, 0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007,
      0x2008, 0x2009, 0x200a, 0x2028, 0x2029, 0x202f, 0x205f, 0x3000];
    const normalized = ['blacklist', '900', 'false', 'true', 'true', 'warn'];
    const target = ['whitelist', '1000', 'true', 'false', 'false', 'info'];
    for (const codePoint of whitespace) {
      const w = String.fromCodePoint(codePoint);
      const comment = '# 中文配置 ' + String.fromCodePoint(0x10000, 0x40000, 0x10ffff);
      fs.writeFileSync(conf, [
        comment,
        'MODE=whitelist',
        'DELAY_MS=800',
        w + 'MODE' + w + '=' + w + 'BLACKLIST' + w,
        w + 'DELAY_MS' + w + '=' + w + '900' + w,
        'SKIP_ACTIVE_AUDIO="' + w + 'false' + w + '"',
        'ALLOW_SYSTEM_APPS="' + w + 'TRUE' + w + '"',
        'PURGE_ON_UNINSTALL="' + w + 'YES' + w + '"',
        w + 'LOG_LEVEL' + w + '=' + w + 'WARNING' + w,
        w,
        '',
      ].join('\n'));
      const observed = getStatus();
      assert.deepEqual(observed.config, config(normalized), 'trim U+' + codePoint.toString(16));
      assert.equal(readPurgeFlag(), 'true');
      assert.equal(call(['set-config', 'MODE', 'blacklist']).status, 0);
      assert.deepEqual(getStatus().config, config(normalized));
      const applied = call(args(observed.configRevision, target));
      assert.equal(applied.status, 0);
      assert.equal(applied.data.changed, true);
      assert.deepEqual(applied.data.config, config(target));
      assert.deepEqual(getStatus().config, config(target));
      assert.ok(fs.readFileSync(conf, 'utf8').includes(comment));
    }

    // Empty or invalid text cannot be mistaken for defaults or acknowledged
    // as an already applied target: Rust preserves its last valid snapshot.
    const validBase = getStatus().configRevision;
    const defaults = ['whitelist', '800', 'true', 'false', 'false', 'info'];
    const beforeReadFailure = snapshot();
    resetTraces();
    assert.equal(call(['status'], { SR_BATCH_FAIL_READ: '1' }).data.code, 'CONFIG_READ_FAILED');
    assert.equal(call(args(validBase, defaults), { SR_BATCH_FAIL_READ: '1' }).data.code, 'CONFIG_READ_FAILED');
    assert.deepEqual(snapshot(), beforeReadFailure);
    assert.equal(count('writes'), 0);
    assert.equal(count('notifications'), 0);
    const invalidFiles = [
      Buffer.alloc(0),
      Buffer.concat([Buffer.from('MODE=black'), Buffer.from([0]), Buffer.from('list\n')]),
      Buffer.concat([Buffer.from('PURGE_ON_UNINSTALL=tr'), Buffer.from([0]), Buffer.from('ue\n')]),
      ...[[0xff], [0x80], [0xc0, 0x80], [0xc2, 0x58, 0xa0], [0xe2, 0x82],
        [0xed, 0xa0, 0x80], [0xf4, 0x90, 0x80, 0x80]].map(bytes =>
          Buffer.concat([Buffer.from('MODE=blacklist\nDELAY_MS=900\nPURGE_ON_UNINSTALL=true\n#'), Buffer.from(bytes), Buffer.from('\n')])),
    ];
    for (const invalidFile of invalidFiles) {
      fs.writeFileSync(conf, invalidFile);
      const before = snapshot();
      resetTraces();
      const status = call(['status']);
      assert.equal(status.status, 1);
      assert.equal(status.data.code, 'CONFIG_READ_FAILED');
      const result = call(args(validBase, defaults));
      assert.equal(result.status, 1);
      assert.equal(result.data.code, 'CONFIG_READ_FAILED');
      const legacy = call(['set-config', 'DELAY_MS', '1300']);
      assert.equal(legacy.status, 1);
      assert.equal(legacy.data.ok, false);
      assert.equal(readPurgeFlag(), 'false');
      assert.deepEqual(snapshot(), before);
      assert.deepEqual(fs.readFileSync(conf), invalidFile);
      assert.equal(count('writes'), 0);
      assert.equal(count('notifications'), 0);
    }
  } finally {
    fs.writeFileSync(common, originalCommon);
  }
}
main().catch(err => { console.error(err); process.exitCode = 1; });
JS
sr_test_shell "$MOD_DIR/control.sh" reset-config >/dev/null


echo "==> 6c. Test staged list transactions, recovery, protection, and concurrent CAS"
node - "$SR_TEST_SHELL" "$SR_TEST_SHELL_KIND" "$MOD_DIR" "$STATE_DIR" <<'JS'
const fs = require('fs');
const path = require('path');
const assert = require('assert/strict');
const { spawn, spawnSync } = require('child_process');
const [shell, kind, mod, state] = process.argv.slice(2);
const prefix = kind === 'busybox' ? ['sh'] : kind === 'posix' ? ['--posix'] : [];
const control = path.join(mod, 'control.sh');
const common = path.join(mod, 'lib/common.sh');
const originalCommon = fs.readFileSync(common, 'utf8');
const white = path.join(state, 'whitelist.txt');
const black = path.join(state, 'blacklist.txt');
const pending = path.join(state, '.lists.pending');
const traces = ['list-locks', 'list-writes', 'list-notifications'];
function raw(args, env = {}) {
  return spawnSync(shell, [...prefix, control, ...args], {
    env: { ...process.env, ...env }, encoding: 'utf8', timeout: 20000,
  });
}
function decode(r) {
  assert.equal(r.error, undefined);
  assert.equal(r.signal, null);
  return { status: r.status, data: JSON.parse(r.stdout) };
}
function call(args, env) { return decode(raw(args, env)); }
function asyncCall(args) {
  return new Promise((resolve, reject) => {
    const child = spawn(shell, [...prefix, control, ...args], {
      env: process.env, stdio: ['ignore', 'pipe', 'pipe'],
    });
    let stdout = '', stderr = '';
    child.stdout.on('data', b => { stdout += b; });
    child.stderr.on('data', b => { stderr += b; });
    child.on('error', reject);
    child.on('close', (status, signal) => resolve(decode({ status, signal, stdout, stderr })));
  });
}
function args(w, b, nw, nb, mode = 'whitelist', sys = 'false') {
  return ['apply-lists', mode, sys, w, b, nw, nb];
}
function reset() {
  fs.writeFileSync(path.join(state, 'config.conf'), 'MODE=whitelist\nALLOW_SYSTEM_APPS=false\n');
  fs.writeFileSync(white, '# preserve white comment\ncom.example.oldwhite\n');
  fs.writeFileSync(black, '# preserve black comment\ncom.example.oldblack\n');
  fs.rmSync(pending, { recursive: true, force: true });
  fs.rmSync(path.join(state, 'list-failed-once'), { force: true });
  for (const name of traces) fs.writeFileSync(path.join(state, name), '');
}
function count(name) {
  return fs.readFileSync(path.join(state, name), 'utf8').trim().split('\n').filter(Boolean).length;
}
function snapshot() { return [fs.readFileSync(white, 'utf8'), fs.readFileSync(black, 'utf8')]; }
const beforeW = 'com.example.oldwhite';
const beforeB = 'com.example.oldblack';
const desiredW = 'com.example.newwhite';
const desiredB = 'com.example.newblack';
const batch = () => args(beforeW, beforeB, desiredW, desiredB);
async function main() {
  fs.writeFileSync(common, originalCommon.replace('sr_lock_acquire() {', '_original_list_test_lock() {') + [
    '',
    'sr_lock_acquire() {',
    '    printf "lock\\n" >> "$STATE/list-locks"',
    '    _original_list_test_lock',
    '}',
    'sr_signal_daemon() { printf "HUP\\n" >> "$STATE/list-notifications"; }',
    'mv() {',
    '    _list_test_src=""',
    '    for _list_test_arg do',
    '        if [ -z "$_list_test_src" ] && [ "$_list_test_arg" != -f ]; then _list_test_src=$_list_test_arg; fi',
    '        _list_test_dest=$_list_test_arg',
    '    done',
    '    _list_test_kind=""',
    '    [ "$_list_test_dest" != "$STATE/whitelist.txt" ] || _list_test_kind=white',
    '    [ "$_list_test_dest" != "$STATE/blacklist.txt" ] || _list_test_kind=black',
    '    [ "$_list_test_src" != "$STATE/.lists.pending" ] || _list_test_kind=commit',
    '    if [ -n "$_list_test_kind" ]; then',
    '        printf "%s\\n" "$_list_test_kind" >> "$STATE/list-writes"',
    '        if [ "${LIST_TEST_FAIL:-}" = "$_list_test_kind" ] && [ ! -e "$STATE/list-failed-once" ]; then',
    '            : > "$STATE/list-failed-once"; return 1',
    '        fi',
    '        [ "${LIST_TEST_FAIL_ALWAYS:-}" != "$_list_test_kind" ] || return 1',
    '    fi',
    '    command mv "$@" || return 1',
    '    if [ -n "$_list_test_kind" ] && [ "${LIST_TEST_KILL:-}" = "$_list_test_kind" ]; then kill -KILL "$$"; fi',
    '}',
    '',
  ].join('\n'));
  try {
    reset();
    const applied = call(batch());
    assert.equal(applied.status, 0);
    assert.deepEqual(applied.data, { ok: true, changed: true, mode: 'whitelist',
      allowSystemApps: false, whitelist: [desiredW], blacklist: [desiredB] });
    assert.equal(count('list-locks'), 1);
    assert.equal(count('list-writes'), 3); // two replacements and one commit point
    assert.equal(count('list-notifications'), 1);
    assert.ok(!fs.existsSync(pending));
    const saved = snapshot();
    const stats = [fs.statSync(white, { bigint: true }), fs.statSync(black, { bigint: true })];
    assert.equal(call(batch()).data.changed, false);
    const retryDuringQueryFailure = call(batch(), { MOCK_MAGISK_FAIL: '1' });
    assert.equal(retryDuringQueryFailure.status, 0);
    assert.equal(retryDuringQueryFailure.data.changed, false,
      'already-committed desired lists need no fresh protection query');
    assert.deepEqual(snapshot(), saved);
    assert.equal(fs.statSync(white, { bigint: true }).ino, stats[0].ino);
    assert.equal(fs.statSync(black, { bigint: true }).mtimeNs, stats[1].mtimeNs);
    assert.equal(count('list-notifications'), 1);
    assert.equal(call(args(beforeW, beforeB, 'com.example.other', desiredB)).data.code, 'LISTS_CONFLICT');
    assert.deepEqual(snapshot(), saved);
    assert.equal(call(args(desiredW, desiredB, desiredW, desiredB, 'blacklist')).data.code, 'LISTS_CONFLICT');

    reset();
    assert.equal(call(['set-config', 'DELAY_MS', '1200']).status, 0);
    assert.equal(call(batch()).status, 0, 'unrelated policy change must not conflict');
    for (const pkg of ['com.android.systemui', 'com.hidden.magisk', 'com.resukisu.resukisu',
      'com.android.launcher3', 'com.google.android.inputmethod.latin']) {
      reset();
      const old = snapshot();
      assert.equal(call(args(beforeW, beforeB, beforeW, pkg)).data.code, 'PROTECTED_PACKAGE');
      assert.deepEqual(snapshot(), old);
      assert.equal(count('list-notifications'), 0);
    }
    reset();
    fs.writeFileSync(white, 'com.android.systemui\n');
    assert.equal(call(args('com.android.systemui', beforeB, 'com.android.systemui', ''),
      { MOCK_MAGISK_FAIL: '1' }).status, 0, 'retaining protected old entries is allowed');
    assert.equal(call(args('com.android.systemui', '', '', ''),
      { MOCK_MAGISK_FAIL: '1' }).status, 0, 'removing old protected entries needs no query');
    reset();
    const oversized = Array.from({ length: 1025 }, (_, i) => 'a.a' + String(i).padStart(4, '0')).join(',');
    for (const invalid of [
      batch().slice(0, -1), [...batch(), 'extra'],
      args(beforeW, beforeB, 'bad;id', ''), args(beforeW, beforeB, 'com.z,com.a', ''),
      args(beforeW, beforeB, 'com.a,com.a', ''), args(beforeW, beforeB, ',com.a', ''),
      args(beforeW, beforeB, 'com.a,', ''), args(beforeW, beforeB, 'android', ''),
      args(beforeW, beforeB, 'a.' + 'a'.repeat(254), ''), args(beforeW, beforeB, oversized, ''),
      args(beforeW, beforeB, 'a'.repeat(16385), ''), args(beforeW, beforeB, '', '', 'other'),
    ]) {
      const absent = path.join(state, 'must-not-initialize');
      const r = call(invalid, { SWIPEREAPER_STATE: absent });
      assert.equal(r.data.code, 'INVALID_ARGUMENT');
      assert.ok(!fs.existsSync(absent), 'invalid input must precede initialization');
    }
    assert.equal(call(batch(), { SWIPEREAPER_DISABLE_FLOCK: '1' }).data.code, 'FLOCK_UNAVAILABLE');
    assert.equal(count('list-notifications'), 0);

    for (const point of ['white', 'black', 'commit']) {
      reset();
      const old = snapshot();
      assert.equal(call(batch(), { LIST_TEST_FAIL: point }).data.code, 'LISTS_WRITE_FAILED', point);
      assert.deepEqual(snapshot(), old, point + ' rollback preserves raw comments');
      assert.ok(!fs.existsSync(pending), point);
      assert.equal(count('list-notifications'), 0);
    }
    for (const point of ['white', 'black']) {
      reset();
      const old = snapshot();
      const killed = raw(batch(), { LIST_TEST_KILL: point });
      assert.equal(killed.signal, 'SIGKILL');
      assert.ok(fs.existsSync(pending));
      assert.equal(fs.readFileSync(path.join(pending, 'whitelist.txt'), 'utf8'), old[0]);
      assert.equal(fs.readFileSync(path.join(pending, 'blacklist.txt'), 'utf8'), old[1]);
      const status = call(['status']);
      assert.equal(status.status, 0);
      assert.deepEqual(status.data.whitelist, [beforeW]);
      assert.deepEqual(status.data.blacklist, [beforeB]);
      assert.deepEqual(snapshot(), old);
      assert.ok(!fs.existsSync(pending));
    }
    reset();
    assert.equal(call(batch(), { LIST_TEST_FAIL_ALWAYS: 'black' }).data.code, 'LISTS_RECOVERY_FAILED');
    assert.ok(fs.existsSync(pending));
    assert.equal(call(['status'], { LIST_TEST_FAIL_ALWAYS: 'black' }).data.code, 'LISTS_RECOVERY_FAILED');
    assert.ok(fs.existsSync(pending));
    assert.equal(call(['status']).status, 0);
    assert.ok(!fs.existsSync(pending));

    reset();
    const results = await Promise.all([asyncCall(batch()),
      asyncCall(args(beforeW, beforeB, 'com.example.otherwhite', 'com.example.otherblack'))]);
    const winner = results.find(r => r.status === 0);
    const loser = results.find(r => r.status !== 0);
    assert.ok(winner && loser);
    assert.equal(loser.data.code, 'LISTS_CONFLICT');
    const observed = call(['status']).data;
    assert.deepEqual(observed.whitelist, winner.data.whitelist);
    assert.deepEqual(observed.blacklist, winner.data.blacklist);
    assert.deepEqual(loser.data.whitelist, winner.data.whitelist);
    assert.deepEqual(loser.data.blacklist, winner.data.blacklist);
    assert.equal(count('list-notifications'), 1);

    reset();
    fs.writeFileSync(white, '\u00a0com.example.oldwhite\u3000 # unicode trim\ncom.example.oldwhite\n');
    assert.deepEqual(call(['status']).data.whitelist, [beforeW]);
    assert.equal(call(batch()).status, 0);
    for (const damaged of [Buffer.from('com.example.bad\0\n'),
      Buffer.concat([Buffer.from('# bad utf8 '), Buffer.from([0xff])])]) {
      reset();
      fs.writeFileSync(white, damaged);
      assert.equal(call(['status']).data.code, 'LISTS_READ_FAILED');
      assert.equal(call(batch()).data.code, 'LISTS_READ_FAILED');
      assert.deepEqual(fs.readFileSync(white), damaged);
      assert.equal(count('list-notifications'), 0);
    }
    reset();
    fs.mkdirSync(pending);
    fs.writeFileSync(path.join(pending, 'whitelist.txt'), 'com.example.oldwhite\n');
    assert.equal(call(['status']).data.code, 'LISTS_RECOVERY_FAILED');
    assert.ok(fs.existsSync(pending), 'damaged journal must remain for safe diagnosis');
    reset();
    const target = path.join(state, 'lock-target');
    fs.writeFileSync(target, 'leave-me');
    fs.rmSync(path.join(state, '.lists.lock'), { force: true });
    fs.symlinkSync(target, path.join(state, '.lists.lock'));
    assert.equal(call(batch()).data.code, 'LISTS_WRITE_FAILED');
    assert.equal(fs.readFileSync(target, 'utf8'), 'leave-me');
    fs.unlinkSync(path.join(state, '.lists.lock'));
  } finally {
    fs.writeFileSync(common, originalCommon);
    reset();
  }
}
main().catch(err => { console.error(err); process.exitCode = 1; });
JS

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

for prot_pkg in com.android.systemui com.hidden.magisk com.resukisu.resukisu com.android.launcher3 com.google.android.inputmethod.latin; do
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

echo "==> 7b. Test legacy list source validation, Unicode removal, and cached app protection"
node - "$SR_TEST_SHELL" "$SR_TEST_SHELL_KIND" "$MOD_DIR" "$STATE_DIR" <<'JS'
const fs = require('fs');
const path = require('path');
const assert = require('assert/strict');
const { spawnSync } = require('child_process');
const [shell, kind, mod, state] = process.argv.slice(2);
const prefix = kind === 'busybox' ? ['sh'] : kind === 'posix' ? ['--posix'] : [];
const common = path.join(mod, 'lib/common.sh');
const original = fs.readFileSync(common, 'utf8');
const black = path.join(state, 'blacklist.txt');
const savedBlack = fs.readFileSync(black);
const traces = ['legacy-notifications', 'protection-pids', 'protection-queries'];
function resetTraces() {
  for (const name of traces) fs.writeFileSync(path.join(state, name), '');
}
function lines(name) {
  return fs.readFileSync(path.join(state, name), 'utf8').trim().split('\n').filter(Boolean);
}
function call(args, env = {}) {
  const result = spawnSync(shell, [...prefix, path.join(mod, 'control.sh'), ...args], {
    env: { ...process.env, ...env }, encoding: 'utf8', timeout: 15000,
  });
  assert.equal(result.error, undefined);
  assert.equal(result.signal, null);
  return { status: result.status, data: JSON.parse(result.stdout) };
}
function snapshot() {
  const stat = fs.statSync(black, { bigint: true });
  return { bytes: fs.readFileSync(black), ino: stat.ino, mtimeNs: stat.mtimeNs };
}
const instrumented = original
  .replace('sr_detect_hidden_magisk() {', [
    'sr_detect_hidden_magisk() {',
    '    read -r _test_protection_pid _test_proc_rest < /proc/self/stat',
    '    printf "%s\\n" "$_test_protection_pid" >> "$STATE/protection-pids"',
  ].join('\n'))
  .replace('sr_run_query() {', '_test_original_query() {') + [
    '',
    'sr_run_query() {',
    '    [ "$2" != "$MAGISK_CMD" ] || printf "query\\n" >> "$STATE/protection-queries"',
    '    _test_original_query "$@"',
    '}',
    'sr_signal_daemon() { printf "HUP\\n" >> "$STATE/legacy-notifications"; }',
    'tr() {',
    '    if [ "${TEST_LEGACY_PARTIAL:-0}" = 1 ] && [ "$1" = "\\000" ]; then',
    '        printf "com.example.partial\\n"; return 1',
    '    fi',
    '    command tr "$@"',
    '}',
    'mv() {',
    '    for _test_legacy_dest do :; done',
    '    if [ "${TEST_LEGACY_WRITE_FAIL:-0}" = 1 ] && [ "$_test_legacy_dest" = "$STATE/blacklist.txt" ]; then return 1; fi',
    '    command mv "$@"',
    '}',
    '',
  ].join('\n');
fs.writeFileSync(common, instrumented);
try {
  const kept = '# 中文注释\r\ncom.example.keep\r\n';
  const spaces = [0x09, 0x0b, 0x0c, 0x0d, 0x20, 0x85, 0xa0, 0x1680,
    0x2000, 0x2001, 0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007,
    0x2008, 0x2009, 0x200a, 0x2028, 0x2029, 0x202f, 0x205f, 0x3000];
  for (const codePoint of spaces) {
    const space = String.fromCodePoint(codePoint);
    for (const command of ['list-remove', 'list-toggle']) {
      fs.writeFileSync(black, kept + space + 'com.example.target' + space + ' # target\n');
      assert.ok(call(['status']).data.blacklist.includes('com.example.target'));
      resetTraces();
      assert.equal(call([command, 'blacklist', 'com.example.target']).status, 0);
      assert.equal(fs.readFileSync(black, 'utf8'), kept);
      assert.equal(lines('legacy-notifications').length, 1);
    }
  }
  for (const invalid of [
    Buffer.from('com.example.\0target\ncom.example.keep\n'),
    Buffer.from([0x23, 0xff, 0x0a]),
    Buffer.from([0x23, 0xe2, 0x82]),
    Buffer.from([0x23, 0xed, 0xa0, 0x80, 0x0a]),
  ]) {
    for (const command of ['list-add', 'list-remove', 'list-toggle']) {
      fs.writeFileSync(black, invalid);
      const before = snapshot();
      resetTraces();
      assert.equal(call([command, 'blacklist', 'com.example.keep']).status, 1);
      assert.deepEqual(snapshot(), before);
      assert.equal(lines('legacy-notifications').length, 0);
    }
  }
  for (const command of ['list-add', 'list-remove', 'list-toggle']) {
    fs.writeFileSync(black, kept);
    const before = snapshot();
    resetTraces();
    assert.equal(call([command, 'blacklist', 'com.example.keep'],
      { TEST_LEGACY_PARTIAL: '1' }).status, 1);
    assert.deepEqual(snapshot(), before);
    assert.equal(lines('legacy-notifications').length, 0);
  }
  for (const command of ['list-add', 'list-remove']) {
    fs.writeFileSync(black, kept);
    const before = snapshot();
    resetTraces();
    const pkg = command === 'list-add' ? 'com.example.new' : 'com.example.keep';
    assert.equal(call([command, 'blacklist', pkg], { TEST_LEGACY_WRITE_FAIL: '1' }).status, 1);
    assert.deepEqual(snapshot(), before);
    assert.equal(lines('legacy-notifications').length, 0);
    assert.ok(!fs.readdirSync(state).some(name => name.startsWith('.blacklist.txt.tmp')));
  }
  fs.writeFileSync(black, '');
  assert.equal(call(['list-add', 'blacklist', 'com.example.new']).status, 0);
  assert.equal(fs.readFileSync(black, 'utf8'), 'com.example.new\n');
  fs.writeFileSync(black, savedBlack);
  resetTraces();
  const apps = call(['apps'], { MOCK_PM_SCALE: '1' });
  assert.equal(apps.status, 0);
  assert.ok(apps.data.apps.length >= 452);
  assert.equal(lines('protection-queries').length, 1);
  assert.ok(new Set(lines('protection-pids')).size <= 2,
    'ordinary packages must share the request cache without a per-package subshell');
  resetTraces();
  const normal = call(['apps']);
  assert.equal(normal.data.apps.find(app => app.pkg === 'com.hidden.magisk').coreProtected, true);
  assert.equal(lines('protection-queries').length, 1);
  assert.equal(call(['apps'], { MOCK_MAGISK_FAIL: '1' }).status, 1);
} finally {
  fs.writeFileSync(common, original);
  fs.writeFileSync(black, savedBlack);
}
JS

echo "==> 7c. Test legacy writers share the daemon list lock and release on errors"
python3 - "$SR_TEST_SHELL" "$SR_TEST_SHELL_KIND" "$MOD_DIR" "$STATE_DIR" <<'PY'
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import time

shell, kind, mod_arg, state_arg = sys.argv[1:]
mod, state = Path(mod_arg), Path(state_arg)
prefix = ["sh"] if kind == "busybox" else ["--posix"] if kind == "posix" else []
argv = [shell, *prefix, str(mod / "control.sh")]
common = mod / "lib/common.sh"
original = common.read_text()
white, black = state / "whitelist.txt", state / "blacklist.txt"
saved = [white.read_bytes(), black.read_bytes()]
pending = state / ".lists.pending"
requested = state / "reader-write-requested"
notifications = state / "reader-notifications"
query_ready, query_release = state / "query-ready", state / "query-release"
children = []
instrumented = original.replace("sr_lists_lock_acquire() {", "_test_original_lists_lock() {")
instrumented = instrumented.replace("sr_detect_hidden_magisk() {", "_test_original_hidden_magisk() {")
common.write_text(instrumented + r'''
sr_lists_lock_acquire() {
    : > "$STATE/reader-write-requested"
    _test_original_lists_lock
}
sr_signal_daemon() { printf 'HUP\n' >> "$STATE/reader-notifications"; }
sr_detect_hidden_magisk() {
    if [ "${TEST_LIST_QUERY_GATE:-0}" = 1 ]; then
        : > "$STATE/query-ready"
        while [ ! -f "$STATE/query-release" ]; do sleep 0.01; done
    fi
    _test_original_hidden_magisk
}
mv() {
    for _test_reader_dest do :; done
    if [ "${TEST_LIST_COMMIT_FAIL:-0}" = 1 ] && [ "$_test_reader_dest" = "$STATE/blacklist.txt" ]; then return 1; fi
    command mv "$@"
}
''')

def launch(command, pkg="com.example.target", **extra):
    process = subprocess.Popen([*argv, command, "blacklist", pkg],
                               env={**os.environ, **extra}, text=True,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    children.append(process)
    return process

def finish(process):
    out, err = process.communicate(timeout=15)
    assert process.returncode is not None, err
    return process.returncode, json.loads(out)

def call(command, pkg="com.example.target", **extra):
    return finish(launch(command, pkg, **extra))

def wait_file(path, process):
    end = time.monotonic() + 5
    while not path.exists():
        assert process.poll() is None, "writer exited before requesting its list lock"
        assert time.monotonic() < end, "writer did not request its list lock"
        time.sleep(0.01)

def reset_traces():
    requested.unlink(missing_ok=True)
    notifications.write_text("")

def locks_released():
    for name in (".ctl.lock.flock", ".lists.lock"):
        with (state / name).open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)

try:
    for command in ("list-add", "list-remove", "list-toggle"):
        initial = "com.example.keep\n"
        if command != "list-add":
            initial += "com.example.target\n"
        black.write_text(initial)
        reset_traces()
        with (state / ".lists.lock").open("a") as reader:
            fcntl.flock(reader, fcntl.LOCK_SH)
            writer = launch(command)
            wait_file(requested, writer)
            assert writer.poll() is None
            assert black.read_text() == initial
            assert notifications.read_text() == ""
            # A source replacement while the writer waits must not be lost by
            # an edit computed from an earlier, unprotected source read.
            fresh = "com.example.fresh\n"
            if command != "list-add":
                fresh += "com.example.target\n"
            black.write_text(fresh)
            fcntl.flock(reader, fcntl.LOCK_UN)
        code, result = finish(writer)
        assert code == 0 and result["ok"], result
        expected = "com.example.fresh\n"
        if command == "list-add":
            expected += "com.example.target\n"
        assert black.read_text() == expected
        assert notifications.read_text() == "HUP\n"
        locks_released()

    for command in ("list-add", "list-remove", "list-toggle"):
        black.write_text("com.example.keep\ncom.example.target\n")
        before = black.read_bytes()
        reset_traces()
        code, result = call(command, SWIPEREAPER_DISABLE_FLOCK="1")
        assert code == 1 and result["code"] == "FLOCK_UNAVAILABLE", result
        assert black.read_bytes() == before and notifications.read_text() == ""
        locks_released()
        black.write_bytes(b"com.example.\0target\n")
        before = black.read_bytes()
        reset_traces()
        assert call(command)[0] == 1
        assert black.read_bytes() == before and notifications.read_text() == ""
        locks_released()

    for command in ("list-add", "list-remove", "list-toggle"):
        black.write_text("com.example.keep\n" if command == "list-add"
                         else "com.example.keep\ncom.example.target\n")
        before = black.read_bytes()
        reset_traces()
        assert call(command, TEST_LIST_COMMIT_FAIL="1")[0] == 1
        assert black.read_bytes() == before and notifications.read_text() == ""
        assert not list(state.glob(".blacklist.txt.tmp.*"))
        locks_released()

    black.write_text("com.example.keep\n")
    reset_traces()
    with (state / ".lists.lock").open("a") as reader:
        fcntl.flock(reader, fcntl.LOCK_SH)
        assert call("list-add")[0] == 1, "a busy reader must cause a bounded failure"
        assert black.read_text() == "com.example.keep\n" and notifications.read_text() == ""
    locks_released()

    reset_traces()
    for marker in (query_ready, query_release):
        marker.unlink(missing_ok=True)
    writer = launch("list-add", TEST_LIST_QUERY_GATE="1")
    wait_file(query_ready, writer)
    assert not requested.exists(), "the slow protection query must precede the list lock"
    with (state / ".lists.lock").open("a") as reader:
        fcntl.flock(reader, fcntl.LOCK_EX | fcntl.LOCK_NB)
    query_release.touch()
    assert finish(writer)[0] == 0
    locks_released()

    pending.mkdir()
    (pending / "whitelist.txt").write_text("# old white\ncom.example.savedwhite\n")
    (pending / "blacklist.txt").write_text("# old black\ncom.example.savedblack\n")
    white.write_text("com.example.uncommitted\n")
    black.write_text("com.example.uncommitted\n")
    reset_traces()
    assert call("list-add")[0] == 0
    assert white.read_text() == "# old white\ncom.example.savedwhite\n"
    assert black.read_text() == "# old black\ncom.example.savedblack\ncom.example.target\n"
    assert not pending.exists()
    locks_released()

    # Missing-file repair is a writer too and must wait for a live reader.
    black.unlink()
    old_white = white.read_bytes()
    reset_traces()
    with (state / ".lists.lock").open("a") as reader:
        fcntl.flock(reader, fcntl.LOCK_SH)
        initializer = subprocess.Popen([*argv, "status"], env=os.environ, text=True,
                                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        children.append(initializer)
        wait_file(requested, initializer)
        assert initializer.poll() is None and not black.exists()
        fcntl.flock(reader, fcntl.LOCK_UN)
    assert finish(initializer)[0] == 0
    assert black.read_bytes() == (mod / "defaults/blacklist.txt").read_bytes()
    assert white.read_bytes() == old_white
    locks_released()

    # Keep mkdir initialization compatibility only when PID identity reports no
    # daemon; an active exact executable must prevent an uncoordinated repair.
    pid_file = state / "swipereaper.pid"
    saved_pid = pid_file.read_bytes() if pid_file.exists() else None
    sleeper = subprocess.Popen(["/bin/sleep", "20"])
    children.append(sleeper)
    try:
        pid_file.write_text(str(sleeper.pid) + "\n")
        black.unlink()
        stopped_env = {**os.environ, "SWIPEREAPER_DISABLE_FLOCK": "1",
                       "SWIPEREAPER_SKIP_PROC_CHECK": "0", "SWIPEREAPER_BIN": "/bin/sleep"}
        rejected = subprocess.Popen([*argv, "status"], env=stopped_env, text=True,
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        children.append(rejected)
        assert finish(rejected)[0] == 1
        assert not black.exists() and white.read_bytes() == old_white
        sleeper.terminate()
        sleeper.wait(timeout=5)
        pid_file.unlink()
        initialized = subprocess.Popen([*argv, "status"], env=stopped_env, text=True,
                                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        children.append(initialized)
        assert finish(initialized)[0] == 0
        assert black.read_bytes() == (mod / "defaults/blacklist.txt").read_bytes()
        assert white.read_bytes() == old_white
        assert not (state / ".ctl.lock").exists()
    finally:
        if sleeper.poll() is None:
            sleeper.terminate()
            sleeper.wait(timeout=5)
        if saved_pid is None:
            pid_file.unlink(missing_ok=True)
        else:
            pid_file.write_bytes(saved_pid)
finally:
    query_release.touch()
    for process in children:
        if process.poll() is None:
            process.kill()
            process.communicate(timeout=5)
    common.write_text(original)
    white.write_bytes(saved[0])
    black.write_bytes(saved[1])
PY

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

echo "==> 8b. Test queued lifecycle guards and teardown with damaged policy"
node - "$SR_TEST_SHELL" "$SR_TEST_SHELL_KIND" "$MOD_DIR" "$TMP_ROOT" <<'JS'
const fs = require('fs');
const path = require('path');
const assert = require('assert/strict');
const { spawn } = require('child_process');
const [shell, kind, sourceMod, temp] = process.argv.slice(2);
const prefix = kind === 'busybox' ? ['sh'] : kind === 'posix' ? ['--posix'] : [];
const root = path.join(temp, 'lifecycle-audit');
const mod = path.join(root, 'mod');
const state = path.join(root, 'state');
fs.mkdirSync(root);
fs.cpSync(sourceMod, mod, { recursive: true });
fs.mkdirSync(state);
for (const name of ['config.conf', 'whitelist.txt', 'blacklist.txt']) {
  fs.copyFileSync(path.join(mod, 'defaults', name), path.join(state, name));
}
const common = path.join(mod, 'lib/common.sh');
const original = fs.readFileSync(common, 'utf8');
fs.writeFileSync(common, original
  .replace('sr_control_lock_acquire() {', '_test_control_lock_acquire() {') + [
    '',
    'sr_control_lock_acquire() {',
    '    [ "${TEST_LIFECYCLE_REQUEST:-0}" != 1 ] || : > "$STATE/requested"',
    '    _test_control_lock_acquire',
    '}',
    'if [ "${TEST_LIFECYCLE_GUARD:-0}" = 1 ]; then',
    '    sr_daemon_alive() { [ "$TEST_DAEMON_ALIVE" = 1 ]; }',
    '    sr_start_daemon_bg() { printf "start\\n" >> "$STATE/effects"; }',
    '    sr_stop_daemon() { printf "stop\\n" >> "$STATE/effects"; }',
    '    sr_signal_daemon() { printf "signal\\n" >> "$STATE/effects"; }',
    'fi',
    '',
  ].join('\n'));
const env = { ...process.env, SWIPEREAPER_STATE: state, SWIPEREAPER_MODDIR: mod,
  SWIPEREAPER_BIN: path.join(mod, 'bin', 'swipereaperd') };
const children = new Set();
function launch(command, args, extraEnv = {}) {
  const child = spawn(command, args, {
    env: { ...env, ...extraEnv }, stdio: ['ignore', 'pipe', 'pipe'],
  });
  children.add(child);
  let stdout = '', stderr = '';
  child.stdout.on('data', b => { stdout += b; });
  child.stderr.on('data', b => { stderr += b; });
  const result = new Promise((resolve, reject) => {
    const timer = setTimeout(() => child.kill('SIGKILL'), 15000);
    child.on('error', err => { clearTimeout(timer); children.delete(child); reject(err); });
    child.on('close', (status, signal) => {
      clearTimeout(timer); children.delete(child);
      resolve({ status, signal, stdout, stderr });
    });
  });
  return { child, result };
}
function entry(script, args = [], extraEnv = {}) {
  return launch(shell, [...prefix, path.join(mod, script), ...args], extraEnv);
}
async function until(predicate) {
  const deadline = Date.now() + 5000;
  while (!predicate()) {
    assert.ok(Date.now() < deadline, 'lifecycle fixture timed out');
    await new Promise(resolve => setTimeout(resolve, 10));
  }
}
async function queuedGuard(flag, script, args, live, disableFlock) {
  for (const name of ['requested', 'locked', 'release']) {
    fs.rmSync(path.join(state, name), { force: true });
  }
  fs.writeFileSync(path.join(state, 'paused'), '1\n');
  fs.writeFileSync(path.join(state, 'effects'), '');
  const extra = { SWIPEREAPER_DISABLE_FLOCK: disableFlock,
    TEST_LIFECYCLE_GUARD: '1', TEST_DAEMON_ALIVE: live };
  const holder = launch(shell, [...prefix, '-c', [
    '. "$1/lib/common.sh"',
    'sr_control_lock_acquire || exit 1',
    ': > "$STATE/locked"',
    'while [ ! -f "$STATE/release" ]; do sleep 0.01; done',
    'sr_lock_release',
  ].join('\n'), '_', mod], extra);
  try {
    await until(() => fs.existsSync(path.join(state, 'locked')));
    const request = entry(script, args, { ...extra, TEST_LIFECYCLE_REQUEST: '1' });
    await until(() => fs.existsSync(path.join(state, 'requested')));
    fs.writeFileSync(path.join(mod, flag), '');
    fs.writeFileSync(path.join(state, 'release'), '');
    const response = await request.result;
    assert.equal(response.signal, null);
    assert.equal(response.status, 1, script + ' must recheck ' + flag + ' after the wait');
    assert.equal(fs.readFileSync(path.join(state, 'effects'), 'utf8'), '');
    assert.equal(fs.readFileSync(path.join(state, 'paused'), 'utf8'), '1\n');
    assert.equal((await holder.result).status, 0);
  } finally {
    fs.rmSync(path.join(mod, flag), { force: true });
    fs.writeFileSync(path.join(state, 'release'), '');
    if (holder.child.exitCode === null) holder.child.kill('SIGTERM');
    await holder.result;
  }
}
async function damagedTeardown(disableFlock, damage) {
  const pending = path.join(state, '.lists.pending');
  fs.mkdirSync(pending);
  fs.writeFileSync(path.join(pending, 'whitelist.txt'), 'com.example.old\n');
  if (damage === 'utf8') fs.writeFileSync(path.join(pending, 'blacklist.txt'), Buffer.from([0xff]));
  const saved = ['whitelist.txt', 'blacklist.txt'].map(name => fs.readFileSync(path.join(state, name)));
  const sleeper = launch('/bin/sleep', ['20']);
  const realEnv = { SWIPEREAPER_DISABLE_FLOCK: disableFlock,
    SWIPEREAPER_BIN: '/bin/sleep', SWIPEREAPER_SKIP_PROC_CHECK: '0' };
  try {
    await until(() => fs.existsSync('/proc/' + sleeper.child.pid + '/exe'));
    fs.writeFileSync(path.join(state, 'swipereaper.pid'), String(sleeper.child.pid) + '\n');
    const restart = await entry('control.sh', ['restart-daemon'], realEnv).result;
    assert.equal(restart.status, 1, 'restart must reject a damaged journal before stopping');
    assert.equal(sleeper.child.exitCode, null);
    assert.equal(sleeper.child.signalCode, null);
    const removed = await entry('uninstall.sh', [], realEnv).result;
    assert.equal(removed.status, 0, removed.stderr);
    await sleeper.result;
    assert.equal(sleeper.child.signalCode, 'SIGTERM');
    assert.ok(!fs.existsSync(path.join(state, 'swipereaper.pid')));
    assert.ok(fs.existsSync(pending), 'failed policy must remain available for repair');
    assert.equal(fs.readFileSync(path.join(pending, 'whitelist.txt'), 'utf8'), 'com.example.old\n');
    if (damage === 'utf8') assert.deepEqual(fs.readFileSync(path.join(pending, 'blacklist.txt')), Buffer.from([0xff]));
    assert.deepEqual(['whitelist.txt', 'blacklist.txt'].map(name => fs.readFileSync(path.join(state, name))), saved);
  } finally {
    if (sleeper.child.exitCode === null && sleeper.child.signalCode === null) sleeper.child.kill('SIGTERM');
    await sleeper.result;
    fs.rmSync(pending, { recursive: true, force: true });
  }
}
async function main() {
  try {
    for (const disableFlock of ['0', '1']) {
      for (const flag of ['disable', 'remove']) {
        await queuedGuard(flag, 'control.sh', ['start-daemon'], '0', disableFlock);
        await queuedGuard(flag, 'control.sh', ['restart-daemon'], '1', disableFlock);
        await queuedGuard(flag, 'action.sh', [], '1', disableFlock);
      }
      await damagedTeardown(disableFlock, 'missing');
      await damagedTeardown(disableFlock, 'utf8');
    }
  } finally {
    for (const child of children) child.kill('SIGTERM');
  }
}
main().catch(err => { console.error(err); process.exitCode = 1; });
JS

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
if [ "${MOCK_FLOCK_EXIT:-2}" = path-only ]; then
    python3 - "$@" <<'PY'
import fcntl,sys
with open(sys.argv[-1], 'a') as handle:
    fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
PY
    exit $?
fi
exit "${MOCK_FLOCK_EXIT:-2}"
EOF
chmod +x "$MOCK_BIN/flock"
for MOCK_FLOCK_EXIT in 0 2 path-only; do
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
