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
_SR_IO_LOCK_HELD=0
_SR_LOCK_MODE=""
_SR_HIDDEN_MAGISK_DONE=0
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

sr_clamp_delay_ms() {
    _sr_dval=${1:-}
    _sr_ddef=${2:-800}
    case "$_sr_dval" in
        ''|*[!0-9]*)
            printf '%s\n' "$_sr_ddef"
            return 0
            ;;
    esac
    if [ "$_sr_dval" -lt 100 ] 2>/dev/null; then
        printf '100\n'
    elif [ "$_sr_dval" -gt 30000 ] 2>/dev/null; then
        printf '30000\n'
    else
        printf '%s\n' "$_sr_dval"
    fi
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
    chmod 700 "$STATE" 2>/dev/null || true

    for _sr_file in config.conf whitelist.txt blacklist.txt; do
        [ ! -L "$STATE/$_sr_file" ] || return 1
        if [ ! -f "$STATE/$_sr_file" ]; then
            if [ -f "$MODDIR/defaults/$_sr_file" ]; then
                sr_atomic_copy_file "$MODDIR/defaults/$_sr_file" "$STATE/$_sr_file" 600 || return 1
            else
                sr_atomic_write_text "$STATE/$_sr_file" "" 600 || return 1
            fi
        else
            chmod 600 "$STATE/$_sr_file" 2>/dev/null || true
        fi
    done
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

sr_detect_hidden_magisk() {
    if [ "$_SR_HIDDEN_MAGISK_DONE" = "0" ]; then
        _SR_HIDDEN_MAGISK_DONE=1
        _SR_HIDDEN_MAGISK=""
        if command -v "$MAGISK_CMD" >/dev/null 2>&1; then
            _sr_mraw=$("$MAGISK_CMD" --sqlite "SELECT value FROM strings WHERE key='requester'" 2>/dev/null | head -n 1 | tr -d '\r' || true)
            _sr_mraw=${_sr_mraw#value=}
            if sr_valid_pkg "$_sr_mraw"; then
                _SR_HIDDEN_MAGISK=$_sr_mraw
            fi
        fi
    fi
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
    _sr_hm=$(sr_detect_hidden_magisk 2>/dev/null || true)
    [ -n "$_sr_hm" ] && [ "$_sr_chk" = "$_sr_hm" ] && return 0
    return 1
}

sr_read_pid() {
    if [ -L "$STATE/swipereaper.pid" ] || [ ! -r "$STATE/swipereaper.pid" ]; then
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
    kill -0 "$_sr_chk_pid" 2>/dev/null || return 1
    if [ "${SWIPEREAPER_SKIP_PROC_CHECK:-0}" = "1" ]; then
        return 0
    fi
    if [ -r "/proc/$_sr_chk_pid/cmdline" ]; then
        _sr_cmd=$(tr '\0' ' ' < "/proc/$_sr_chk_pid/cmdline" 2>/dev/null || true)
        case "$_sr_cmd" in
            *swipereaperd*) return 0 ;;
            *) return 1 ;;
        esac
    fi
    return 1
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
        if ! kill -0 "$_sr_pid" 2>/dev/null; then
            rm -f "$STATE/swipereaper.pid"
            return 0
        fi
        if sr_sleep_tick; then
            _sr_wait=$((_sr_wait + 1))
        else
            _sr_wait=$((_sr_wait + 10))
        fi
    done
    kill -KILL "$_sr_pid" 2>/dev/null || true
    rm -f "$STATE/swipereaper.pid"
    return 0
}

_sr_has_flock() {
    [ "${SWIPEREAPER_DISABLE_FLOCK:-0}" != "1" ] || return 1
    sr_bb_has flock && return 0
    command -v flock >/dev/null 2>&1 && return 0
    return 1
}

_sr_run_flock() {
    [ "${SWIPEREAPER_DISABLE_FLOCK:-0}" != "1" ] || return 127
    if sr_bb_has flock; then
        "$SR_BB" flock "$@"
    elif command -v flock >/dev/null 2>&1; then
        flock "$@"
    else
        return 127
    fi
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
    printf '%s\n' "$$" > "$_sr_ptmp" || { rm -f "$_sr_ptmp" 2>/dev/null || true; return 1; }
    mv -f "$_sr_ptmp" "$_sr_ldir/pid" || { rm -f "$_sr_ptmp" 2>/dev/null || true; return 1; }
}

