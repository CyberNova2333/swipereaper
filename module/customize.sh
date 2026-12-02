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

# 3. Initialize persistent config directory without overwriting existing user settings
[ ! -L "$STATE" ] || abort "Refusing symlink state directory: $STATE"
if [ -e "$STATE" ] && [ ! -d "$STATE" ]; then
    abort "State path exists and is not a directory: $STATE"
fi
mkdir -p "$STATE" || abort "Failed to create $STATE"
[ ! -L "$STATE" ] || abort "Refusing symlink state directory: $STATE"
chmod 700 "$STATE"

for cfg_file in config.conf whitelist.txt blacklist.txt; do
    [ ! -L "$STATE/$cfg_file" ] || abort "Refusing symlink config file: $STATE/$cfg_file"
    if [ ! -f "$STATE/$cfg_file" ]; then
        if [ -f "$MODPATH/defaults/$cfg_file" ]; then
            _sr_tmp=""
            if command -v mktemp >/dev/null 2>&1; then
                _sr_old_umask=$(umask)
                umask 077
                _sr_tmp=$(mktemp "$STATE/.${cfg_file}.tmp.XXXXXX" 2>/dev/null || true)
                umask "$_sr_old_umask"
            fi
            if [ -z "$_sr_tmp" ]; then
                _sr_tmp="$STATE/.${cfg_file}.tmp.$$"
                (umask 077 && set -C && : > "$_sr_tmp") 2>/dev/null || abort "Failed to stage $cfg_file"
            fi
            if ! cp "$MODPATH/defaults/$cfg_file" "$_sr_tmp" || ! chmod 600 "$_sr_tmp" || ! mv -f "$_sr_tmp" "$STATE/$cfg_file"; then
                rm -f "$_sr_tmp" 2>/dev/null || true
                abort "Failed to initialize $cfg_file"
            fi
            ui_print "- Initialized default $cfg_file"
        fi
    else
        ui_print "- Preserved existing $cfg_file"
    fi
done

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
