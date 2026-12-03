#!/usr/bin/env sh
# Build static arm64-v8a swipereaperd and package flashable SwipeReaper module ZIP.
set -eu

case "$0" in
    */*) _sr_self_dir=${0%/*} ;;
    *) _sr_self_dir=. ;;
esac
ROOT_DIR=$(CDPATH='' cd -- "$_sr_self_dir" && pwd)
cd "$ROOT_DIR"

# Resolve once; use this exact version for the daemon and staged module metadata.
# shellcheck source=scripts/version.sh
. "$ROOT_DIR/scripts/version.sh"
sr_resolve_build_version "$ROOT_DIR/module/module.prop"
VERSION=$SR_VERSION
ZIP_NAME=$SR_ZIP_NAME

find_ndk() {
    for _cand in "${ANDROID_NDK_HOME:-}" "${ANDROID_NDK_ROOT:-}" "${NDK_HOME:-}"; do
        if [ -n "$_cand" ] && [ -d "$_cand/toolchains/llvm/prebuilt" ]; then
            printf '%s\n' "$_cand"
            return 0
        fi
    done

    for _sdk_root in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "$HOME/Android/Sdk" "/usr/local/lib/android/sdk" "/opt/android-sdk"; do
        if [ -z "$_sdk_root" ] || [ ! -d "$_sdk_root/ndk" ]; then
            continue
        fi
        _latest=$(find "$_sdk_root/ndk" -mindepth 1 -maxdepth 1 -type d 2>/dev/null \
            | awk -F/ '{
                v = $NF
                gsub(/[^0-9]+/, ".", v)
                sub(/^\.+/, "", v)
                split(v, p, ".")
                printf "%06d.%06d.%06d.%06d\t%s\n", p[1]+0, p[2]+0, p[3]+0, p[4]+0, $0
            }' | sort | tail -n 1 | cut -f2- || true)
        if [ -n "$_latest" ] && [ -d "$_latest/toolchains/llvm/prebuilt" ]; then
            printf '%s\n' "$_latest"
            return 0
        fi
    done
    return 1
}

NDK_DIR=$(find_ndk || true)
if [ -z "$NDK_DIR" ]; then
    echo "Error: Android NDK not found. Set ANDROID_NDK_HOME or install NDK under ~/Android/Sdk/ndk." >&2
    exit 1
fi

HOST_PREBUILT=$(find "$NDK_DIR/toolchains/llvm/prebuilt" -mindepth 1 -maxdepth 1 -type d | head -n 1 || true)
NDK_BIN="$HOST_PREBUILT/bin"
LINKER="$NDK_BIN/aarch64-linux-android26-clang"
AR_TOOL="$NDK_BIN/llvm-ar"

if [ ! -x "$LINKER" ]; then
    echo "Error: Expected NDK linker not found: $LINKER" >&2
    exit 1
fi

if ! command -v flock >/dev/null 2>&1; then
    echo "Error: Host flock is required to serialize builds in this checkout." >&2
    exit 1
fi

# Cargo releases its own lock before packaging. Keep this descriptor locked until
# the ZIP is published so another version cannot replace the binary we will copy.
# Never unlink this file: waiters must continue locking the same inode.
echo "==> Waiting for checkout build lock..."
exec 9> "$ROOT_DIR/.build.lock"
flock -x 9

# Ordinary cargo development builds use daemon/target and must not replace the
# version-injected release binary while the module package is being assembled.
BUILD_TARGET_DIR="$ROOT_DIR/daemon/target/module-build"
STAGE_DIR=
ZIP_WORK_DIR=
cleanup_build() {
    if [ -n "$STAGE_DIR" ]; then rm -rf "$STAGE_DIR"; fi
    if [ -n "$ZIP_WORK_DIR" ]; then rm -rf "$ZIP_WORK_DIR"; fi
}
trap cleanup_build 0
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

if ! rustup target list --installed 2>/dev/null | grep -qx 'aarch64-linux-android'; then
    echo "Installing Rust target aarch64-linux-android..."
    rustup target add aarch64-linux-android
fi

echo "==> Building static arm64-v8a swipereaperd using NDK: $NDK_DIR"
SWIPEREAPER_BUILD_VERSION="$SR_TAG" \
CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$LINKER" \
CARGO_TARGET_AARCH64_LINUX_ANDROID_AR="$AR_TOOL" \
RUSTFLAGS="${RUSTFLAGS:-} -D warnings -C target-feature=+crt-static -C link-arg=-Wno-unused-command-line-argument" \
cargo build \
    --manifest-path "$ROOT_DIR/daemon/Cargo.toml" \
    --target-dir "$BUILD_TARGET_DIR" \
    --release \
    --target aarch64-linux-android

BIN_PATH="$BUILD_TARGET_DIR/aarch64-linux-android/release/swipereaperd"
[ -f "$BIN_PATH" ] || { echo "Error: Compiled binary missing at $BIN_PATH" >&2; exit 1; }

BIN_INFO=$(file "$BIN_PATH" 2>/dev/null || true)
echo "==> Binary check: $BIN_INFO"
case "$BIN_INFO" in
    *"ARM aarch64"*statically*) : ;;
    *)
        echo "Error: Expected a statically linked ARM64 ELF: $BIN_INFO" >&2
        exit 1
        ;;
esac

if [ "${BUILD_DAEMON_ONLY:-0}" = "1" ]; then
    exit 0
fi

OUT_DIR="$ROOT_DIR/dist"
OUT_ZIP="$OUT_DIR/$ZIP_NAME"
if [ -L "$OUT_ZIP" ] || { [ -e "$OUT_ZIP" ] && [ ! -f "$OUT_ZIP" ]; }; then
    echo "Error: Package destination must be absent or a regular file: $OUT_ZIP" >&2
    exit 1
fi
STAGE_DIR=$(mktemp -d "${TMPDIR:-/tmp}/swipereaper-stage.XXXXXX")

mkdir -p "$OUT_DIR"
cp -a "$ROOT_DIR/module/." "$STAGE_DIR/"
awk -F= -v version="$SR_TAG" -v code="$SR_VERSION_CODE" '
    { sub(/\r$/, "", $0) }
    $1 == "version" { print "version=" version; next }
    $1 == "versionCode" { print "versionCode=" code; next }
    { print }
' "$STAGE_DIR/module.prop" > "$STAGE_DIR/module.prop.tmp"
mv "$STAGE_DIR/module.prop.tmp" "$STAGE_DIR/module.prop"
sr_check_module_prop "$STAGE_DIR/module.prop"
mkdir -p "$STAGE_DIR/bin"
cp "$BIN_PATH" "$STAGE_DIR/bin/swipereaperd"
for _lic_file in LICENSE LICENSE-ADDITIONAL_TERMS-zh-CN.md LICENSE-ADDITIONAL_TERMS-en.md ASSETS_LICENSES.md IMPLEMENTATION-GUIDE.zh-en.md; do
    cp "$ROOT_DIR/$_lic_file" "$STAGE_DIR/$_lic_file"
done

# Preserve the notices supplied by the exact toolchains used for static linkage.
mkdir -p "$STAGE_DIR/licenses"
cp "$HOST_PREBUILT/sysroot/NOTICE" "$STAGE_DIR/licenses/NOTICE-Android-sysroot.txt"
cp "$NDK_DIR/NOTICE.toolchain" "$STAGE_DIR/licenses/NOTICE-Android-toolchain.txt"
RUST_SYSROOT=$(rustc --print sysroot)
RUST_NOTICE="$RUST_SYSROOT/share/doc/rust/COPYRIGHT-library.html"
if [ ! -f "$RUST_NOTICE" ]; then
    RUST_NOTICE="$RUST_SYSROOT/share/doc/rust/COPYRIGHT.html"
fi
cp "$RUST_NOTICE" "$STAGE_DIR/licenses/COPYRIGHT-Rust.html"
if [ -d "$RUST_SYSROOT/share/doc/rust/licenses" ]; then
    cp -R "$RUST_SYSROOT/share/doc/rust/licenses" "$STAGE_DIR/licenses/rust"
fi
{
    printf 'module_version=%s\n' "$VERSION"
    printf 'module_version_code=%s\n' "$SR_VERSION_CODE"
    rustc --version
    if [ -f "$NDK_DIR/source.properties" ]; then
        awk -F= '/^Pkg.Revision/ { print "ndk_version=" $2 }' "$NDK_DIR/source.properties"
    fi
} > "$STAGE_DIR/licenses/build-toolchains.txt"

# Normalize deterministic permissions before zipping
find "$STAGE_DIR" -type d -exec chmod 0755 {} +
find "$STAGE_DIR" -type f -exec chmod 0644 {} +
chmod 0755 "$STAGE_DIR/bin/swipereaperd"
for shfile in \
    "$STAGE_DIR/customize.sh" \
    "$STAGE_DIR/service.sh" \
    "$STAGE_DIR/action.sh" \
    "$STAGE_DIR/uninstall.sh" \
    "$STAGE_DIR/control.sh" \
    "$STAGE_DIR"/lib/*.sh \
    "$STAGE_DIR/META-INF/com/google/android/update-binary"
do
    [ -f "$shfile" ] && chmod 0755 "$shfile"
done

# Compress beside the final path, then atomically publish. A failed or interrupted
# compressor must leave the previous complete package available.
ZIP_WORK_DIR=$(mktemp -d "$OUT_DIR/.swipereaper-zip.XXXXXX")
(
    cd "$STAGE_DIR"
    zip -r -9 -q "$ZIP_WORK_DIR/$ZIP_NAME" .
)
# The parent destination also makes mv reject a same-name directory that may
# have appeared after the check, instead of moving the ZIP inside that directory.
mv -f "$ZIP_WORK_DIR/$ZIP_NAME" "$OUT_DIR/"

echo "==> Built flashable module package: $OUT_ZIP"
ls -lh "$OUT_ZIP"