sr_lock_acquire() {
    _sr_install_lock_traps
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
    _sr_empty_age=0
    _sr_reap_age=0
    while :; do
        _sr_saw_empty=0
        _sr_saw_reap=0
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

        if [ -r "$_sr_lock_dir/pid" ] && [ ! -L "$_sr_lock_dir/pid" ]; then
            _sr_empty_age=0
            _sr_owner=$(tr -d ' \t\r\n' < "$_sr_lock_dir/pid" 2>/dev/null || true)
            _sr_stale=0
            case "$_sr_owner" in
                ""|*[!0-9]*) _sr_stale=1 ;;
                *) kill -0 "$_sr_owner" 2>/dev/null || _sr_stale=1 ;;
            esac
            if [ "$_sr_stale" = "1" ]; then
                if mkdir "$_sr_reap_dir" 2>/dev/null; then
                    _sr_reap_age=0
                    if [ -r "$_sr_lock_dir/pid" ] && [ ! -L "$_sr_lock_dir/pid" ]; then
                        _sr_owner2=$(tr -d ' \t\r\n' < "$_sr_lock_dir/pid" 2>/dev/null || true)
                        if [ "$_sr_owner2" = "$_sr_owner" ]; then
                            rm -rf "$_sr_lock_dir" 2>/dev/null || true
                        fi
                    fi
                    rmdir "$_sr_reap_dir" 2>/dev/null || true
                    continue
                else
                    _sr_saw_reap=1
                    if [ "$_sr_reap_age" -ge 5 ]; then
                        rmdir "$_sr_reap_dir" 2>/dev/null || true
                        _sr_reap_age=0
                        continue
                    fi
                fi
            fi
        elif [ -d "$_sr_lock_dir" ]; then
            _sr_saw_empty=1
            if [ "$_sr_empty_age" -ge 5 ]; then
                if mkdir "$_sr_reap_dir" 2>/dev/null; then
                    _sr_reap_age=0
                    if [ -d "$_sr_lock_dir" ] && [ ! -e "$_sr_lock_dir/pid" ]; then
                        rm -rf "$_sr_lock_dir" 2>/dev/null || true
                    fi
                    rmdir "$_sr_reap_dir" 2>/dev/null || true
                    _sr_empty_age=0
                    continue
                else
                    _sr_saw_reap=1
                    if [ "$_sr_reap_age" -ge 5 ]; then
                        rmdir "$_sr_reap_dir" 2>/dev/null || true
                        _sr_reap_age=0
                        continue
                    fi
                fi
            fi
        fi

        if [ "$_sr_tries" -ge 30 ]; then
            return 1
        fi
        if sr_sleep_tick; then
            _sr_step=1
        else
            _sr_step=10
        fi
        _sr_tries=$((_sr_tries + _sr_step))
        if [ "$_sr_saw_empty" = "1" ]; then
            _sr_empty_age=$((_sr_empty_age + _sr_step))
        else
            _sr_empty_age=0
        fi
        if [ "$_sr_saw_reap" = "1" ]; then
            _sr_reap_age=$((_sr_reap_age + _sr_step))
        else
            _sr_reap_age=0
        fi
    done
}

