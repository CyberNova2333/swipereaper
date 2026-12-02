#!/system/bin/sh
# SwipeReaper uninstall cleanup script (Magisk / KernelSU / APatch)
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

sr_stop_daemon

if [ -d "$STATE" ] && [ ! -L "$STATE" ]; then
    _purge=$(sr_read_config_val PURGE_ON_UNINSTALL false)
    _purge=$(sr_parse_bool "$_purge" false)
    rm -f "$STATE/swipereaper.pid" "$STATE/daemon.lock" "$STATE/state.json" "$STATE/paused" \
        "$STATE/.ctl.lock.flock" "$STATE/io.lock"
    rm -rf "$STATE/.ctl.lock" "$STATE/.ctl.lock.reap"

    if [ "$_purge" = "true" ] || [ -f "$STATE/.purge" ]; then
        rm -rf "$STATE"
    fi
fi
