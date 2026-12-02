#!/system/bin/sh
# SwipeReaper late_start service entrypoint (Magisk / KernelSU / APatch)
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

if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
    exit 0
fi

# Run wait + startup asynchronously so sequential service.sh runners are never stalled.
{
    _sr_boot_tries=0
    _sr_boot_max=${SWIPEREAPER_BOOT_WAIT_MAX:-90}
    case "$_sr_boot_max" in ''|*[!0-9]*) _sr_boot_max=90 ;; esac

    _sr_boot_ok=0
    while [ "$_sr_boot_tries" -lt "$_sr_boot_max" ]; do
        if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
            exit 0
        fi
        if [ "$(sr_run_query 2 "$GETPROP_CMD" sys.boot_completed 2>/dev/null)" = "1" ]; then
            _sr_boot_ok=1
            break
        fi
        sleep 2
        _sr_boot_tries=$((_sr_boot_tries + 1))
    done

    [ "$_sr_boot_ok" = "1" ] || exit 0

    # Grace delay after boot_completed so WindowManager/PackageManager settle
    sleep "${SWIPEREAPER_BOOT_DELAY:-10}"

    if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
        exit 0
    fi

    sr_ensure_state_dir || exit 1

    sr_lock_acquire || exit 1
    if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
        sr_lock_release
        exit 0
    fi
    if sr_daemon_alive; then
        sr_lock_release
        exit 0
    fi

    sr_start_daemon_bg
    _sr_start_result=$?
    sr_lock_release
    exit "$_sr_start_result"
} </dev/null >/dev/null 2>&1 &
