#!/system/bin/sh
# SwipeReaper shared POSIX shell utilities (Magisk / KernelSU / APatch compatible)

STATE=${SWIPEREAPER_STATE:-/data/adb/swipereaper}
MODDIR=${SWIPEREAPER_MODDIR:-${MODDIR:-/data/adb/modules/swipereaper}}
DAEMON_BIN=${SWIPEREAPER_BIN:-$MODDIR/bin/swipereaperd}
# Used by sourced entrypoints (control.sh, service.sh)
# shellcheck disable=SC2034
PM_CMD=${SWIPEREAPER_PM_CMD:-pm}
# shellcheck disable=SC2034
GETPROP_CMD=${SWIPEREAPER_GETPROP_CMD:-getprop}
MAGISK_CMD=${SWIPEREAPER_MAGISK_CMD:-magisk}

_SR_CTL_LOCK_HELD=0
_SR_CTL_LOCK_OWNER=""
_SR_REAPER_HELD=0
_SR_IO_LOCK_HELD=0
_SR_LISTS_LOCK_HELD=0
_SR_LISTS_RECOVERY_FAILED=0
_SR_LOCK_MODE=""
_SR_FLOCK_CHECKED=0
_SR_FLOCK_IMPL=""
_SR_FLOCK_BIN=""
_SR_HIDDEN_MAGISK_DONE=0
_SR_HIDDEN_MAGISK_FAILED=0
_SR_HIDDEN_MAGISK=""

sr_find_busybox() {
    for _sr_bb in \
        /data/adb/ksu/bin/busybox \
        /data/adb/ap/bin/busybox \
        /data/adb/magisk/busybox
    do
        if [ -x "$_sr_bb" ]; then
            printf '%s\n' "$_sr_bb"
            return 0
        fi
    done
    command -v busybox 2>/dev/null || true
}

SR_BB=$(sr_find_busybox)
SR_BB_APPLETS=""
if [ -n "$SR_BB" ]; then
    SR_BB_APPLETS=$("$SR_BB" --list 2>/dev/null || true)
fi

sr_bb_has() {
    [ -n "$SR_BB" ] && [ -n "$SR_BB_APPLETS" ] || return 1
    case "
$SR_BB_APPLETS
" in
        *"
$1
"*) return 0 ;;
    esac
    return 1
}

sr_to_lower() {
    case "${1:-}" in
        *[A-Z]*) printf '%s' "$1" | tr '[:upper:]' '[:lower:]' ;;
        *) printf '%s' "${1:-}" ;;
    esac
}

sr_parse_bool() {
    _sr_bval=$(sr_to_lower "${1:-}")
    case "$_sr_bval" in
        true|1|yes|on) printf '%s\n' "true" ;;
        false|0|no|off) printf '%s\n' "false" ;;
        *) printf '%s\n' "${2:-false}" ;;
    esac
}

# Match Rust's unsigned decimal parser without overflowing shell arithmetic.
# Values read from existing files may have leading zeros or an explicit plus sign.
sr_parse_delay_ms() {
    _sr_dval=${1:-}
    case "$_sr_dval" in +*) _sr_dval=${_sr_dval#+} ;; esac
    case "$_sr_dval" in ''|*[!0-9]*) return 1 ;; esac
    _sr_dval=${_sr_dval#"${_sr_dval%%[!0]*}"}
    [ -n "$_sr_dval" ] || _sr_dval=0
    [ "${#_sr_dval}" -le 20 ] || return 1
    if [ "${#_sr_dval}" -eq 20 ]; then
        _sr_hi=${_sr_dval%??????????}
        _sr_lo=${_sr_dval#??????????}
        if [ "$_sr_hi" -gt 1844674407 ] || {
            [ "$_sr_hi" -eq 1844674407 ] && [ "$_sr_lo" -gt 3709551615 ];
        }; then
            return 1
        fi
    fi
    if [ "${#_sr_dval}" -gt 5 ]; then
        printf '30000\n'
    elif [ "$_sr_dval" -lt 100 ]; then
        printf '100\n'
    elif [ "$_sr_dval" -gt 30000 ]; then
        printf '30000\n'
    else
        printf '%s\n' "$_sr_dval"
    fi
}

sr_clamp_delay_ms() {
    sr_parse_delay_ms "${1:-}" || printf '%s\n' "${2:-800}"
}

sr_mktemp_file() {
    _sr_dir=$1
    _sr_prefix=$2
    if command -v mktemp >/dev/null 2>&1; then
        (umask 077 && mktemp "${_sr_dir}/${_sr_prefix}.XXXXXX" 2>/dev/null) && return 0
    fi
    _sr_i=0
    while [ "$_sr_i" -lt 16 ]; do
        _sr_cand="${_sr_dir}/${_sr_prefix}.$$.${_sr_i}"
        if (umask 077 && set -C && : > "$_sr_cand") 2>/dev/null; then
            printf '%s\n' "$_sr_cand"
            return 0
        fi
        _sr_i=$((_sr_i + 1))
    done
    return 1
}

sr_atomic_write_text() {
    _sr_dest=$1
    _sr_text=$2
    _sr_mode=${3:-600}
    [ ! -L "$_sr_dest" ] || return 1
    [ ! -e "$_sr_dest" ] || [ -f "$_sr_dest" ] || return 1
    _sr_dir=${_sr_dest%/*}
    [ "$_sr_dir" != "$_sr_dest" ] || _sr_dir=.
    _sr_base=${_sr_dest##*/}
    _sr_tmp=$(sr_mktemp_file "$_sr_dir" ".${_sr_base}.tmp") || return 1
    if [ -n "$_sr_text" ]; then
        printf '%s\n' "$_sr_text" > "$_sr_tmp" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    else
        : > "$_sr_tmp" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    fi
    chmod "$_sr_mode" "$_sr_tmp" 2>/dev/null || true
    [ ! -L "$_sr_dest" ] || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    mv -f "$_sr_tmp" "$_sr_dest" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
}

sr_atomic_copy_file() {
    _sr_src=$1
    _sr_dest=$2
    _sr_mode=${3:-600}
    [ -r "$_sr_src" ] || return 1
    [ ! -L "$_sr_dest" ] || return 1
    [ ! -e "$_sr_dest" ] || [ -f "$_sr_dest" ] || return 1
    _sr_dir=${_sr_dest%/*}
    [ "$_sr_dir" != "$_sr_dest" ] || _sr_dir=.
    _sr_base=${_sr_dest##*/}
    _sr_tmp=$(sr_mktemp_file "$_sr_dir" ".${_sr_base}.tmp") || return 1
    cp "$_sr_src" "$_sr_tmp" 2>/dev/null || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    chmod "$_sr_mode" "$_sr_tmp" 2>/dev/null || true
    [ ! -L "$_sr_dest" ] || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    mv -f "$_sr_tmp" "$_sr_dest" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
}

sr_ensure_state_dir() {
    [ ! -L "$STATE" ] || return 1
    if [ -e "$STATE" ] && [ ! -d "$STATE" ]; then
        return 1
    fi
    mkdir -p "$STATE" 2>/dev/null || return 1
    if [ -L "$STATE" ] || [ ! -d "$STATE" ]; then
        return 1
    fi
    chmod 700 "$STATE" 2>/dev/null || return 1

    _sr_init_missing=0
    for _sr_file in config.conf whitelist.txt blacklist.txt; do
        [ ! -L "$STATE/$_sr_file" ] || return 1
        [ ! -e "$STATE/$_sr_file" ] || [ -f "$STATE/$_sr_file" ] || return 1
        if [ -f "$STATE/$_sr_file" ]; then
            chmod 600 "$STATE/$_sr_file" 2>/dev/null || return 1
        else
            _sr_init_missing=1
        fi
    done
    [ "$_sr_init_missing" = 1 ] || return 0

    _sr_init_owns_lock=0
    if [ "$_SR_CTL_LOCK_HELD" != 1 ]; then
        sr_lock_acquire || return 1
        _sr_init_owns_lock=1
    fi
    _sr_init_status=0
    _sr_init_owns_lists_lock=0
    if [ ! -f "$STATE/whitelist.txt" ] || [ ! -f "$STATE/blacklist.txt" ]; then
        # Repairing a missing list is also a list write. A running daemon may
        # already hold a coherent pair read even though a file was moved away.
        if _sr_has_flock; then
            if [ "$_SR_LISTS_LOCK_HELD" != 1 ]; then
                if sr_lists_lock_acquire; then _sr_init_owns_lists_lock=1; else _sr_init_status=1; fi
            fi
        elif sr_daemon_alive; then
            _sr_init_status=1
        fi
        # Without FD flock, a stopped daemon can still be initialized safely:
        # the control lock prevents every supported startup until we finish.
    fi
    if [ "$_sr_init_status" = 0 ]; then
        for _sr_file in config.conf whitelist.txt blacklist.txt; do
            if [ -L "$STATE/$_sr_file" ] || { [ -e "$STATE/$_sr_file" ] && [ ! -f "$STATE/$_sr_file" ]; }; then
                _sr_init_status=1
                break
            fi
            # Recheck under the same lock used by user configuration updates.
            if [ ! -f "$STATE/$_sr_file" ]; then
                if [ -f "$MODDIR/defaults/$_sr_file" ]; then
                    sr_atomic_copy_file "$MODDIR/defaults/$_sr_file" "$STATE/$_sr_file" 600 || { _sr_init_status=1; break; }
                else
                    sr_atomic_write_text "$STATE/$_sr_file" "" 600 || { _sr_init_status=1; break; }
                fi
            fi
        done
    fi
    if [ "$_sr_init_owns_lists_lock" = 1 ]; then sr_lists_lock_release; fi
    if [ "$_sr_init_owns_lock" = 1 ]; then sr_lock_release; fi
    return "$_sr_init_status"
}

sr_detect_framework() {
    if [ -n "${APATCH:-}" ] || [ -n "${APATCH_VER_CODE:-}" ]; then
        printf '%s\n' "APatch"
    elif [ -n "${KSU:-}" ] || [ -n "${KSU_VER_CODE:-}" ]; then
        printf '%s\n' "KernelSU"
    elif [ -n "${MAGISK_VER_CODE:-}" ] || [ -n "${MAGISK_VER:-}" ]; then
        printf '%s\n' "Magisk"
    elif command -v apd >/dev/null 2>&1 || [ -x /data/adb/apd ]; then
        printf '%s\n' "APatch"
    elif command -v ksud >/dev/null 2>&1 || [ -x /data/adb/ksud ]; then
        printf '%s\n' "KernelSU"
    elif command -v magisk >/dev/null 2>&1 || [ -x /data/adb/magisk/magisk32 ] || [ -x /data/adb/magisk/magisk64 ]; then
        printf '%s\n' "Magisk"
    elif [ -d /data/adb/ap ]; then
        printf '%s\n' "APatch"
    elif [ -d /data/adb/ksu ]; then
        printf '%s\n' "KernelSU"
    elif [ -d /data/adb/magisk ]; then
        printf '%s\n' "Magisk"
    else
        printf '%s\n' "Generic"
    fi
}

sr_valid_pkg() {
    case "${1:-}" in
        ""|*[!A-Za-z0-9_.]*|.*|*.|*..*) return 1 ;;
    esac
    [ "${#1}" -le 255 ] || return 1
    case "$1" in
        *.*)
            _sr_old_ifs=$IFS
            IFS=.
            # shellcheck disable=SC2086
            set -- $1
            IFS=$_sr_old_ifs
            [ "$#" -ge 2 ] || return 1
            for _sr_seg in "$@"; do
                case "$_sr_seg" in
                    [A-Za-z]*) : ;;
                    *) return 1 ;;
                esac
            done
            return 0
            ;;
        *)
            return 1
            ;;
    esac
}