sr_lock_release() {
    [ "$_SR_CTL_LOCK_HELD" = "1" ] || return 0
    if [ "$_SR_LOCK_MODE" = "flock" ]; then
        _sr_run_flock -u 9 2>/dev/null || true
        exec 9>&- 2>/dev/null || true
    elif [ "$_SR_LOCK_MODE" = "mkdir" ]; then
        _sr_lock_dir="$STATE/.ctl.lock"
        if [ -r "$_sr_lock_dir/pid" ] && [ ! -L "$_sr_lock_dir/pid" ]; then
            _sr_holder=$(tr -d ' \t\r\n' < "$_sr_lock_dir/pid" 2>/dev/null || true)
            if [ "$_sr_holder" = "$$" ]; then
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

sr_read_config_val() {
    _sr_key=$1
    _sr_def=$2
    _sr_conf="$STATE/config.conf"
    if [ ! -r "$_sr_conf" ] || [ -L "$_sr_conf" ]; then
        printf '%s\n' "$_sr_def"
        return 0
    fi
    _sr_cr=$(printf '\r')
    _sr_found_val=""
    while IFS= read -r _sr_raw || [ -n "$_sr_raw" ]; do
        _sr_raw=${_sr_raw%"$_sr_cr"}
        _sr_line=${_sr_raw#"${_sr_raw%%[! 	]*}"}
        case "$_sr_line" in
            ""|\#*) continue ;;
            *=*) : ;;
            *) continue ;;
        esac
        _sr_k=${_sr_line%%=*}
        _sr_k=${_sr_k%"${_sr_k##*[! 	]}"}
        [ "$_sr_k" = "$_sr_key" ] || continue
        _sr_val=${_sr_line#*=}
        _sr_val=${_sr_val#"${_sr_val%%[! 	]*}"}
        _sr_val=${_sr_val%"${_sr_val##*[! 	]}"}
        case "$_sr_val" in
            \"*\") _sr_val=${_sr_val#\"}; _sr_val=${_sr_val%\"} ;;
            \'*\') _sr_val=${_sr_val#\'}; _sr_val=${_sr_val%\'} ;;
        esac
        if [ -n "$_sr_val" ]; then
            _sr_found_val=$_sr_val
        fi
    done < "$_sr_conf"
    if [ -n "$_sr_found_val" ]; then
        printf '%s\n' "$_sr_found_val"
    else
        printf '%s\n' "$_sr_def"
    fi
}

sr_write_config_val() {
    _sr_key=$1
    _sr_val=$2
    _sr_conf="$STATE/config.conf"
    [ ! -L "$_sr_conf" ] || return 1
    _sr_tmp=$(sr_mktemp_file "$STATE" ".config.conf.tmp") || return 1
    _sr_cr=$(printf '\r')
    _sr_found=0
    if [ -r "$_sr_conf" ]; then
        while IFS= read -r _sr_raw || [ -n "$_sr_raw" ]; do
            _sr_clean=${_sr_raw%"$_sr_cr"}
            _sr_line=${_sr_clean#"${_sr_clean%%[! 	]*}"}
            _sr_match=0
            case "$_sr_line" in
                ""|\#*) : ;;
                *=*)
                    _sr_k=${_sr_line%%=*}
                    _sr_k=${_sr_k%"${_sr_k##*[! 	]}"}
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
        done < "$_sr_conf"
    fi
    if [ "$_sr_found" = "0" ]; then
        printf '%s=%s\n' "$_sr_key" "$_sr_val" >> "$_sr_tmp" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    fi
    chmod 600 "$_sr_tmp" 2>/dev/null || true
    [ ! -L "$_sr_conf" ] || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    mv -f "$_sr_tmp" "$_sr_conf" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
}

sr_list_entries() {
    _sr_file=$1
    if [ ! -r "$_sr_file" ] || [ -L "$_sr_file" ]; then
        return 0
    fi
    tr -d '\r' < "$_sr_file" 2>/dev/null \
        | sed 's/#.*$//; s/^[[:space:]]*//; s/[[:space:]]*$//' \
        | while IFS= read -r _sr_clean || [ -n "$_sr_clean" ]; do
            [ -n "$_sr_clean" ] || continue
            if sr_valid_pkg "$_sr_clean"; then
                printf '%s\n' "$_sr_clean"
            fi
        done
}

sr_list_contains() {
    _sr_file=$1
    _sr_target=$2
    sr_list_entries "$_sr_file" | grep -Fxq -- "$_sr_target"
}

sr_list_add() {
    _sr_file=$1
    _sr_target=$2
    sr_valid_pkg "$_sr_target" || return 1
    [ ! -L "$_sr_file" ] || return 1
    if sr_list_contains "$_sr_file" "$_sr_target"; then
        return 0
    fi
    _sr_dir=${_sr_file%/*}
    [ "$_sr_dir" != "$_sr_file" ] || _sr_dir=.
    _sr_base=${_sr_file##*/}
    _sr_tmp=$(sr_mktemp_file "$_sr_dir" ".${_sr_base}.tmp") || return 1
    if [ -r "$_sr_file" ]; then
        cp "$_sr_file" "$_sr_tmp" 2>/dev/null || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
    fi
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
    _sr_dir=${_sr_file%/*}
    [ "$_sr_dir" != "$_sr_file" ] || _sr_dir=.
    _sr_base=${_sr_file##*/}
    _sr_tmp=$(sr_mktemp_file "$_sr_dir" ".${_sr_base}.tmp") || return 1
    _sr_cr=$(printf '\r')
    if [ -r "$_sr_file" ]; then
        while IFS= read -r _sr_raw || [ -n "$_sr_raw" ]; do
            _sr_clean=${_sr_raw%"$_sr_cr"}
            _sr_item=${_sr_clean%%#*}
            _sr_item=${_sr_item#"${_sr_item%%[! 	]*}"}
            _sr_item=${_sr_item%"${_sr_item##*[! 	]}"}
            if [ "$_sr_item" = "$_sr_target" ]; then
                continue
            fi
            printf '%s\n' "$_sr_clean" >> "$_sr_tmp" || { rm -f "$_sr_tmp" 2>/dev/null || true; return 1; }
        done < "$_sr_file"
    fi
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
