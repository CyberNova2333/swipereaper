#!/system/bin/sh
# SwipeReaper manager Action button entrypoint (Magisk / KernelSU / APatch)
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

printf '%s\n' "=== SwipeReaper 状态控制 ==="

if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
    printf '%s\n' "模块当前处于禁用或待卸载状态，无法操作。"
    exit 1
fi

sr_ensure_state_dir || {
    printf '%s\n' "无法初始化配置目录: $STATE"
    exit 1
}

sr_lock_acquire || {
    printf '%s\n' "配置锁忙，请稍后重试。"
    exit 1
}

if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
    sr_lock_release
    printf '%s\n' "模块当前处于禁用或待卸载状态，无法操作。"
    exit 1
fi

if ! sr_daemon_alive; then
    printf '%s\n' "守护进程未运行，正在启动..."
    rm -f "$STATE/paused"
    if sr_start_daemon_bg; then
        printf '%s\n' "守护进程已启动。"
    else
        sr_lock_release
        printf '%s\n' "启动守护进程失败，请检查权限或运行日志。"
        exit 1
    fi
else
    if [ -f "$STATE/paused" ]; then
        rm -f "$STATE/paused"
        sr_signal_daemon HUP 2>/dev/null || true
        printf '%s\n' "已恢复监听（运行中）。"
    else
        if ! sr_atomic_write_text "$STATE/paused" "1" 600; then
            sr_lock_release
            printf '%s\n' "写入暂停标记失败。"
            exit 1
        fi
        sr_signal_daemon HUP 2>/dev/null || true
        printf '%s\n' "已暂停划卡自动强停。"
    fi
fi

sr_lock_release

# Give daemon brief moment to flush state.json if running
sr_sleep_tick >/dev/null 2>&1 || true
sr_sleep_tick >/dev/null 2>&1 || true

_pid=$(sr_read_pid || printf '0')
_mode=$(sr_to_lower "$(sr_read_config_val MODE whitelist)")
case "$_mode" in whitelist|blacklist) : ;; *) _mode=whitelist ;; esac
_delay=$(sr_clamp_delay_ms "$(sr_read_config_val DELAY_MS 800)" 800)
_audio=$(sr_parse_bool "$(sr_read_config_val SKIP_ACTIVE_AUDIO true)" true)
_stops=$(sr_read_state_field stopCount 0)
case "$_stops" in ''|*[!0-9]*) _stops=0 ;; esac
_skips=$(sr_read_state_field skippedCount 0)
case "$_skips" in ''|*[!0-9]*) _skips=0 ;; esac
if [ -f "$STATE/paused" ]; then
    _state_label="已暂停"
else
    _state_label="运行中"
fi

printf '框架环境: %s\n' "$(sr_detect_framework)"
printf '运行状态: %s (PID: %s)\n' "$_state_label" "$_pid"
printf '当前模式: %s | 延迟: %sms | 音频保护: %s\n' "$_mode" "$_delay" "$_audio"
printf '累计强停: %s 次 | 保护跳过: %s 次\n' "$_stops" "$_skips"
printf '%s\n' "--- 最近记录 (最多 5 条) ---"
if [ -s "$STATE/history.tsv" ]; then
    _sr_cr=$(printf '\r')
    _sr_h_ts=""
    _sr_h_pkg=""
    _sr_h_out=""
    _sr_h_det=""
    tail -n 5 "$STATE/history.tsv" 2>/dev/null | while IFS= read -r _sr_row || [ -n "$_sr_row" ]; do
        _sr_row=${_sr_row%"$_sr_cr"}
        [ -n "$_sr_row" ] || continue
        sr_split_history_row "$_sr_row" || continue
        printf '%s | %s -> %s (%s)\n' "$_sr_h_ts" "$_sr_h_pkg" "$_sr_h_out" "$_sr_h_det"
    done
else
    printf '%s\n' "(暂无划卡强停记录)"
fi