# Root manager BusyBox and Android/host timeout support this common invocation.
# If the capability is missing, fail rather than leave a bridge request hanging.
sr_run_query() {
    _sr_query_limit=$1
    shift
    if sr_bb_has timeout; then
        "$SR_BB" timeout -k 1 "$_sr_query_limit" "$@"
    elif command -v timeout >/dev/null 2>&1; then
        timeout -k 1 "$_sr_query_limit" "$@"
    else
        return 127
    fi
}

sr_detect_hidden_magisk() {
    if [ "$_SR_HIDDEN_MAGISK_DONE" = "0" ]; then
        _SR_HIDDEN_MAGISK_DONE=1
        _SR_HIDDEN_MAGISK=""
        if command -v "$MAGISK_CMD" >/dev/null 2>&1; then
            if _sr_mraw=$(sr_run_query 4 "$MAGISK_CMD" --sqlite "SELECT value FROM strings WHERE key='requester'" 2>/dev/null); then
                _sr_mraw=$(printf '%s\n' "$_sr_mraw" | head -n 1 | tr -d '\r')
                _sr_mraw=${_sr_mraw#value=}
                if sr_valid_pkg "$_sr_mraw"; then
                    _SR_HIDDEN_MAGISK=$_sr_mraw
                fi
            else
                _SR_HIDDEN_MAGISK_FAILED=1
            fi
        fi
    fi
    [ "$_SR_HIDDEN_MAGISK_FAILED" = 0 ] || return 2
    [ -n "$_SR_HIDDEN_MAGISK" ] || return 1
    printf '%s\n' "$_SR_HIDDEN_MAGISK"
}

sr_is_core_protected() {
    _sr_chk=${1:-}
    case "$_sr_chk" in
        android|\
        com.android.systemui|\
        com.android.phone|\
        com.android.settings|\
        com.google.android.gms|\
        com.android.shell|\
        com.android.nfc|\
        com.android.bluetooth|\
        com.android.se|\
        com.android.networkstack|\
        com.android.permissioncontroller|\
        com.google.android.permissioncontroller|\
        com.android.packageinstaller|\
        com.google.android.packageinstaller|\
        com.topjohnwu.magisk|\
        io.github.vvb2060.magisk|\
        io.github.huskydg.magisk|\
        me.weishu.kernelsu|\
        com.rifsxd.ksunext|\
        com.sukisu.ultra|\
        com.resukisu.ultra|\
        com.resukisu.resukisu|\
        me.bmax.apatch|\
        com.dergoogler.mmrl|\
        com.dergoogler.mmrl.wx|\
        io.github.a13e300.ksuwebui|\
        org.lsposed.manager|\
        com.android.providers.*|\
        com.android.server.*|\
        com.android.internal.*|\
        com.google.android.providers.*)
            return 0
            ;;
    esac
    # Keep the request-local cache in this shell. Command substitution here
    # would fork once for every ordinary package emitted by the apps endpoint.
    sr_detect_hidden_magisk >/dev/null 2>&1 || true
    [ -n "$_SR_HIDDEN_MAGISK" ] && [ "$_sr_chk" = "$_SR_HIDDEN_MAGISK" ] && return 0
    return 1
}

sr_read_pid() {
    if [ -L "$STATE" ] || [ -L "$STATE/swipereaper.pid" ] || [ ! -f "$STATE/swipereaper.pid" ] || [ ! -r "$STATE/swipereaper.pid" ]; then
        return 1
    fi
    _sr_pid=$(head -n 1 "$STATE/swipereaper.pid" 2>/dev/null | tr -d ' \t\r\n')
    case "$_sr_pid" in
        ""|*[!0-9]*) return 1 ;;
    esac
    [ "$_sr_pid" -gt 0 ] 2>/dev/null || return 1
    printf '%s\n' "$_sr_pid"
}

