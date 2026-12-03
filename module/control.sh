#!/system/bin/sh
# Allowlisted JSON CLI bridge invoked by WebUI via ksu.exec (zero eval, strict args).
case "$0" in
    */*) _sr_self_dir=${0%/*} ;;
    *) _sr_self_dir=. ;;
esac
if [ -z "${SWIPEREAPER_MODDIR:-}" ]; then
    MODDIR=$(CDPATH='' cd -- "$_sr_self_dir" 2>/dev/null && pwd || printf '%s' "$_sr_self_dir")
else
    MODDIR=$SWIPEREAPER_MODDIR
fi
# shellcheck disable=SC1091
. "$MODDIR/lib/common.sh"

fail_json() {
    printf '{"ok":false,"message":'
    sr_json_quote "$1"
    if [ "$#" -gt 1 ]; then
        printf ',"code":'
        sr_json_quote "$2"
    fi
    printf '}\n'
    exit 1
}

ok_json() {
    printf '{"ok":true,"message":'
    sr_json_quote "$1"
    printf '}\n'
}

if [ "${SWIPEREAPER_ALLOW_NONROOT:-0}" != "1" ] && [ "$(id -u)" != "0" ]; then
    fail_json "需要 root 权限"
fi

# Reject the entire batch before initialization, locking, or any file writes.
if [ "${1:-}" = apply-config ]; then
    [ "$#" -eq 8 ] || fail_json "批量配置参数数量错误" INVALID_ARGUMENT
    sr_valid_config_revision "$2" || fail_json "配置版本格式无效，请刷新后重试" INVALID_ARGUMENT
    sr_valid_config_values "$3" "$4" "$5" "$6" "$7" "$8" \
        || fail_json "配置值无效，请检查模式、延迟、布尔值及日志级别" INVALID_ARGUMENT
fi

if [ "${1:-}" = apply-lists ]; then
    [ "$#" -eq 7 ] || fail_json "批量名单参数数量错误" INVALID_ARGUMENT
    case "$2" in whitelist|blacklist) : ;; *) fail_json "名单模式无效" INVALID_ARGUMENT ;; esac
    case "$3" in true|false) : ;; *) fail_json "系统应用策略无效" INVALID_ARGUMENT ;; esac
    if ! sr_valid_list_csv "$4" || ! sr_valid_list_csv "$5" \
        || ! sr_valid_list_csv "$6" || ! sr_valid_list_csv "$7"; then
        fail_json "名单须为排序且不重复的有效包名，每份最多 1024 项及 16384 字节" INVALID_ARGUMENT
    fi
fi

sr_ensure_state_dir || fail_json "初始化配置目录失败"

emit_config_snapshot() {
    printf '"configRevision":'
    sr_json_quote "$(sr_config_revision)"
    printf ',"config":{"mode":'
    sr_json_quote "$_SR_CONFIG_MODE"
    printf ',"delayMs":%s,"skipActiveAudio":%s,"allowSystemApps":%s,"purgeOnUninstall":%s,"logLevel":' \
        "$_SR_CONFIG_DELAY" "$_SR_CONFIG_AUDIO" "$_SR_CONFIG_SYSTEM" "$_SR_CONFIG_PURGE"
    sr_json_quote "$_SR_CONFIG_LOG"
    printf '}'
}

emit_apply_config_result() {
    printf '{"ok":true,"changed":%s,' "$1"
    emit_config_snapshot
    printf '}\n'
}

acquire_policy_lock() {
    if ! sr_lock_acquire; then
        if [ "$_SR_LISTS_RECOVERY_FAILED" = 1 ]; then
            fail_json "上次名单提交未完成且恢复失败，旧名单已保留，请检查存储状态" LISTS_RECOVERY_FAILED
        fi
        fail_json "模块正在处理其他操作，请稍后重试" LOCK_BUSY
    fi
}

read_policy_snapshot() {
    acquire_policy_lock
    sr_read_config_snapshot || { sr_lock_release; fail_json "读取配置失败，请稍后重试" CONFIG_READ_FAILED; }
    sr_read_lists_snapshot || { sr_lock_release; fail_json "读取名单失败，未修改名单" LISTS_READ_FAILED; }
    sr_lock_release
}

emit_list_csv() {
    [ -n "$1" ] || return 0
    printf '%s\n' "$1" | tr ',' '\n' | emit_json_string_array_lines
}

emit_lists_snapshot() {
    printf '"mode":'
    sr_json_quote "$_SR_CONFIG_MODE"
    printf ',"allowSystemApps":%s,"whitelist":[' "$_SR_CONFIG_SYSTEM"
    emit_list_csv "$_SR_LIST_WHITE"
    printf '],"blacklist":['
    emit_list_csv "$_SR_LIST_BLACK"
    printf ']'
}

emit_lists_conflict() {
    sr_lock_release
    printf '{"ok":false,"code":"LISTS_CONFLICT","message":'
    sr_json_quote "名单或工作模式已被其他操作修改，请刷新后重新应用；未覆盖现有名单"
    printf ','
    emit_lists_snapshot
    printf '}\n'
    exit 1
}

lists_have_additions() {
    _list_old=,$1,
    _list_rest=$2
    while [ -n "$_list_rest" ]; do
        case "$_list_rest" in
            *,*) _list_pkg=${_list_rest%%,*}; _list_rest=${_list_rest#*,} ;;
            *) _list_pkg=$_list_rest; _list_rest='' ;;
        esac
        case "$_list_old" in *",$_list_pkg,"*) : ;; *) return 0 ;; esac
    done
    return 1
}

check_lists_additions() {
    _list_old=,$1,
    _list_rest=$2
    while [ -n "$_list_rest" ]; do
        case "$_list_rest" in
            *,*) _list_pkg=${_list_rest%%,*}; _list_rest=${_list_rest#*,} ;;
            *) _list_pkg=$_list_rest; _list_rest='' ;;
        esac
        case "$_list_old" in *",$_list_pkg,"*) continue ;; esac
        if sr_is_core_protected "$_list_pkg" || [ "$_list_pkg" = "$_lists_launcher" ]; then return 1; fi
        case "$_lists_imes" in *"\"$_list_pkg\""*) return 1 ;; esac
    done
}

emit_json_string_array_lines() {
    _sr_comma=''
    while IFS= read -r _sr_item || [ -n "$_sr_item" ]; do
        [ -n "$_sr_item" ] || continue
        printf '%s' "$_sr_comma"
        sr_json_quote "$_sr_item"
        _sr_comma=','
    done
}

emit_history_json() {
    _sr_hist="$STATE/history.tsv"
    if [ ! -r "$_sr_hist" ] || [ -L "$_sr_hist" ]; then
        return 0
    fi
    _sr_comma=''
    _sr_h_ep=""
    _sr_h_ts=""
    _sr_h_pkg=""
    _sr_h_rsn=""
    _sr_h_out=""
    _sr_h_det=""
    tail -n 80 "$_sr_hist" 2>/dev/null | tr -d '\r' | while IFS= read -r _sr_row || [ -n "$_sr_row" ]; do
        [ -n "$_sr_row" ] || continue
        sr_split_history_row "$_sr_row" || continue
        [ -n "$_sr_h_pkg" ] || continue
        case "$_sr_h_ep" in ''|*[!0-9]*) _sr_h_ep=0 ;; esac
        printf '%s{"ts":%s,"time":' "$_sr_comma" "$_sr_h_ep"
        sr_json_quote "$_sr_h_ts"
        printf ',"pkg":'
        sr_json_quote "$_sr_h_pkg"
        printf ',"reason":'
        sr_json_quote "$_sr_h_rsn"
        printf ',"outcome":'
        sr_json_quote "$_sr_h_out"
        printf ',"detail":'
        sr_json_quote "$_sr_h_det"
        printf '}'
        _sr_comma=','
    done
}

emit_activity_fields() {
    printf '"history":['
    emit_history_json
    printf '],"logs":['
    if [ -r "$STATE/swipereaper.log" ] && [ ! -L "$STATE/swipereaper.log" ]; then
        tail -n 150 "$STATE/swipereaper.log" 2>/dev/null | emit_json_string_array_lines
    fi
    printf ']'
}

emit_imes_json() {
    _sr_raw=$(sr_read_state_raw_field protectedImes 2>/dev/null || true)
    case "$_sr_raw" in
        \[*\])
            _sr_rest=${_sr_raw#\[}
            _sr_rest=${_sr_rest%\]}
            ;;
        *)
            return 0
            ;;
    esac
    _sr_out=""
    _sr_comma=""
    while [ -n "$_sr_rest" ]; do
        case "$_sr_rest" in
            *,*)
                _sr_tok=${_sr_rest%%,*}
                _sr_rest=${_sr_rest#*,}
                ;;
            *)
                _sr_tok=$_sr_rest
                _sr_rest=""
                ;;
        esac
        _sr_tok=${_sr_tok#"${_sr_tok%%[! 	]*}"}
        _sr_tok=${_sr_tok%"${_sr_tok##*[! 	]}"}
        case "$_sr_tok" in
            \"*\")
                _sr_pkg=${_sr_tok#\"}
                _sr_pkg=${_sr_pkg%\"}
                if [ "$_sr_pkg" = "android" ] || sr_valid_pkg "$_sr_pkg"; then
                    _sr_out="${_sr_out}${_sr_comma}\"${_sr_pkg}\""
                    _sr_comma=","
                fi
                ;;
        esac
    done
    printf '%s' "$_sr_out"
}

is_dynamically_protected() {
    _sr_cand=$1
    _sr_launcher=$(sr_read_state_field protectedLauncher "")
    if [ -n "$_sr_launcher" ] && [ "$_sr_cand" = "$_sr_launcher" ]; then
        return 0
    fi
    _sr_imes=$(emit_imes_json)
    case "$_sr_imes" in
        *"\"$_sr_cand\""*) return 0 ;;
    esac
    return 1
}

emit_status() {
    _running=false
    _pid=0
    if sr_daemon_alive; then
        _running=true
        _pid=$(sr_read_pid || printf '0')
    fi
    _paused=false
    [ -f "$STATE/paused" ] && _paused=true

    _disabled=false
    if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
        _disabled=true
    fi

    read_policy_snapshot

    _stops=$(sr_read_state_field stopCount 0)
    case "$_stops" in ''|*[!0-9]*) _stops=0 ;; esac
    _skips=$(sr_read_state_field skippedCount 0)
    case "$_skips" in ''|*[!0-9]*) _skips=0 ;; esac
    _tasks=$(sr_read_state_field taskCount 0)
    case "$_tasks" in ''|*[!0-9]*) _tasks=0 ;; esac
    _started=$(sr_read_state_field startedAt 0)
    case "$_started" in ''|*[!0-9]*) _started=0 ;; esac
    _last_ev=$(sr_read_state_field lastEventAt 0)
    case "$_last_ev" in ''|*[!0-9]*) _last_ev=0 ;; esac
    _active_fg=$(sr_read_state_field activeFg "")
    _last_pkg=$(sr_read_state_field lastStoppedPkg "")
    _last_err=$(sr_read_state_field lastError "")
    _launcher=$(sr_read_state_field protectedLauncher "")
    _fw=$(sr_detect_framework)

    printf '{"ok":true,"daemon":{"running":%s,"pid":%s,"paused":%s,"disabled":%s,"framework":' \
        "$_running" "$_pid" "$_paused" "$_disabled"
    sr_json_quote "$_fw"
    printf ',"startedAt":%s,"stopCount":%s,"skippedCount":%s,"taskCount":%s,"lastEventAt":%s,"activeFg":' \
        "$_started" "$_stops" "$_skips" "$_tasks" "$_last_ev"
    sr_json_quote "$_active_fg"
    printf ',"lastStoppedPkg":'
    sr_json_quote "$_last_pkg"
    printf ',"lastError":'
    sr_json_quote "$_last_err"
    printf ',"protectedLauncher":'
    sr_json_quote "$_launcher"
    printf ',"protectedImes":[%s]}' "$(emit_imes_json)"

    printf ','
    emit_config_snapshot

    printf ',"whitelist":['
    emit_list_csv "$_SR_LIST_WHITE"
    printf '],"blacklist":['
    emit_list_csv "$_SR_LIST_BLACK"
    printf ']'
    if [ "${1:-full}" = full ]; then
        printf ','
        emit_activity_fields
    fi
    printf '}\n'
}

ensure_protection_query() {
    _sr_magisk_status=0
    sr_detect_hidden_magisk >/dev/null 2>&1 || _sr_magisk_status=$?
    [ "$_sr_magisk_status" -ne 2 ] || fail_json "Root 管理器保护查询失败或超时，请稍后重试"
}

emit_apps() {
    read_policy_snapshot
    _mode=$_SR_CONFIG_MODE
    _sysapps=$_SR_CONFIG_SYSTEM

    _launcher=$(sr_read_state_field protectedLauncher "")
    _imes_raw=$(emit_imes_json)
    ensure_protection_query

    _wl_lines=$(printf '%s' "$_SR_LIST_WHITE" | tr ',' '\n')
    _bl_lines=$(printf '%s' "$_SR_LIST_BLACK" | tr ',' '\n')
    _wl_pad="|$(printf '%s\n' "$_wl_lines" | tr '\n' '|')|"
    _bl_pad="|$(printf '%s\n' "$_bl_lines" | tr '\n' '|')|"
    _tp_raw=$(sr_run_query 4 "$PM_CMD" list packages -3 2>/dev/null) || fail_json "第三方应用查询失败或超时，请稍后重试"
    _all_raw=$(sr_run_query 4 "$PM_CMD" list packages 2>/dev/null) || fail_json "应用列表查询失败或超时，请稍后重试"
    _tp_pad="|$(printf '%s\n' "$_tp_raw" | sed -n 's/^package://p' | tr -d '\r' | tr '\n' '|')|"

    printf '{"ok":true,"mode":'
    sr_json_quote "$_mode"
    printf ',"apps":['
    _comma=''
    {
        printf '%s\n' "$_all_raw" | sed -n 's/^package://p' | tr -d '\r'
        if [ -n "$_wl_lines" ]; then printf '%s\n' "$_wl_lines"; fi
        if [ -n "$_bl_lines" ]; then printf '%s\n' "$_bl_lines"; fi
    } | sort -u | while IFS= read -r _pkg; do
        [ "$_pkg" = "android" ] || sr_valid_pkg "$_pkg" || continue
        _tp=false
        case "$_tp_pad" in *"|$_pkg|"*) _tp=true ;; esac
        _wl=false
        case "$_wl_pad" in *"|$_pkg|"*) _wl=true ;; esac
        _bl=false
        case "$_bl_pad" in *"|$_pkg|"*) _bl=true ;; esac
        _core=false
        sr_is_core_protected "$_pkg" && _core=true
        _is_launcher=false
        [ "$_pkg" = "$_launcher" ] && _is_launcher=true
        _is_ime=false
        case "$_imes_raw" in *"\"$_pkg\""*) _is_ime=true ;; esac

        _target=false
        if [ "$_core" = false ] && [ "$_is_launcher" = false ] && [ "$_is_ime" = false ]; then
            if [ "$_mode" = whitelist ]; then
                if [ "$_wl" = false ] && { [ "$_tp" = true ] || { [ "$_sysapps" = true ] && [ "$_bl" = true ]; }; }; then
                    _target=true
                fi
            else
                if [ "$_bl" = true ] && { [ "$_tp" = true ] || [ "$_sysapps" = true ]; }; then
                    _target=true
                fi
            fi
        fi

        printf '%s{"pkg":"%s","thirdParty":%s,"whitelisted":%s,"blacklisted":%s,"coreProtected":%s,"defaultLauncher":%s,"activeIme":%s,"target":%s}' \
            "$_comma" "$_pkg" "$_tp" "$_wl" "$_bl" "$_core" "$_is_launcher" "$_is_ime" "$_target"
        _comma=','
    done
    printf ']}\n'
}

CMD=${1:-}
case "$CMD" in
    status)
        [ "$#" -eq 1 ] || fail_json "参数数量错误"
        emit_status
        ;;
    status-lite)
        [ "$#" -eq 1 ] || fail_json "参数数量错误"
        emit_status lite
        ;;
    activity)
        [ "$#" -eq 1 ] || fail_json "参数数量错误"
        read_policy_snapshot
        printf '{"ok":true,'
        emit_activity_fields
        printf '}\n'
        ;;
    apps)
        [ "$#" -eq 1 ] || fail_json "参数数量错误"
        emit_apps
        ;;
    toggle-pause|set-paused)
        if [ "$CMD" = set-paused ]; then
            [ "$#" -eq 2 ] || fail_json "参数数量错误"
            case "$2" in true|false) _pause_target=$2 ;; *) fail_json "暂停状态必须为 true 或 false" ;; esac
        else
            [ "$#" -eq 1 ] || fail_json "参数数量错误"
            _pause_target=toggle
        fi
        if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
            fail_json "模块已禁用或待卸载"
        fi
        sr_daemon_alive || fail_json "守护进程未运行，请先启动守护进程"
        sr_lock_acquire || fail_json "配置锁忙，请重试"
        if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
            sr_lock_release
            fail_json "模块已禁用或待卸载"
        fi
        sr_daemon_alive || { sr_lock_release; fail_json "守护进程未运行，请先启动守护进程"; }
        if [ "$_pause_target" = toggle ]; then
            if [ -f "$STATE/paused" ]; then _pause_target=false; else _pause_target=true; fi
        fi
        if [ "$_pause_target" = false ]; then
            rm -f "$STATE/paused" || { sr_lock_release; fail_json "清除暂停状态失败"; }
            sr_signal_daemon HUP 2>/dev/null || true
            sr_lock_release
            ok_json "已恢复划卡自动强停"
        else
            sr_atomic_write_text "$STATE/paused" "1" 600 || { sr_lock_release; fail_json "写入暂停状态失败"; }
            sr_signal_daemon HUP 2>/dev/null || true
            sr_lock_release
            ok_json "已暂停划卡自动强停"
        fi
        ;;
    start-daemon)
        [ "$#" -eq 1 ] || fail_json "参数数量错误"
        if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
            fail_json "模块已禁用或待卸载"
        fi
        sr_lock_acquire || fail_json "配置锁忙，请重试"
        if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
            sr_lock_release
            fail_json "模块已禁用或待卸载"
        fi
        if sr_daemon_alive; then
            sr_lock_release
            ok_json "守护进程已在运行"
        else
            rm -f "$STATE/paused"
            if sr_start_daemon_bg; then
                sr_lock_release
                ok_json "守护进程已启动"
            else
                sr_lock_release
                fail_json "启动守护进程失败"
            fi
        fi
        ;;
    restart-daemon)
        [ "$#" -eq 1 ] || fail_json "参数数量错误"
        if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
            fail_json "模块已禁用或待卸载"
        fi
        sr_lock_acquire || fail_json "配置锁忙，请重试"
        if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
            sr_lock_release
            fail_json "模块已禁用或待卸载"
        fi
        sr_stop_daemon || { sr_lock_release; fail_json "停止守护进程失败"; }
        if sr_start_daemon_bg; then
            sr_lock_release
            ok_json "守护进程已重启"
        else
            sr_lock_release
            fail_json "重启守护进程失败"
        fi
        ;;
    apply-config)
        # Inputs were validated before initialization. Only this lock governs
        # the read / compare / single rename transaction for all six values.
        _apply_base=$2
        _apply_desired="v1:$3:$4:$5:$6:$7:$8"
        sr_lock_acquire || fail_json "配置锁忙，请稍后重试" LOCK_BUSY
        if ! sr_read_config_snapshot; then
            sr_lock_release
            fail_json "读取配置失败，未修改配置" CONFIG_READ_FAILED
        fi
        _apply_current=$(sr_config_revision)
        if [ "$_apply_current" = "$_apply_desired" ]; then
            sr_lock_release
            emit_apply_config_result false
        elif [ "$_apply_current" != "$_apply_base" ]; then
            sr_lock_release
            printf '{"ok":false,"code":"CONFIG_CONFLICT","message":'
            sr_json_quote "配置已被其他操作修改，请刷新后重新应用；未覆盖现有配置"
            printf ','
            emit_config_snapshot
            printf '}\n'
            exit 1
        else
            sr_set_config_snapshot "$3" "$4" "$5" "$6" "$7" "$8"
            if ! sr_write_config_snapshot; then
                sr_lock_release
                fail_json "写入配置失败，原配置已保留" CONFIG_WRITE_FAILED
            fi
            # Saving succeeds even when the daemon is stopped; inotify/HUP
            # are notifications, not an acknowledgement of completed reload.
            sr_signal_daemon HUP 2>/dev/null || true
            sr_lock_release
            emit_apply_config_result true
        fi
        ;;
    apply-lists)
        # Query slow protection metadata before taking the write lock.
        # Dynamic guards use a fresh daemon snapshot below and at execution.
        _sr_has_flock || fail_json "当前环境缺少 FD flock，无法安全批量应用名单" FLOCK_UNAVAILABLE
        _lists_query_status=0
        if lists_have_additions "$4" "$6" || lists_have_additions "$5" "$7"; then
            sr_detect_hidden_magisk >/dev/null 2>&1 || _lists_query_status=$?
        fi
        acquire_policy_lock
        sr_read_config_snapshot || { sr_lock_release; fail_json "读取配置失败，未修改名单" CONFIG_READ_FAILED; }
        sr_read_lists_snapshot || { sr_lock_release; fail_json "读取名单失败，未修改名单" LISTS_READ_FAILED; }
        if [ "$_SR_CONFIG_MODE" != "$2" ] || [ "$_SR_CONFIG_SYSTEM" != "$3" ]; then emit_lists_conflict; fi
        _lists_changed=false
        if [ "$_SR_LIST_WHITE" != "$6" ] || [ "$_SR_LIST_BLACK" != "$7" ]; then
            if [ "$_SR_LIST_WHITE" != "$4" ] || [ "$_SR_LIST_BLACK" != "$5" ]; then emit_lists_conflict; fi
            # An already-saved desired pair needs no fresh protection query.
            if [ "$_lists_query_status" -eq 2 ]; then
                sr_lock_release
                fail_json "Root 管理器保护查询失败或超时，请稍后重试" PROTECTION_QUERY_FAILED
            fi
            _lists_launcher=$(sr_read_state_field protectedLauncher "")
            _lists_imes=$(emit_imes_json)
            if ! check_lists_additions "$4" "$6" || ! check_lists_additions "$5" "$7"; then
                sr_lock_release
                fail_json "受保护的系统核心、桌面、输入法或 Root 管理器不可加入名单" PROTECTED_PACKAGE
            fi
            if ! sr_write_lists_snapshot "$6" "$7"; then
                sr_lock_release
                if [ "$_SR_LISTS_RECOVERY_FAILED" = 1 ]; then
                    fail_json "名单写入及恢复失败，守护继续使用保留的旧名单，请检查存储状态" LISTS_RECOVERY_FAILED
                fi
                fail_json "写入名单失败，原名单已保留" LISTS_WRITE_FAILED
            fi
            _SR_LIST_WHITE=$6
            _SR_LIST_BLACK=$7
            _lists_changed=true
            sr_signal_daemon HUP 2>/dev/null || true
        fi
        sr_lock_release
        printf '{"ok":true,"changed":%s,' "$_lists_changed"
        emit_lists_snapshot
        printf '}\n'
        ;;
    set-config)
        [ "$#" -eq 3 ] || fail_json "参数数量错误"
        _key=$2
        _val=$3
        case "$_key" in
            MODE)
                case "$_val" in whitelist|blacklist) : ;; *) fail_json "MODE 必须为 whitelist 或 blacklist" ;; esac
                ;;
            DELAY_MS)
                case "$_val" in ''|*[!0-9]*|0*) fail_json "DELAY_MS 必须为无前导零的十进制整数" ;; esac
                if [ "${#_val}" -lt 3 ] || [ "${#_val}" -gt 5 ]; then
                    fail_json "DELAY_MS 范围须在 100–30000 毫秒之间"
                fi
                if [ "$_val" -lt 100 ] || [ "$_val" -gt 30000 ]; then
                    fail_json "DELAY_MS 范围须在 100–30000 毫秒之间"
                fi
                ;;
            SKIP_ACTIVE_AUDIO|ALLOW_SYSTEM_APPS|PURGE_ON_UNINSTALL)
                case "$_val" in true|false) : ;; *) fail_json "$_key 必须为 true 或 false" ;; esac
                ;;
            LOG_LEVEL)
                case "$_val" in warn|info|debug) : ;; *) fail_json "LOG_LEVEL 必须为 warn / info / debug" ;; esac
                ;;
            *)
                fail_json "不支持的配置项"
                ;;
        esac
        sr_lock_acquire || fail_json "配置锁忙，请重试"
        sr_write_config_val "$_key" "$_val" || { sr_lock_release; fail_json "写入配置失败"; }
        sr_signal_daemon HUP 2>/dev/null || true
        sr_lock_release
        ok_json "配置已保存并热重载"
        ;;
    list-toggle|list-add|list-remove)
        [ "$#" -eq 3 ] || fail_json "参数数量错误"
        _list_name=$2
        _pkg=$3
        case "$_list_name" in
            whitelist) _list_file="$STATE/whitelist.txt" ;;
            blacklist) _list_file="$STATE/blacklist.txt" ;;
            *) fail_json "名单类型必须为 whitelist 或 blacklist" ;;
        esac
        sr_valid_pkg "$_pkg" || fail_json "包名格式无效"
        _sr_has_flock || fail_json "当前环境缺少 FD flock，无法安全修改名单" FLOCK_UNAVAILABLE
        sr_lock_acquire || fail_json "名单锁忙，请重试"
        _list_action=$CMD
        if [ "$CMD" = list-toggle ]; then
            # The control lock excludes every supported writer. Determine the
            # action before the potentially slow protection query, then read
            # the actual edit source again after taking the daemon's list lock.
            _list_contains_status=0
            sr_list_contains "$_list_file" "$_pkg" || _list_contains_status=$?
            [ "$_list_contains_status" -ne 2 ] || { sr_lock_release; fail_json "读取名单失败"; }
            if [ "$_list_contains_status" -eq 0 ]; then _list_action=list-remove; else _list_action=list-add; fi
        fi
        if [ "$_list_action" = list-add ]; then
            ensure_protection_query
            if sr_is_core_protected "$_pkg" || is_dynamically_protected "$_pkg"; then
                sr_lock_release
                fail_json "受保护的系统核心、桌面、输入法或 Root 管理器不可加入名单"
            fi
        fi
        # Even a one-file edit must exclude a reader taking a two-file snapshot.
        # Keep ctl -> lists ordering; no slow framework query runs under lists.
        sr_lists_lock_acquire || { sr_lock_release; fail_json "名单读写锁忙，请重试"; }
        case "$_list_action" in
            list-add)
                sr_list_add "$_list_file" "$_pkg" || { sr_lock_release; fail_json "写入名单失败"; }
                if [ "$CMD" = list-toggle ]; then
                    _msg="已将 ${_pkg} 加入 ${_list_name}"
                else
                    _msg="已添加 ${_pkg} 到 ${_list_name}"
                fi
                ;;
            list-remove)
                sr_list_remove "$_list_file" "$_pkg" || { sr_lock_release; fail_json "移除失败"; }
                _msg="已从 ${_list_name} 移除 ${_pkg}"
                ;;
        esac
        sr_signal_daemon HUP 2>/dev/null || true
        sr_lock_release
        ok_json "$_msg"
        ;;
    clear-logs)
        [ "$#" -eq 1 ] || fail_json "参数数量错误"
        sr_lock_acquire || fail_json "日志锁忙，请重试"
        _sr_has_flock || { sr_lock_release; fail_json "缺少支持文件描述符的 flock，无法安全清空日志"; }
        sr_io_lock_acquire || { sr_lock_release; fail_json "日志锁忙，请重试"; }
        if ! sr_atomic_write_text "$STATE/swipereaper.log" "" 600 || ! sr_atomic_write_text "$STATE/history.tsv" "" 600; then
            sr_io_lock_release
            sr_lock_release
            fail_json "清空日志或历史记录失败"
        fi
        sr_io_lock_release
        sr_lock_release
        ok_json "日志与历史记录已清空"
        ;;
    reset-config)
        [ "$#" -eq 1 ] || fail_json "参数数量错误"
        sr_lock_acquire || fail_json "配置锁忙，请重试"
        if [ ! -r "$MODDIR/defaults/config.conf" ]; then
            sr_lock_release
            fail_json "默认配置文件缺失"
        fi
        sr_atomic_copy_file "$MODDIR/defaults/config.conf" "$STATE/config.conf" 600 || {
            sr_lock_release
            fail_json "恢复默认策略失败"
        }
        sr_signal_daemon HUP 2>/dev/null || true
        sr_lock_release
        ok_json "已恢复默认策略配置"
        ;;
    *)
        fail_json "支持的命令: status | status-lite | activity | apps | toggle-pause | set-paused | start-daemon | restart-daemon | apply-config | apply-lists | set-config | list-toggle | list-add | list-remove | clear-logs | reset-config"
        ;;
esac
