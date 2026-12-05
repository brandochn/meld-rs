#!/usr/bin/env bash
#
# Update the vendored gettext catalogs with new meld-rs msgids.
#
# The vendored catalogs are authoritative for Meld translations, so this script
# NEVER uses `msgmerge --update` (it would mark Meld's entries obsolete). It
# appends new msgids with `msgcat --use-first`, which keeps every existing
# translation, and refuses to write a catalog whose translated count drops.
#
# Usage:
#   scripts/update-po.sh                 # dry-run (default)
#   scripts/update-po.sh --check         # same as default
#   scripts/update-po.sh --write         # apply to DIR/*.po
#   scripts/update-po.sh --write --po-dir /tmp/po-copy
#
# The POT is read from DIR/meld-rs.pot when present, otherwise from
# po/meld-rs.pot. `--check` always operates on a temporary copy.

set -euo pipefail
export LC_ALL=C

# Resolve the repository root from this script so the defaults do not depend on
# the caller's working directory.
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_dir="$(cd "${script_dir}/.." && pwd)"

mode="check"
po_dir="${repo_dir}/po"

usage() {
    sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --check) mode="check" ;;
        --write) mode="write" ;;
        --po-dir)
            shift
            if [ "$#" -eq 0 ]; then
                echo "error: --po-dir requires a directory" >&2
                exit 2
            fi
            po_dir="$1"
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "error: unknown argument: $1" >&2
            exit 2
            ;;
    esac
    shift
done

if ! command -v msgcat >/dev/null 2>&1; then
    echo "error: msgcat not found (install gettext)" >&2
    exit 1
fi
if ! command -v msgfmt >/dev/null 2>&1; then
    echo "error: msgfmt not found (install gettext)" >&2
    exit 1
fi
if [ ! -d "$po_dir" ]; then
    echo "error: catalog directory not found: $po_dir" >&2
    exit 1
fi

if [ -f "$po_dir/meld-rs.pot" ]; then
    pot="$po_dir/meld-rs.pot"
elif [ -f "${repo_dir}/po/meld-rs.pot" ]; then
    pot="${repo_dir}/po/meld-rs.pot"
else
    echo "error: po/meld-rs.pot not found; run the extractor first" >&2
    exit 1
fi

tmpdir=""
temps=()
cleanup() {
    if [ "${#temps[@]}" -gt 0 ]; then
        for temp in "${temps[@]}"; do
            rm -f "$temp"
        done
    fi
    if [ -n "${tmpdir:-}" ]; then
        rm -rf "$tmpdir"
    fi
}
trap cleanup EXIT

if [ "$mode" = "check" ]; then
    tmpdir="$(mktemp -d)"
    cp "$po_dir"/*.po "$tmpdir"/
    cp "$pot" "$tmpdir/meld-rs.pot"
    po_dir="$tmpdir"
    pot="$po_dir/meld-rs.pot"
fi

translated_count() {
    msgfmt --statistics -o /dev/null "$1" 2>&1 \
        | awk '/^[0-9]+ translated message/ { print $1; exit }'
}

catalogs=0
for catalog in "$po_dir"/*.po; do
    [ -e "$catalog" ] || continue
    catalogs=$((catalogs + 1))

    before="$(translated_count "$catalog")"
    if [ -z "$before" ]; then
        echo "error: cannot read translation statistics for $catalog" >&2
        exit 1
    fi

    temp="${catalog}.new.$$"
    msgcat --use-first --sort-output "$catalog" "$pot" > "$temp"

    after="$(translated_count "$temp")"
    if [ -z "$after" ]; then
        echo "error: cannot read translation statistics for $temp" >&2
        exit 1
    fi
    if [ "$after" -lt "$before" ]; then
        echo "error: $catalog would lose translations ($before -> $after)" >&2
        exit 1
    fi
    if ! msgfmt --check -o /dev/null "$temp"; then
        echo "error: msgfmt --check failed for $temp" >&2
        exit 1
    fi

    temps+=("$temp")
done

if [ "$catalogs" -eq 0 ]; then
    echo "error: no .po catalogs found in $po_dir" >&2
    exit 1
fi

for temp in "${temps[@]}"; do
    destination="${temp%.new.$$}"
    mv "$temp" "$destination"
done
temps=()

if [ "$mode" = "check" ]; then
    echo "OK: $catalogs catalogs would be updated without losing translations"
else
    echo "OK: updated $catalogs catalogs"
fi