sr_pid_is_daemon() {
    _sr_chk_pid=$1
    case "$_sr_chk_pid" in ''|*[!0-9]*|0) return 1 ;; esac
    kill -0 "$_sr_chk_pid" 2>/dev/null || return 1
    if [ "${SWIPEREAPER_SKIP_PROC_CHECK:-0}" = "1" ]; then
        return 0
    fi
    _sr_exe=$(readlink "/proc/$_sr_chk_pid/exe" 2>/dev/null) || return 1
    case "$_sr_exe" in *' (deleted)') _sr_exe=${_sr_exe%' (deleted)'} ;; esac
    _sr_expected=$(readlink -f "$DAEMON_BIN" 2>/dev/null) || return 1
    [ -n "$_sr_expected" ] && [ "$_sr_exe" = "$_sr_expected" ]
}

sr_daemon_alive() {
    _sr_pid=$(sr_read_pid) || return 1
    sr_pid_is_daemon "$_sr_pid"
}

sr_signal_daemon() {
    _sr_sig=$1
    _sr_pid=$(sr_read_pid) || return 1
    sr_pid_is_daemon "$_sr_pid" || return 1
    kill -s "$_sr_sig" "$_sr_pid" 2>/dev/null || kill "-$_sr_sig" "$_sr_pid" 2>/dev/null
}

sr_sleep_tick() {
    if sr_bb_has usleep && "$SR_BB" usleep 100000 2>/dev/null; then
        return 0
    fi
    if sleep 0.1 2>/dev/null; then
        return 0
    fi
    sleep 1
    return 1
}

sr_start_daemon_bg() {
    [ -x "$DAEMON_BIN" ] || return 1
    if sr_daemon_alive; then
        return 0
    fi
    if sr_bb_has setsid; then
        "$SR_BB" setsid "$DAEMON_BIN" --config-dir "$STATE" </dev/null >/dev/null 2>&1 3>&- 4>&- 5>&- 6>&- 7>&- 8>&- 9>&- &
    elif command -v setsid >/dev/null 2>&1; then
        setsid "$DAEMON_BIN" --config-dir "$STATE" </dev/null >/dev/null 2>&1 3>&- 4>&- 5>&- 6>&- 7>&- 8>&- 9>&- &
    elif command -v nohup >/dev/null 2>&1; then
        nohup "$DAEMON_BIN" --config-dir "$STATE" </dev/null >/dev/null 2>&1 3>&- 4>&- 5>&- 6>&- 7>&- 8>&- 9>&- &
    else
        "$DAEMON_BIN" --config-dir "$STATE" </dev/null >/dev/null 2>&1 3>&- 4>&- 5>&- 6>&- 7>&- 8>&- 9>&- &
    fi
    _sr_wait=0
    while [ "$_sr_wait" -lt 25 ]; do
        if sr_daemon_alive; then
            return 0
        fi
        if sr_sleep_tick; then
            _sr_wait=$((_sr_wait + 1))
        else
            _sr_wait=$((_sr_wait + 10))
        fi
    done
    return 1
}

sr_stop_daemon() {
    [ ! -L "$STATE" ] || return 1
    _sr_pid=$(sr_read_pid) || {
        rm -f "$STATE/swipereaper.pid"
        return 0
    }
    if ! sr_pid_is_daemon "$_sr_pid"; then
        rm -f "$STATE/swipereaper.pid"
        return 0
    fi
    kill -TERM "$_sr_pid" 2>/dev/null || true
    _sr_wait=0
    while [ "$_sr_wait" -lt 30 ]; do
        if ! sr_pid_is_daemon "$_sr_pid"; then
            rm -f "$STATE/swipereaper.pid"
            return 0
        fi
        if sr_sleep_tick; then
            _sr_wait=$((_sr_wait + 1))
        else
            _sr_wait=$((_sr_wait + 10))
        fi
    done
    # Revalidate the executable before escalating; a stale/reused PID is not ours.
    if sr_pid_is_daemon "$_sr_pid"; then
        kill -KILL "$_sr_pid" 2>/dev/null || return 1
        _sr_wait=0
        while [ "$_sr_wait" -lt 10 ] && sr_pid_is_daemon "$_sr_pid"; do
            if sr_sleep_tick; then
                _sr_wait=$((_sr_wait + 1))
            else
                _sr_wait=$((_sr_wait + 10))
            fi
        done
        sr_pid_is_daemon "$_sr_pid" && return 1
    fi
    rm -f "$STATE/swipereaper.pid"
    return 0
}

# mksh marks descriptors opened by `exec N>file` close-on-exec. Re-export only
# the requested lock descriptor on the actual external command; a redirection
# on a shell-function call does not make its child commands inherit that fd.
_sr_flock_exec() {
    _sr_flock_exec_fd=$1
    shift
    case "$_sr_flock_exec_fd" in
        7) "$@" 7>&7 ;;
        8) "$@" 8>&8 ;;
        9) "$@" 9>&9 ;;
        *) return 2 ;;
    esac
}

_sr_probe_flock() (
    umask 077
    _sr_probe_dir=$(mktemp -d "$STATE/.flock-probe.XXXXXX" 2>/dev/null) || exit 1
    trap 'rm -rf "$_sr_probe_dir"' EXIT
    trap 'exit 1' INT TERM HUP
    cd "$_sr_probe_dir" || exit 1
    exec 9>>probe || exit 1
    _sr_flock_exec 9 "$@" -x -n 9 >/dev/null 2>&1 || exit 1
    # A second open file description must fail to acquire the same lock. This
    # rejects commands that accept the syntax but treat 9 as a pathname/no-op.
    if (exec 9>&-; exec 9>>probe; _sr_flock_exec 9 "$@" -x -n 9 >/dev/null 2>&1); then
        exit 1
    fi
    _sr_flock_exec 9 "$@" -u 9 >/dev/null 2>&1
)

_sr_has_flock() {
    [ "${SWIPEREAPER_DISABLE_FLOCK:-0}" != "1" ] || return 1
    if [ "$_SR_FLOCK_CHECKED" = "1" ]; then
        [ -n "$_SR_FLOCK_IMPL" ]
        return $?
    fi
    _SR_FLOCK_CHECKED=1
    if sr_bb_has flock && _sr_probe_flock "$SR_BB" flock; then
        _SR_FLOCK_IMPL=busybox
        return 0
    fi
    _SR_FLOCK_BIN=$(command -v flock 2>/dev/null || true)
    if [ -n "$_SR_FLOCK_BIN" ] && _sr_probe_flock "$_SR_FLOCK_BIN"; then
        _SR_FLOCK_IMPL=standalone
        return 0
    fi
    return 1
}

_sr_run_flock() {
    _sr_has_flock || return 127
    _sr_flock_target=
    for _sr_flock_arg in "$@"; do _sr_flock_target=$_sr_flock_arg; done
    case "$_SR_FLOCK_IMPL" in
        busybox) _sr_flock_exec "$_sr_flock_target" "$SR_BB" flock "$@" ;;
        standalone) _sr_flock_exec "$_sr_flock_target" "$_SR_FLOCK_BIN" "$@" ;;
        *) return 127 ;;
    esac
}

_sr_lock_cleanup_trap() {
    sr_lock_release
    sr_io_lock_release
}

_sr_lock_signal_trap() {
    sr_lock_release
    sr_io_lock_release
    trap - EXIT INT TERM HUP
    exit 1
}

_sr_install_lock_traps() {
    trap '_sr_lock_cleanup_trap' EXIT
    trap '_sr_lock_signal_trap' INT TERM HUP
}

_sr_write_lock_pid() {
    _sr_ldir=$1
    _sr_ptmp=$(sr_mktemp_file "$_sr_ldir" ".pid") || return 1
    printf '%s\n' "$_SR_CTL_LOCK_OWNER" > "$_sr_ptmp" || { rm -f "$_sr_ptmp" 2>/dev/null || true; return 1; }
    mv -f "$_sr_ptmp" "$_sr_ldir/pid" || { rm -f "$_sr_ptmp" 2>/dev/null || true; return 1; }
}

