#!/usr/bin/env sh
# Shared version contract for local builds and GitHub release workflows.
# Source this file, then call sr_resolve_build_version with module.prop.

sr_read_version_property() {
    awk -F= -v key="$2" '
        $1 == key {
            sub(/\r$/, "", $0)
            value = substr($0, length(key) + 2)
            count++
        }
        END {
            if (count != 1 || value == "") exit 1
            print value
        }
    ' "$1"
}

sr_resolve_build_version() {
    _sr_template_version=$(sr_read_version_property "$1" version) || {
        echo "Error: module.prop must contain exactly one nonempty version." >&2
        return 1
    }
    _sr_template_code=$(sr_read_version_property "$1" versionCode) || {
        echo "Error: module.prop must contain exactly one nonempty versionCode." >&2
        return 1
    }
    _sr_template_version=${_sr_template_version#v}
    SR_VERSION=${RELEASE_VERSION:-$_sr_template_version}
    SR_VERSION=${SR_VERSION#v}
    for _sr_version_value in "$SR_VERSION" "$_sr_template_version"; do
        case "$_sr_version_value" in
            *[!0-9A-Za-z.+-]*)
                echo "Error: version contains unsupported characters." >&2
                return 1
                ;;
        esac
    done
    case "$_sr_template_code${RELEASE_VERSION_CODE:-}" in
        *[!0-9]*)
            echo "Error: versionCode must contain only decimal digits." >&2
            return 1
            ;;
    esac
    SR_VERSION_CODE=$(awk -v version="$SR_VERSION" \
        -v source_version="$_sr_template_version" -v source_code="$_sr_template_code" \
        -v requested_code="${RELEASE_VERSION_CODE:-}" '
        function error(message) { print "Error: " message > "/dev/stderr"; exit 1 }
        function valid_code(value) {
            return value ~ /^(0|[1-9][0-9]*)$/ && length(value) <= 10 && value + 0 <= 2147483647
        }
        function valid_version(value, base, parts, count, i, pre) {
            if (length(value) > 200 || value !~ /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$/) return 0
            base = value
            sub(/\+.*/, "", base)
            if (index(base, "-") != 0) {
                pre = substr(base, index(base, "-") + 1)
                count = split(pre, parts, /[.]/)
                for (i = 1; i <= count; i++)
                    if (parts[i] ~ /^[0-9]+$/ && length(parts[i]) > 1 && substr(parts[i], 1, 1) == "0") return 0
            }
            return 1
        }
        BEGIN {
            if (!valid_version(version)) error("invalid semantic version: " version)
            if (!valid_version(source_version) || !valid_code(source_code)) error("invalid source module.prop version metadata")
            if (requested_code != "") {
                if (!valid_code(requested_code)) error("RELEASE_VERSION_CODE must be canonical decimal in 0..2147483647")
                print requested_code
                exit
            }
            if (version == source_version) {
                print source_code
                exit
            }
            base = version
            sub(/\+.*/, "", base)
            if (index(base, "-") != 0) error("a prerelease override requires explicit RELEASE_VERSION_CODE")
            split(base, part, /[.]/)
            if (length(part[1]) > 6 || length(part[2]) > 2 || length(part[3]) > 2)
                error("version exceeds automatic versionCode ranges; set RELEASE_VERSION_CODE")
            code = part[1] * 10000 + part[2] * 100 + part[3]
            if (code > 2147483647) error("automatic versionCode exceeds 2147483647; set RELEASE_VERSION_CODE")
            printf "%.0f\n", code
        }
    ') || return 1
    SR_TAG="v$SR_VERSION"
    SR_ZIP_NAME="SwipeReaper-$SR_TAG.zip"
    SR_IS_PRERELEASE=false
    case "${SR_VERSION%%+*}" in
        *-*) SR_IS_PRERELEASE=true ;;
    esac
    export SR_VERSION SR_TAG SR_VERSION_CODE SR_ZIP_NAME SR_IS_PRERELEASE
}

sr_check_module_prop() {
    awk -F= -v version="$SR_TAG" -v code="$SR_VERSION_CODE" '
        { sub(/\r$/, "", $0) }
        $1 == "version" { versions++; if ($0 != "version=" version) bad = 1 }
        $1 == "versionCode" { codes++; if ($0 != "versionCode=" code) bad = 1 }
        END { exit (versions == 1 && codes == 1 && !bad) ? 0 : 1 }
    ' "$1" || {
        echo "Error: packaged module.prop does not match the resolved release version/code." >&2
        return 1
    }
}
