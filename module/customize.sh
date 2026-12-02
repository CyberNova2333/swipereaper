#!/system/bin/sh
# SwipeReaper installer script (Magisk / KernelSU / APatch)
# shellcheck disable=SC2034,SC2154
SKIPUNZIP=0

STATE=${SWIPEREAPER_STATE:-/data/adb/swipereaper}
if ! command -v ui_print >/dev/null 2>&1; then
    ui_print() { printf '%s\n' "$*"; }
fi
if ! command -v abort >/dev/null 2>&1; then
    abort() { ui_print "! $*"; exit 1; }
fi

ui_print "- Installing SwipeReaper (swipereaper)"

# 1. Verify arm64-v8a / aarch64 ABI
ABI_ARCH=${ARCH:-}
MACHINE=$(uname -m 2>/dev/null || true)
case "$ABI_ARCH:$MACHINE" in
    arm64:*|*:aarch64|*:arm64-v8a)
        ui_print "- Verified architecture: arm64-v8a ($MACHINE)"
        ;;
    *)
        abort "Unsupported architecture (ARCH=$ABI_ARCH, uname=$MACHINE). SwipeReaper requires arm64-v8a."
        ;;
esac

# 2. Verify native daemon binary is present
[ -f "$MODPATH/bin/swipereaperd" ] || abort "Missing bin/swipereaperd in module archive."

# 3. Share the control lock when filling missing files, preserving every
# existing user value. Isolate shared helper traps from the manager installer.
[ -r "$MODPATH/lib/common.sh" ] || abort "Missing lib/common.sh in module archive."
(
    SWIPEREAPER_MODDIR=$MODPATH
    # shellcheck disable=SC1091
    . "$MODPATH/lib/common.sh"
    sr_ensure_state_dir
) || abort "Failed to safely initialize $STATE (invalid path or busy configuration lock)."
ui_print "- Initialized missing defaults; preserved existing user settings"

# 4. Set permissions (compatible with Magisk / KSU / APatch)
if command -v set_perm_recursive >/dev/null 2>&1 && command -v set_perm >/dev/null 2>&1; then
    set_perm_recursive "$MODPATH" 0 0 0755 0644
    set_perm "$MODPATH/bin/swipereaperd" 0 0 0755
    for s in service.sh action.sh uninstall.sh control.sh; do
        [ -f "$MODPATH/$s" ] && set_perm "$MODPATH/$s" 0 0 0755
    done
    for s in "$MODPATH"/lib/*.sh; do
        [ -f "$s" ] && set_perm "$s" 0 0 0755
    done
else
    chmod -R 0755 "$MODPATH/bin" "$MODPATH/lib" 2>/dev/null || true
    chmod 0755 "$MODPATH/bin/swipereaperd" "$MODPATH/service.sh" "$MODPATH/action.sh" "$MODPATH/uninstall.sh" "$MODPATH/control.sh" 2>/dev/null || true
fi

touch "$MODPATH/skip_mount"
ui_print "- Config path: $STATE"
ui_print "- Installation complete; reboot to start SwipeReaper daemon"