# Acquire only the control lock. Teardown must be able to stop the daemon even
# when a damaged policy journal cannot be restored; ordinary callers use the
# recovering wrapper below.
sr_control_lock_acquire() {
    _sr_install_lock_traps
    # $$ is the parent shell PID inside POSIX asynchronous/subshell blocks.
    # The builtin opens procfs in this process, before any external helper runs.
    read -r _SR_CTL_LOCK_OWNER _sr_proc_rest < /proc/self/stat || return 1
    case "$_SR_CTL_LOCK_OWNER" in ''|*[!0-9]*|0) return 1 ;; esac
    if _sr_has_flock; then
        _sr_flock_file="$STATE/.ctl.lock.flock"
        [ ! -L "$_sr_flock_file" ] || return 1
        _sr_old_umask=$(umask)
        umask 077
        exec 9>>"$_sr_flock_file" || { umask "$_sr_old_umask"; return 1; }
        umask "$_sr_old_umask"
        _sr_tries=0
        while ! _sr_run_flock -x -n 9 2>/dev/null; do
            if [ "$_sr_tries" -ge 30 ]; then
                exec 9>&- 2>/dev/null || true
                return 1
            fi
            if sr_sleep_tick; then
                _sr_tries=$((_sr_tries + 1))
            else
                _sr_tries=$((_sr_tries + 10))
            fi
        done
        _SR_LOCK_MODE="flock"
        _SR_CTL_LOCK_HELD=1
        return 0
    fi

    _sr_lock_dir="$STATE/.ctl.lock"
    _sr_reap_dir="$STATE/.ctl.lock.reap"
    _sr_tries=0
    while :; do
        [ ! -L "$_sr_lock_dir" ] || return 1
        if mkdir "$_sr_lock_dir" 2>/dev/null; then
            if _sr_write_lock_pid "$_sr_lock_dir"; then
                _SR_LOCK_MODE="mkdir"
                _SR_CTL_LOCK_HELD=1
                return 0
            fi
            rm -rf "$_sr_lock_dir" 2>/dev/null || true
            return 1
        fi

        if [ -f "$_sr_lock_dir/pid" ] && [ ! -L "$_sr_lock_dir/pid" ]; then
            _sr_owner=$(tr -d ' \t\r\n' < "$_sr_lock_dir/pid" 2>/dev/null || true)
            _sr_stale=0
            case "$_sr_owner" in
                ''|*[!0-9]*|0) : ;;
                *) kill -0 "$_sr_owner" 2>/dev/null || _sr_stale=1 ;;
            esac
            if [ "$_sr_stale" = 1 ] && mkdir "$_sr_reap_dir" 2>/dev/null; then
                _SR_REAPER_HELD=1
                if [ -f "$_sr_lock_dir/pid" ] && [ ! -L "$_sr_lock_dir/pid" ]; then
                    _sr_owner2=$(tr -d ' \t\r\n' < "$_sr_lock_dir/pid" 2>/dev/null || true)
                    if [ "$_sr_owner2" = "$_sr_owner" ] && ! kill -0 "$_sr_owner2" 2>/dev/null; then
                        rm -rf "$_sr_lock_dir" 2>/dev/null || true
                    fi
                fi
                rmdir "$_sr_reap_dir" 2>/dev/null || true
                _SR_REAPER_HELD=0
                if [ ! -e "$_sr_lock_dir" ]; then continue; fi
            fi
        fi
        # An empty/unpublished owner can be a live process delayed after mkdir.
        # Age alone cannot justify removing either the lock or its reaper marker.
        if [ "$_sr_tries" -ge 30 ]; then
            return 1
        fi
        if sr_sleep_tick; then
            _sr_tries=$((_sr_tries + 1))
        else
            _sr_tries=$((_sr_tries + 10))
        fi
    done
}

sr_lock_acquire() {
    sr_control_lock_acquire || return $?
    if ! sr_recover_lists_transaction; then
        _SR_LISTS_RECOVERY_FAILED=1
        sr_lock_release
        return 2
    fi
}

sr_lock_release() {
    sr_lists_lock_release
    if [ "$_SR_REAPER_HELD" = 1 ]; then
        rmdir "$STATE/.ctl.lock.reap" 2>/dev/null || true
        _SR_REAPER_HELD=0
    fi
    [ "$_SR_CTL_LOCK_HELD" = "1" ] || return 0
    if [ "$_SR_LOCK_MODE" = "flock" ]; then
        _sr_run_flock -u 9 2>/dev/null || true
        exec 9>&- 2>/dev/null || true
    elif [ "$_SR_LOCK_MODE" = "mkdir" ]; then
        _sr_lock_dir="$STATE/.ctl.lock"
        if [ -r "$_sr_lock_dir/pid" ] && [ ! -L "$_sr_lock_dir/pid" ]; then
            _sr_holder=$(tr -d ' \t\r\n' < "$_sr_lock_dir/pid" 2>/dev/null || true)
            if [ "$_sr_holder" = "$_SR_CTL_LOCK_OWNER" ]; then
                rm -rf "$_sr_lock_dir" 2>/dev/null || true
            fi
        fi
    fi
    _SR_CTL_LOCK_HELD=0
    _SR_LOCK_MODE=""
}

sr_io_lock_acquire() {
    _sr_has_flock || return 1
    _sr_install_lock_traps
    _sr_io_file="$STATE/io.lock"
    [ ! -L "$_sr_io_file" ] || return 1
    _sr_old_umask=$(umask)
    umask 077
    exec 8>>"$_sr_io_file" || { umask "$_sr_old_umask"; return 1; }
    umask "$_sr_old_umask"
    _sr_tries=0
    while ! _sr_run_flock -x -n 8 2>/dev/null; do
        if [ "$_sr_tries" -ge 30 ]; then
            exec 8>&- 2>/dev/null || true
            return 1
        fi
        if sr_sleep_tick; then
            _sr_tries=$((_sr_tries + 1))
        else
            _sr_tries=$((_sr_tries + 10))
        fi
    done
    _SR_IO_LOCK_HELD=1
    return 0
}

sr_io_lock_release() {
    [ "$_SR_IO_LOCK_HELD" = "1" ] || return 0
    _sr_run_flock -u 8 2>/dev/null || true
    exec 8>&- 2>/dev/null || true
    _SR_IO_LOCK_HELD=0
}

