#!/usr/bin/env sh
# Focused release-version contract tests; no NDK, network, or source-template edits.
set -eu

case "$0" in
    */*) _bv_self_dir=${0%/*} ;;
    *) _bv_self_dir=. ;;
esac
BV_ROOT=$(CDPATH='' cd -- "$_bv_self_dir/.." && pwd)
BV_TMP=$(mktemp -d "${TMPDIR:-/tmp}/swipereaper-version-test.XXXXXX")
trap 'rm -rf "$BV_TMP"' EXIT INT TERM

# shellcheck disable=SC1091
. "$BV_ROOT/scripts/version.sh"

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    exit 1
}

assert_equal() {
    [ "$1" = "$2" ] || fail "$3: expected [$2], got [$1]"
}

write_template() {
    printf 'id=swipereaper\nname=SwipeReaper\nversion=%s\nversionCode=%s\nauthor=CyberNova\n' \
        "$2" "$3" > "$1"
}

# Each resolver invocation runs inside the actual invoking interpreter's subshell.
# @unset@ is a test-only sentinel, so inherited release variables cannot affect cases.
set_inputs() {
    unset RELEASE_VERSION RELEASE_VERSION_CODE
    if [ "$1" != '@unset@' ]; then
        RELEASE_VERSION=$1
        export RELEASE_VERSION
    fi
    if [ "$2" != '@unset@' ]; then
        RELEASE_VERSION_CODE=$2
        export RELEASE_VERSION_CODE
    fi
}

resolve_ok() (
    _bv_name=$1
    _bv_template=$2
    _bv_input_version=$3
    _bv_input_code=$4
    _bv_expected_version=$5
    _bv_expected_code=$6
    _bv_expected_pre=$7
    set_inputs "$_bv_input_version" "$_bv_input_code"
    sr_resolve_build_version "$_bv_template" || fail "$_bv_name: resolution failed"
    assert_equal "$SR_VERSION" "$_bv_expected_version" "$_bv_name version"
    assert_equal "$SR_TAG" "v$_bv_expected_version" "$_bv_name tag"
    assert_equal "$SR_VERSION_CODE" "$_bv_expected_code" "$_bv_name versionCode"
    assert_equal "$SR_ZIP_NAME" "SwipeReaper-v$_bv_expected_version.zip" "$_bv_name ZIP"
    assert_equal "$SR_IS_PRERELEASE" "$_bv_expected_pre" "$_bv_name prerelease"
)

resolve_rejected() {
    _bv_rejected_name=$1
    if (
        set_inputs "$3" "$4"
        sr_resolve_build_version "$2"
    ) > "$BV_TMP/rejected.out" 2>&1; then
        fail "$_bv_rejected_name: invalid release metadata was accepted"
    fi
}

check_rejected() {
    _bv_check_name=$1
    if sr_check_module_prop "$2" > "$BV_TMP/rejected.out" 2>&1; then
        fail "$_bv_check_name: mismatched packaged module.prop was accepted"
    fi
}

BV_TEMPLATE="$BV_TMP/module.prop"
BV_CUSTOM="$BV_TMP/custom-code.prop"
BV_PRE="$BV_TMP/prerelease.prop"
write_template "$BV_TEMPLATE" v1.0.0 10000
write_template "$BV_CUSTOM" v1.0.0 70000
write_template "$BV_PRE" v1.2.3-rc.1+build.7 123456
cp "$BV_TEMPLATE" "$BV_TMP/original-module.prop"

echo "==> 1. Default and identical overrides preserve template metadata"
resolve_ok default "$BV_TEMPLATE" '@unset@' '@unset@' 1.0.0 10000 false
resolve_ok empty-inputs "$BV_TEMPLATE" '' '' 1.0.0 10000 false
resolve_ok source-code "$BV_CUSTOM" '@unset@' '@unset@' 1.0.0 70000 false
resolve_ok identical-bare "$BV_CUSTOM" 1.0.0 '@unset@' 1.0.0 70000 false
resolve_ok identical-tag "$BV_CUSTOM" v1.0.0 '@unset@' 1.0.0 70000 false
resolve_ok code-only "$BV_CUSTOM" '@unset@' 80000 1.0.0 80000 false

echo "==> 2. Stable overrides, metadata, and explicit versionCode"
resolve_ok stable "$BV_TEMPLATE" 2.4.6 '@unset@' 2.4.6 20406 false
resolve_ok stable-tag "$BV_TEMPLATE" v2.4.6 '@unset@' 2.4.6 20406 false
resolve_ok explicit-code "$BV_TEMPLATE" 2.4.6 456789 2.4.6 456789 false
resolve_ok metadata "$BV_TEMPLATE" 2.4.6+build-7 '@unset@' 2.4.6+build-7 20406 false
resolve_ok metadata-leading-zero "$BV_TEMPLATE" 2.4.6+001.02 '@unset@' 2.4.6+001.02 20406 false
resolve_ok explicit-large-minor "$BV_TEMPLATE" 1.100.0 21000 1.100.0 21000 false
resolve_ok explicit-large-patch "$BV_TEMPLATE" 1.0.100 10100 1.0.100 10100 false
resolve_ok zero-code "$BV_TEMPLATE" 0.0.0 0 0.0.0 0 false

echo "==> 3. Prerelease identity and explicit upgrade numbering"
resolve_rejected prerelease-needs-code "$BV_TEMPLATE" 1.2.3-rc.1 '@unset@'
resolve_rejected prerelease-metadata-needs-code "$BV_TEMPLATE" 1.2.3-rc.1+build.7 '@unset@'
resolve_ok prerelease "$BV_TEMPLATE" v1.2.3-rc.1+build.7 123456 1.2.3-rc.1+build.7 123456 true
resolve_ok valid-zero-prerelease "$BV_TEMPLATE" 0.0.0-0 0 0.0.0-0 0 true
resolve_ok valid-alphanumeric-prerelease "$BV_TEMPLATE" 1.2.3-alpha-01 123456 1.2.3-alpha-01 123456 true
resolve_ok source-prerelease "$BV_PRE" '@unset@' '@unset@' 1.2.3-rc.1+build.7 123456 true
resolve_ok identical-prerelease "$BV_PRE" 1.2.3-rc.1+build.7 '@unset@' 1.2.3-rc.1+build.7 123456 true

echo "==> 4. Integer boundaries and collision-free automatic ranges"
resolve_ok automatic-maximum "$BV_TEMPLATE" 214748.36.47 '@unset@' 214748.36.47 2147483647 false
resolve_ok explicit-maximum "$BV_TEMPLATE" 2.4.6 2147483647 2.4.6 2147483647 false
for _bv_bad_auto in 1.100.0 1.0.100 214748.36.48 214749.0.0 999999999999999999999.0.0; do
    resolve_rejected "automatic-range-$_bv_bad_auto" "$BV_TEMPLATE" "$_bv_bad_auto" '@unset@'
done
for _bv_bad_code in -1 +1 01 000 1.0 1e3 ' 1' '1 ' 2147483648 999999999999999999999; do
    resolve_rejected "noncanonical-code-$_bv_bad_code" "$BV_TEMPLATE" 2.4.6 "$_bv_bad_code"
done

echo "==> 5. SemVer grammar and literal input boundaries"
for _bv_bad_version in \
    v vv1.2.3 V1.2.3 1 1.2 1.2.3.4 01.2.3 1.02.3 1.2.03 \
    1.2.3- 1.2.3+ 1.2.3-.alpha 1.2.3-alpha. 1.2.3-alpha..1 \
    1.2.3-01 1.2.3-alpha.01 1.2.3+build..7 1.2.3+build. \
    1.2.3+.build 1.2.3+build+7 1.2.3-rc_1 ' 1.2.3' '1.2.3 ' \
    '1.2.3/path' '1.2.3-\x61'; do
    # Supply a valid code so prerelease rejection must come from invalid syntax.
    resolve_rejected "invalid-semver-$_bv_bad_version" "$BV_TEMPLATE" "$_bv_bad_version" 123456
done
resolve_rejected newline-version "$BV_TEMPLATE" "$(printf '1.2.3\ntrailing')" 123456
resolve_rejected carriage-return-version "$BV_TEMPLATE" "$(printf '1.2.3\r')" 123456
resolve_rejected tab-version "$BV_TEMPLATE" "$(printf '1.2.3\t')" 123456
resolve_rejected control-version "$BV_TEMPLATE" "$(printf '1.2.3\001')" 123456
resolve_rejected newline-code "$BV_TEMPLATE" 2.4.6 "$(printf '123\n456')"
resolve_rejected backslash-code "$BV_TEMPLATE" 2.4.6 '12\063'

echo "==> 6. Templates require unique valid version and versionCode fields"
BV_BAD="$BV_TMP/bad-template.prop"
cp "$BV_TEMPLATE" "$BV_BAD"
printf 'version=v1.0.0\n' >> "$BV_BAD"
resolve_rejected duplicate-template-version "$BV_BAD" 2.4.6 20406
cp "$BV_TEMPLATE" "$BV_BAD"
printf 'versionCode=10000\n' >> "$BV_BAD"
resolve_rejected duplicate-template-code "$BV_BAD" '@unset@' '@unset@'
printf 'id=swipereaper\nversionCode=10000\n' > "$BV_BAD"
resolve_rejected missing-template-version "$BV_BAD" 2.4.6 20406
printf 'id=swipereaper\nversion=v1.0.0\n' > "$BV_BAD"
resolve_rejected missing-template-code "$BV_BAD" 2.4.6 20406
write_template "$BV_BAD" vv1.0.0 10000
resolve_rejected invalid-template-version "$BV_BAD" 2.4.6 20406
write_template "$BV_BAD" v1.0.0 010000
resolve_rejected invalid-template-code "$BV_BAD" 2.4.6 20406
resolve_rejected missing-template-file "$BV_TMP/not-present.prop" 2.4.6 20406

echo "==> 7. Packaged metadata must match the resolved identity exactly"
(
    set_inputs v2.4.6 20406
    sr_resolve_build_version "$BV_TEMPLATE"
    BV_PACKAGED="$BV_TMP/packaged-module.prop"
    write_template "$BV_PACKAGED" v2.4.6 20406
    sr_check_module_prop "$BV_PACKAGED" || fail 'matching packaged metadata was rejected'

    write_template "$BV_PACKAGED" v1.0.0 20406
    check_rejected stale-packaged-version "$BV_PACKAGED"
    write_template "$BV_PACKAGED" 2.4.6 20406
    check_rejected missing-packaged-prefix "$BV_PACKAGED"
    write_template "$BV_PACKAGED" v2.4.6 10000
    check_rejected stale-packaged-code "$BV_PACKAGED"
    write_template "$BV_PACKAGED" v2.4.6 020406
    check_rejected noncanonical-packaged-code "$BV_PACKAGED"
    write_template "$BV_PACKAGED" v2.4.6 20406
    printf 'version=v2.4.6\n' >> "$BV_PACKAGED"
    check_rejected duplicate-packaged-version "$BV_PACKAGED"
    write_template "$BV_PACKAGED" v2.4.6 20406
    printf 'versionCode=20406\n' >> "$BV_PACKAGED"
    check_rejected duplicate-packaged-code "$BV_PACKAGED"
    printf 'id=swipereaper\nversion=v2.4.6\n' > "$BV_PACKAGED"
    check_rejected missing-packaged-code "$BV_PACKAGED"
)

echo "==> 8. Sequential resolver calls replace prior overrides without source writes"
(
    set_inputs 2.4.6 20406
    sr_resolve_build_version "$BV_TEMPLATE"
    assert_equal "$SR_TAG" v2.4.6 'first sequential tag'
    set_inputs v3.0.0-rc.2 300000
    sr_resolve_build_version "$BV_TEMPLATE"
    assert_equal "$SR_TAG" v3.0.0-rc.2 'second sequential tag'
    assert_equal "$SR_IS_PRERELEASE" true 'second sequential prerelease'
    set_inputs '@unset@' '@unset@'
    sr_resolve_build_version "$BV_TEMPLATE"
    assert_equal "$SR_TAG" v1.0.0 'restored default tag'
    assert_equal "$SR_VERSION_CODE" 10000 'restored default code'
    assert_equal "$SR_ZIP_NAME" SwipeReaper-v1.0.0.zip 'restored default ZIP'
    assert_equal "$SR_IS_PRERELEASE" false 'restored default prerelease'
)
cmp "$BV_TEMPLATE" "$BV_TMP/original-module.prop" || fail 'resolver modified the source template'
echo "All build version contract tests passed."
