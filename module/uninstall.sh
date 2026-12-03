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

# Validate before even reading/removing a PID through this path.
[ ! -L "$STATE" ] || exit 1
[ -e "$STATE" ] || exit 0
[ -d "$STATE" ] || exit 1
# Stopping is safe without reading policy. Preserve an unrecoverable pending
# transaction for a later repair unless the user's purge option is enabled.
sr_control_lock_acquire || exit 1
sr_stop_daemon || { sr_lock_release; exit 1; }

if [ -d "$STATE" ] && [ ! -L "$STATE" ]; then
    _purge=$(sr_read_config_val PURGE_ON_UNINSTALL false)
    _purge=$(sr_parse_bool "$_purge" false)
    rm -f "$STATE/swipereaper.pid" "$STATE/state.json" "$STATE/paused"
    # Keep lock inodes stable while queued callers may still hold descriptors.

    if [ "$_purge" = "true" ] || [ -f "$STATE/.purge" ]; then
        rm -rf "$STATE"
    fi
fi

sr_lock_release