sr_json_quote() {
    _sr_s=$1
    case "$_sr_s" in
        *[\"\\]*|*[[:cntrl:]]*)
            _sr_s=$(printf '%s' "$_sr_s" | tr '\r\n\t' '   ' | tr -d '\000-\010\013\014\016-\037\177' | sed 's/\\/\\\\/g; s/"/\\"/g')
            ;;
    esac
    printf '"%s"' "$_sr_s"
}

sr_json_unescape() {
    _sr_rest=${1:-}
    case "$_sr_rest" in
        *\\*) : ;;
        *)
            printf '%s' "$_sr_rest"
            return 0
            ;;
    esac
    _sr_out=""
    while :; do
        case "$_sr_rest" in
            *\\*)
                _sr_pre=${_sr_rest%%\\*}
                _sr_out="${_sr_out}${_sr_pre}"
                _sr_after=${_sr_rest#*\\}
                [ -n "$_sr_after" ] || break
                case "$_sr_after" in
                    \"*) _sr_out="${_sr_out}\""; _sr_rest=${_sr_after#\"} ;;
                    \\*) _sr_out="${_sr_out}\\"; _sr_rest=${_sr_after#\\} ;;
                    /*)  _sr_out="${_sr_out}/";  _sr_rest=${_sr_after#/} ;;
                    n*)  _sr_out="${_sr_out} ";  _sr_rest=${_sr_after#n} ;;
                    r*)  _sr_out="${_sr_out} ";  _sr_rest=${_sr_after#r} ;;
                    t*)  _sr_out="${_sr_out} ";  _sr_rest=${_sr_after#t} ;;
                    b*|f*) _sr_rest=${_sr_after#?} ;;
                    u????*)
                        _sr_rest=${_sr_after#?????}
                        _sr_out="${_sr_out} "
                        ;;
                    *)
                        _sr_rest=${_sr_after#?}
                        ;;
                esac
                ;;
            *)
                _sr_out="${_sr_out}${_sr_rest}"
                break
                ;;
        esac
    done
    printf '%s' "$_sr_out"
}

# The batch bridge has a fixed six-value schema; all values are canonical.
sr_valid_config_values() {
    [ "$#" -eq 6 ] || return 1
    case "$1" in whitelist|blacklist) : ;; *) return 1 ;; esac
    case "$2" in ''|*[!0-9]*|0*) return 1 ;; esac
    [ "${#2}" -ge 3 ] && [ "${#2}" -le 5 ] || return 1
    [ "$2" -ge 100 ] && [ "$2" -le 30000 ] || return 1
    for _sr_bool in "$3" "$4" "$5"; do
        case "$_sr_bool" in true|false) : ;; *) return 1 ;; esac
    done
    case "$6" in warn|info|debug) : ;; *) return 1 ;; esac
}

sr_valid_config_revision() (
    [ "$#" -eq 1 ] && [ "${#1}" -le 64 ] || exit 1
    _sr_revision=$1
    case "$_sr_revision" in *[!a-z0-9:]*|'' ) exit 1 ;; esac
    case "$_sr_revision" in v1:*) _sr_revision_values=${_sr_revision#v1:} ;; *) exit 1 ;; esac
    IFS=:
    set -f
    # Intentional splitting of the bounded, character-validated tuple only.
    # shellcheck disable=SC2086
    set -- $_sr_revision_values
    sr_valid_config_values "$@" || exit 1
    [ "$_sr_revision" = "v1:$1:$2:$3:$4:$5:$6" ]
)

sr_set_config_snapshot() {
    _SR_CONFIG_MODE=$1
    _SR_CONFIG_DELAY=$2
    _SR_CONFIG_AUDIO=$3
    _SR_CONFIG_SYSTEM=$4
    _SR_CONFIG_PURGE=$5
    _SR_CONFIG_LOG=$6
}

sr_config_revision() {
    printf 'v1:%s:%s:%s:%s:%s:%s' "$_SR_CONFIG_MODE" "$_SR_CONFIG_DELAY" \
        "$_SR_CONFIG_AUDIO" "$_SR_CONFIG_SYSTEM" "$_SR_CONFIG_PURGE" "$_SR_CONFIG_LOG"
}

# Rust str::trim uses Unicode White_Space. Match those exact UTF-8 sequences
# instead of locale-sensitive [:space:] (which differs across Android shells).
sr_trim_config_space() {
    if [ "${_SR_CONFIG_SPACE_READY:-0}" != 1 ]; then
        _SR_CONFIG_ASCII_SPACE=$(printf ' \t\r\n\v\f')
        _SR_CONFIG_UNICODE_SPACE=$(printf '\302\205 \302\240 \341\232\200 \342\200\200 \342\200\201 \342\200\202 \342\200\203 \342\200\204 \342\200\205 \342\200\206 \342\200\207 \342\200\210 \342\200\211 \342\200\212 \342\200\250 \342\200\251 \342\200\257 \342\201\237 \343\200\200')
        _SR_CONFIG_SPACE_READY=1
    fi
    _sr_trimmed=$1
    _sr_space_old_ifs=$IFS
    IFS=' '
    while :; do
        _sr_space_before=$_sr_trimmed
        _sr_trimmed=${_sr_trimmed#"${_sr_trimmed%%[!"$_SR_CONFIG_ASCII_SPACE"]*}"}
        _sr_trimmed=${_sr_trimmed%"${_sr_trimmed##*[!"$_SR_CONFIG_ASCII_SPACE"]}"}
        # Deliberate splitting of the constant space-separated character list.
        # shellcheck disable=SC2086
        for _sr_space in $_SR_CONFIG_UNICODE_SPACE; do
            _sr_trimmed=${_sr_trimmed#"$_sr_space"}
            _sr_trimmed=${_sr_trimmed%"$_sr_space"}
        done
        [ "$_sr_trimmed" != "$_sr_space_before" ] || break
    done
    IFS=$_sr_space_old_ifs
}

# Read the file once before shell read/command substitution can discard NULs.
# A byte-oriented POSIX sed state machine accepts complete UTF-8 codepoints.
# Prefix valid lines so a terminal error marker cannot be confused with content.
sr_read_utf8_source() {
    _sr_conf=$1
    [ -f "$_sr_conf" ] && [ -r "$_sr_conf" ] \
        && [ ! -L "$_sr_conf" ] || return 1
    _sr_utf8_script=$(printf 'h\n:valid\ns/^[\001-\177][\001-\177]*//\nt valid\ns/^[\302-\337][\200-\277]//\nt valid\ns/^\340[\240-\277][\200-\277]//\nt valid\ns/^[\341-\354\356-\357][\200-\277][\200-\277]//\nt valid\ns/^\355[\200-\237][\200-\277]//\nt valid\ns/^\360[\220-\277][\200-\277][\200-\277]//\nt valid\ns/^[\361-\363][\200-\277][\200-\277][\200-\277]//\nt valid\ns/^\364[\200-\217][\200-\277][\200-\277]//\nt valid\n/^$/ {\ng\ns/^/V/\np\nb\n}\ns/.*/E/\np\nq\n')
    _SR_UTF8_SOURCE=$(
        { LC_ALL=C tr '\000' '\377' < "$_sr_conf" || printf '\377'; } \
            | LC_ALL=C sed -n "$_sr_utf8_script"
    ) || return 1
    _sr_source_newline='
'
    case "$_SR_UTF8_SOURCE" in
        E|*"$_sr_source_newline"E) return 1 ;;
    esac
}

sr_read_config_source() {
    sr_read_utf8_source "$STATE/config.conf" || return 1
    [ -n "$_SR_UTF8_SOURCE" ] || return 1
    _SR_CONFIG_SOURCE=$_SR_UTF8_SOURCE
}

# One open/read produces both the status values and their semantic CAS revision.
# Preserve the same last-valid-value compatibility rules as Rust and legacy reads.
sr_read_config_snapshot() {
    sr_read_config_source || return 1
    sr_set_config_snapshot whitelist 800 true false false info
    while IFS= read -r _sr_source_line; do
        sr_trim_config_space "${_sr_source_line#V}"
        _sr_line=$_sr_trimmed
        case "$_sr_line" in
            ""|\#*) continue ;;
            *=*) : ;;
            *) continue ;;
        esac
        sr_trim_config_space "${_sr_line%%=*}"
        _sr_key=$_sr_trimmed
        sr_trim_config_space "${_sr_line#*=}"
        _sr_val=$_sr_trimmed
        case "$_sr_val" in
            \"*\") _sr_val=${_sr_val#\"}; _sr_val=${_sr_val%\"} ;;
            \'*\') _sr_val=${_sr_val#\'}; _sr_val=${_sr_val%\'} ;;
        esac
        case "$_sr_key" in
            MODE)
                _sr_val=$(sr_to_lower "$_sr_val")
                case "$_sr_val" in whitelist|blacklist) _SR_CONFIG_MODE=$_sr_val ;; esac
                ;;
            DELAY_MS)
                if _sr_val=$(sr_parse_delay_ms "$_sr_val"); then _SR_CONFIG_DELAY=$_sr_val; fi
                ;;
            SKIP_ACTIVE_AUDIO|ALLOW_SYSTEM_APPS|PURGE_ON_UNINSTALL)
                sr_trim_config_space "$_sr_val"
                _sr_val=$(sr_to_lower "$_sr_trimmed")
                case "$_sr_val" in
                    true|1|yes|on) _sr_val=true ;;
                    false|0|no|off) _sr_val=false ;;
                    *) continue ;;
                esac
                case "$_sr_key" in
                    SKIP_ACTIVE_AUDIO) _SR_CONFIG_AUDIO=$_sr_val ;;
                    ALLOW_SYSTEM_APPS) _SR_CONFIG_SYSTEM=$_sr_val ;;
                    PURGE_ON_UNINSTALL) _SR_CONFIG_PURGE=$_sr_val ;;
                esac
                ;;
            LOG_LEVEL)
                _sr_val=$(sr_to_lower "$_sr_val")
                case "$_sr_val" in
                    warning) _SR_CONFIG_LOG=warn ;;
                    warn|info|debug) _SR_CONFIG_LOG=$_sr_val ;;
                esac
                ;;
        esac
    done <<EOF
$_SR_CONFIG_SOURCE
EOF
}

_sr_emit_config_line() {
    case "$1" in
        MODE) printf 'MODE=%s\n' "$_SR_CONFIG_MODE" ;;
        DELAY_MS) printf 'DELAY_MS=%s\n' "$_SR_CONFIG_DELAY" ;;
        SKIP_ACTIVE_AUDIO) printf 'SKIP_ACTIVE_AUDIO=%s\n' "$_SR_CONFIG_AUDIO" ;;
        ALLOW_SYSTEM_APPS) printf 'ALLOW_SYSTEM_APPS=%s\n' "$_SR_CONFIG_SYSTEM" ;;
        PURGE_ON_UNINSTALL) printf 'PURGE_ON_UNINSTALL=%s\n' "$_SR_CONFIG_PURGE" ;;
        LOG_LEVEL) printf 'LOG_LEVEL=%s\n' "$_SR_CONFIG_LOG" ;;
        *) return 1 ;;
    esac
}

_sr_render_config_snapshot() {
    _sr_seen_keys='|'
    _sr_cr=$(printf '\r')
    while IFS= read -r _sr_source_line; do
        _sr_raw=${_sr_source_line#V}
        _sr_clean=${_sr_raw%"$_sr_cr"}
        sr_trim_config_space "$_sr_clean"
        _sr_line=$_sr_trimmed
        _sr_key=''
        case "$_sr_line" in
            ""|\#*) : ;;
            *=*)
                sr_trim_config_space "${_sr_line%%=*}"
                _sr_key=$_sr_trimmed
                ;;
        esac
        case "$_sr_key" in
            MODE|DELAY_MS|SKIP_ACTIVE_AUDIO|ALLOW_SYSTEM_APPS|PURGE_ON_UNINSTALL|LOG_LEVEL)
                case "$_sr_seen_keys" in
                    *"|$_sr_key|"*) : ;;
                    *)
                        _sr_emit_config_line "$_sr_key" || return 1
                        _sr_seen_keys="$_sr_seen_keys$_sr_key|"
                        ;;
                esac
                ;;
            *) printf '%s\n' "$_sr_clean" || return 1 ;;
        esac
    done <<EOF
$_SR_CONFIG_SOURCE
EOF
    for _sr_key in MODE DELAY_MS SKIP_ACTIVE_AUDIO ALLOW_SYSTEM_APPS PURGE_ON_UNINSTALL LOG_LEVEL; do
        case "$_sr_seen_keys" in
            *"|$_sr_key|"*) : ;;
            *) _sr_emit_config_line "$_sr_key" || return 1 ;;
        esac
    done
}

sr_write_config_snapshot() {
    [ "$_SR_CTL_LOCK_HELD" = 1 ] || return 1
    _sr_conf="$STATE/config.conf"
    [ -f "$_sr_conf" ] && [ -r "$_sr_conf" ] && [ ! -L "$_sr_conf" ] || return 1
    _sr_tmp=$(sr_mktemp_file "$STATE" ".config.conf.tmp") || return 1
    if ! _sr_render_config_snapshot > "$_sr_tmp" || ! chmod 600 "$_sr_tmp"; then
        rm -f "$_sr_tmp" 2>/dev/null || true
        return 1
    fi
    if [ -L "$_sr_conf" ] || ! mv -f "$_sr_tmp" "$_sr_conf"; then
        rm -f "$_sr_tmp" 2>/dev/null || true
        return 1
    fi
}

sr_read_config_val() {
    _sr_key=$1
    _sr_def=$2
    if ! sr_read_config_source; then
        printf '%s\n' "$_sr_def"
        return 0
    fi
    _sr_found_val=""
    while IFS= read -r _sr_source_line; do
        sr_trim_config_space "${_sr_source_line#V}"
        _sr_line=$_sr_trimmed
        case "$_sr_line" in
            ""|\#*) continue ;;
            *=*) : ;;
            *) continue ;;
        esac
        sr_trim_config_space "${_sr_line%%=*}"
        _sr_k=$_sr_trimmed
        [ "$_sr_k" = "$_sr_key" ] || continue
        sr_trim_config_space "${_sr_line#*=}"
        _sr_val=$_sr_trimmed
        case "$_sr_val" in
            \"*\") _sr_val=${_sr_val#\"}; _sr_val=${_sr_val%\"} ;;
            \'*\') _sr_val=${_sr_val#\'}; _sr_val=${_sr_val%\'} ;;
        esac
        # Like parse_config_str, keep the last valid value, not the last line.
        case "$_sr_key" in
            MODE)
                _sr_val=$(sr_to_lower "$_sr_val")
                case "$_sr_val" in whitelist|blacklist) : ;; *) continue ;; esac
                ;;
            DELAY_MS)
                _sr_val=$(sr_parse_delay_ms "$_sr_val") || continue
                ;;
            SKIP_ACTIVE_AUDIO|ALLOW_SYSTEM_APPS|PURGE_ON_UNINSTALL)
                sr_trim_config_space "$_sr_val"
                _sr_val=$(sr_to_lower "$_sr_trimmed")
                case "$_sr_val" in
                    true|1|yes|on) _sr_val=true ;;
                    false|0|no|off) _sr_val=false ;;
                    *) continue ;;
                esac
                ;;
            LOG_LEVEL)
                _sr_val=$(sr_to_lower "$_sr_val")
                case "$_sr_val" in
                    warning) _sr_val=warn ;;
                    warn|info|debug) : ;;
                    *) continue ;;
                esac
                ;;
        esac
        if [ -n "$_sr_val" ]; then
            _sr_found_val=$_sr_val
        fi
    done <<EOF
$_SR_CONFIG_SOURCE
EOF
    if [ -n "$_sr_found_val" ]; then
        printf '%s\n' "$_sr_found_val"
    else
        printf '%s\n' "$_sr_def"
    fi
}

sr_write_config_val() {
    _sr_key=$1
    _sr_val=$2
    sr_read_config_source || return 1
    _sr_tmp=$(sr_mktemp_file "$STATE" ".config.conf.tmp") || return 1
    _sr_cr=$(printf '\r')
    _sr_found=0
    while IFS= read -r _sr_source_line; do
        _sr_raw=${_sr_source_line#V}
        _sr_clean=${_sr_raw%"$_sr_cr"}
        sr_trim_config_space "$_sr_clean"
        _sr_line=$_sr_trimmed
        _sr_match=0
        case "$_sr_line" in
            ""|\#*) : ;;
            *=*)
                sr_trim_config_space "${_sr_line%%=*}"
                _sr_k=$_sr_trimmed
                [ "$_sr_k" = "$_sr_key" ] && _sr_match=1
                ;;
        esac
        if [ "$_sr_match" = "1" ]; then
            if [ "$_sr_found" = "0" ]; then
                printf '%s=%s\n' "$_sr_key" "$_sr_val" >> "$_sr_tmp" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
                _sr_found=1
            fi
        else
            printf '%s\n' "$_sr_clean" >> "$_sr_tmp" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
        fi
    done <<EOF
$_SR_CONFIG_SOURCE
EOF
    if [ "$_sr_found" = "0" ]; then
        printf '%s=%s\n' "$_sr_key" "$_sr_val" >> "$_sr_tmp" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    fi
    chmod 600 "$_sr_tmp" 2>/dev/null || true
    [ ! -L "$_sr_conf" ] || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    mv -f "$_sr_tmp" "$_sr_conf" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
}

# CSV is the bounded, canonical wire format for a complete list snapshot.
# ASCII package names cannot contain commas, whitespace, or shell punctuation.
sr_valid_list_csv() {
    [ "${#1}" -le 16384 ] || return 1
    [ -n "$1" ] || return 0
    case "$1" in ,*|*,|*,,*|*[!A-Za-z0-9_.,]*) return 1 ;; esac
    _sr_csv_rest=$1
    _sr_csv_count=0
    while [ -n "$_sr_csv_rest" ]; do
        case "$_sr_csv_rest" in
            *,*) _sr_csv_pkg=${_sr_csv_rest%%,*}; _sr_csv_rest=${_sr_csv_rest#*,} ;;
            *) _sr_csv_pkg=$_sr_csv_rest; _sr_csv_rest='' ;;
        esac
        sr_valid_pkg "$_sr_csv_pkg" || return 1
        _sr_csv_count=$((_sr_csv_count + 1))
        [ "$_sr_csv_count" -le 1024 ] || return 1
    done
    _sr_csv_sorted=$(printf '%s' "$1" | tr ',' '\n' | LC_ALL=C sort -u) || return 1
    _sr_csv_sorted=$(printf '%s' "$_sr_csv_sorted" | tr '\n' ',') || return 1
    [ "$_sr_csv_sorted" = "$1" ]
}

# Reject damaged UTF-8/partial reads; trim exactly the same Unicode spaces as Rust.
# Empty source is an intentional empty list, and comments are not list entries.
sr_read_list_csv() {
    sr_read_utf8_source "$1" || return 1
    _sr_csv_lines=$(
        while IFS= read -r _sr_csv_line; do
            _sr_csv_line=${_sr_csv_line#V}
            sr_trim_config_space "${_sr_csv_line%%#*}"
            sr_valid_pkg "$_sr_trimmed" || continue
            printf '%s\n' "$_sr_trimmed"
        done <<EOF
$_SR_UTF8_SOURCE
EOF
    ) || return 1
    _sr_csv_lines=$(printf '%s\n' "$_sr_csv_lines" | LC_ALL=C sort -u) || return 1
    _SR_LIST_CSV=$(printf '%s' "$_sr_csv_lines" | tr '\n' ',') || return 1
}

sr_read_lists_snapshot() {
    sr_read_list_csv "$STATE/whitelist.txt" || return 1
    _SR_LIST_WHITE=$_SR_LIST_CSV
    sr_read_list_csv "$STATE/blacklist.txt" || return 1
    _SR_LIST_BLACK=$_SR_LIST_CSV
}

sr_list_entries() {
    sr_read_list_csv "$1" || return 1
    [ -n "$_SR_LIST_CSV" ] || return 0
    printf '%s\n' "$_SR_LIST_CSV" | tr ',' '\n'
}

sr_mktemp_lists_dir() {
    if command -v mktemp >/dev/null 2>&1; then
        (umask 077 && mktemp -d "$STATE/.lists.stage.XXXXXX" 2>/dev/null) && return 0
    fi
    _sr_tx_n=0
    while [ "$_sr_tx_n" -lt 16 ]; do
        _sr_tx_candidate="$STATE/.lists.stage.$$.$_sr_tx_n"
        if (umask 077 && mkdir "$_sr_tx_candidate") 2>/dev/null; then
            printf '%s\n' "$_sr_tx_candidate"
            return 0
        fi
        _sr_tx_n=$((_sr_tx_n + 1))
    done
    return 1
}

# A dedicated short-lived lock avoids a lifecycle deadlock: stop/restart holds
# .ctl.lock while waiting for the daemon, so daemon readers must never take it.
sr_lists_lock_acquire() {
    _sr_has_flock || return 1
    _sr_list_lock="$STATE/.lists.lock"
    [ ! -L "$_sr_list_lock" ] || return 1
    [ ! -e "$_sr_list_lock" ] || [ -f "$_sr_list_lock" ] || return 1
    _sr_list_umask=$(umask)
    umask 077
    exec 7>>"$_sr_list_lock" || { umask "$_sr_list_umask"; return 1; }
    umask "$_sr_list_umask"
    _sr_list_tries=0
    while ! _sr_run_flock -x -n 7 2>/dev/null; do
        if [ "$_sr_list_tries" -ge 30 ]; then
            exec 7>&- 2>/dev/null || true
            return 1
        fi
        if sr_sleep_tick; then
            _sr_list_tries=$((_sr_list_tries + 1))
        else
            _sr_list_tries=$((_sr_list_tries + 10))
        fi
    done
    _SR_LISTS_LOCK_HELD=1
}

sr_lists_lock_release() {
    [ "${_SR_LISTS_LOCK_HELD:-0}" = 1 ] || return 0
    _sr_run_flock -u 7 2>/dev/null || true
    exec 7>&- 2>/dev/null || true
    _SR_LISTS_LOCK_HELD=0
}

# Called after acquiring .ctl.lock, before any writer (including legacy writers)
# can touch policy files. The journal contains the two complete old raw files.
sr_recover_lists_transaction() {
    _sr_pending="$STATE/.lists.pending"
    if [ ! -e "$_sr_pending" ] && [ ! -L "$_sr_pending" ]; then return 0; fi
    [ -d "$_sr_pending" ] && [ ! -L "$_sr_pending" ] || return 1
    [ "$_SR_LOCK_MODE" = flock ] || return 1
    _sr_recover_owns_lock=0
    if [ "${_SR_LISTS_LOCK_HELD:-0}" != 1 ]; then
        sr_lists_lock_acquire || return 1
        _sr_recover_owns_lock=1
    fi
    _sr_recover_ok=0
    if sr_read_list_csv "$_sr_pending/whitelist.txt" \
        && sr_read_list_csv "$_sr_pending/blacklist.txt" \
        && sr_atomic_copy_file "$_sr_pending/whitelist.txt" "$STATE/whitelist.txt" 600 \
        && sr_atomic_copy_file "$_sr_pending/blacklist.txt" "$STATE/blacklist.txt" 600; then
        _sr_recover_dir=$(sr_mktemp_lists_dir) || _sr_recover_dir=''
        if [ -n "$_sr_recover_dir" ] && rmdir "$_sr_recover_dir" \
            && mv "$_sr_pending" "$_sr_recover_dir"; then
            rm -rf "$_sr_recover_dir" 2>/dev/null || true
            _sr_recover_ok=1
        fi
    fi
    if [ "$_sr_recover_owns_lock" = 1 ]; then sr_lists_lock_release; fi
    [ "$_sr_recover_ok" = 1 ]
}

# The transaction commit point is moving the whole pending directory away.
# A killed writer leaves it in place; daemon readers use its old pair until
# the next bridge operation restores those files under both locks.
sr_write_lists_snapshot() {
    _sr_tx_white=$1
    _sr_tx_black=$2
    _sr_tx_white_text=$(printf '%s' "$_sr_tx_white" | tr ',' '\n') || return 1
    _sr_tx_black_text=$(printf '%s' "$_sr_tx_black" | tr ',' '\n') || return 1
    sr_lists_lock_acquire || return 1
    _sr_tx_dir=$(sr_mktemp_lists_dir) || { sr_lists_lock_release; return 1; }
    if ! cp "$STATE/whitelist.txt" "$_sr_tx_dir/whitelist.txt" \
        || ! cp "$STATE/blacklist.txt" "$_sr_tx_dir/blacklist.txt" \
        || ! chmod 600 "$_sr_tx_dir/whitelist.txt" "$_sr_tx_dir/blacklist.txt" \
        || ! sr_read_list_csv "$_sr_tx_dir/whitelist.txt" \
        || [ "$_SR_LIST_CSV" != "$_SR_LIST_WHITE" ] \
        || ! sr_read_list_csv "$_sr_tx_dir/blacklist.txt" \
        || [ "$_SR_LIST_CSV" != "$_SR_LIST_BLACK" ] \
        || [ -e "$STATE/.lists.pending" ] || [ -L "$STATE/.lists.pending" ] \
        || ! mv "$_sr_tx_dir" "$STATE/.lists.pending"; then
        rm -rf "$_sr_tx_dir" 2>/dev/null || true
        sr_lists_lock_release
        return 1
    fi
    if sr_atomic_write_text "$STATE/whitelist.txt" "$_sr_tx_white_text" 600 \
        && sr_atomic_write_text "$STATE/blacklist.txt" "$_sr_tx_black_text" 600 \
        && mv "$STATE/.lists.pending" "$_sr_tx_dir"; then
        rm -rf "$_sr_tx_dir" 2>/dev/null || true
        sr_lists_lock_release
        return 0
    fi
    # Do not release a half-written pair as committed. Failed rollback leaves
    # the journal visible and readable by the daemon, with an explicit error.
    if ! sr_recover_lists_transaction; then _SR_LISTS_RECOVERY_FAILED=1; fi
    sr_lists_lock_release
    return 1
}


sr_list_contains() {
    _sr_file=$1
    _sr_target=$2
    # Keep read failure distinct from absence. The validated source remains in
    # this shell for a legacy writer to edit without another unchecked read.
    sr_read_list_csv "$_sr_file" || return 2
    case ",$_SR_LIST_CSV," in
        *",$_sr_target,"*) return 0 ;;
        *) return 1 ;;
    esac
}

sr_list_add() {
    _sr_file=$1
    _sr_target=$2
    sr_valid_pkg "$_sr_target" || return 1
    [ ! -L "$_sr_file" ] || return 1
    _sr_contains_status=0
    sr_list_contains "$_sr_file" "$_sr_target" || _sr_contains_status=$?
    case "$_sr_contains_status" in 0) return 0 ;; 1) : ;; *) return 1 ;; esac
    _sr_dir=${_sr_file%/*}
    [ "$_sr_dir" != "$_sr_file" ] || _sr_dir=.
    _sr_base=${_sr_file##*/}
    _sr_tmp=$(sr_mktemp_file "$_sr_dir" ".${_sr_base}.tmp") || return 1
    while IFS= read -r _sr_source_line; do
        case "$_sr_source_line" in
            V*) printf '%s\n' "${_sr_source_line#V}" >> "$_sr_tmp" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; } ;;
        esac
    done <<EOF
$_SR_UTF8_SOURCE
EOF
    printf '%s\n' "$_sr_target" >> "$_sr_tmp" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    chmod 600 "$_sr_tmp" 2>/dev/null || true
    [ ! -L "$_sr_file" ] || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    mv -f "$_sr_tmp" "$_sr_file" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
}

sr_list_remove() {
    _sr_file=$1
    _sr_target=$2
    sr_valid_pkg "$_sr_target" || return 1
    [ ! -L "$_sr_file" ] || return 1
    _sr_contains_status=0
    sr_list_contains "$_sr_file" "$_sr_target" || _sr_contains_status=$?
    case "$_sr_contains_status" in 0) : ;; 1) return 0 ;; *) return 1 ;; esac
    _sr_dir=${_sr_file%/*}
    [ "$_sr_dir" != "$_sr_file" ] || _sr_dir=.
    _sr_base=${_sr_file##*/}
    _sr_tmp=$(sr_mktemp_file "$_sr_dir" ".${_sr_base}.tmp") || return 1
    while IFS= read -r _sr_source_line; do
        case "$_sr_source_line" in V*) : ;; *) continue ;; esac
        _sr_clean=${_sr_source_line#V}
        sr_trim_config_space "${_sr_clean%%#*}"
        [ "$_sr_trimmed" != "$_sr_target" ] || continue
        printf '%s\n' "$_sr_clean" >> "$_sr_tmp" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    done <<EOF
$_SR_UTF8_SOURCE
EOF
    chmod 600 "$_sr_tmp" 2>/dev/null || true
    [ ! -L "$_sr_file" ] || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    mv -f "$_sr_tmp" "$_sr_file" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
}

sr_read_state_raw_field() {
    _sr_field=$1
    _sr_state_file="$STATE/state.json"
    if [ ! -r "$_sr_state_file" ] || [ -L "$_sr_state_file" ]; then
        return 1
    fi
    _sr_cr=$(printf '\r')
    while IFS= read -r _sr_raw || [ -n "$_sr_raw" ]; do
        _sr_raw=${_sr_raw%"$_sr_cr"}
        _sr_trimmed=${_sr_raw#"${_sr_raw%%[! 	]*}"}
        case "$_sr_trimmed" in
            "\"$_sr_field\":"*)
                _sr_val=${_sr_trimmed#*:}
                _sr_val=${_sr_val#"${_sr_val%%[! 	]*}"}
                _sr_val=${_sr_val%"${_sr_val##*[! 	]}"}
                _sr_val=${_sr_val%,}
                _sr_val=${_sr_val%"${_sr_val##*[! 	]}"}
                printf '%s\n' "$_sr_val"
                return 0
                ;;
        esac
    done < "$_sr_state_file"
    return 1
}

sr_read_state_field() {
    _sr_field=$1
    _sr_default=$2
    _sr_val=$(sr_read_state_raw_field "$_sr_field") || { printf '%s\n' "$_sr_default"; return 0; }
    case "$_sr_val" in
        \"*\")
            _sr_val=${_sr_val#\"}
            _sr_val=${_sr_val%\"}
            _sr_val=$(sr_json_unescape "$_sr_val")
            ;;
    esac
    if [ -n "$_sr_val" ]; then
        printf '%s\n' "$_sr_val"
    else
        printf '%s\n' "$_sr_default"
    fi
}

sr_split_history_row() {
    _sr_row=${1:-}
    _sr_tab=$(printf '\t')
    _sr_h_ep=${_sr_row%%"$_sr_tab"*}
    [ "$_sr_h_ep" != "$_sr_row" ] || return 1
    _sr_rest=${_sr_row#*"$_sr_tab"}
    _sr_h_ts=${_sr_rest%%"$_sr_tab"*}
    [ "$_sr_h_ts" != "$_sr_rest" ] || return 1
    _sr_rest=${_sr_rest#*"$_sr_tab"}
    _sr_h_pkg=${_sr_rest%%"$_sr_tab"*}
    [ "$_sr_h_pkg" != "$_sr_rest" ] || return 1
    _sr_rest=${_sr_rest#*"$_sr_tab"}
    _sr_h_rsn=${_sr_rest%%"$_sr_tab"*}
    [ "$_sr_h_rsn" != "$_sr_rest" ] || return 1
    _sr_rest=${_sr_rest#*"$_sr_tab"}
    case "$_sr_rest" in
        *"$_sr_tab"*)
            _sr_h_out=${_sr_rest%%"$_sr_tab"*}
            _sr_h_det=${_sr_rest#*"$_sr_tab"}
            ;;
        *)
            _sr_h_out=$_sr_rest
            _sr_h_det=''
            ;;
    esac
    return 0
}
