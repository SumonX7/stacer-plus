#!/usr/bin/env bash
# Verify an explicitly supplied RPM or download the versioned release asset.
set -euo pipefail

VERSION="1.2.5"
RPM_NAME="Stacer.Plus-${VERSION}-1.x86_64.rpm"
URL="https://github.com/SumonX7/stacer-plus/releases/download/v${VERSION}/${RPM_NAME}"

fail() {
    echo "Stacer Plus: $*" >&2
    exit 1
}

verify_only=false
if [[ ${1:-} == --verify-only ]]; then
    verify_only=true
    shift
fi
[[ $# -le 1 ]] || fail "Usage: install.sh [--verify-only] [path/to/package.rpm]"
[[ $(uname -m) == x86_64 ]] || fail "This package requires x86_64."
expected=${STACER_PLUS_SHA256:-}
[[ $expected =~ ^[a-fA-F0-9]{64}$ ]] || fail "Set STACER_PLUS_SHA256 to the RPM SHA-256 obtained from a trusted, independent source."
command -v rpm >/dev/null || fail "The rpm tool is required for verification."

# Verify a private copy so replacing the supplied file cannot change the input
# passed to the package manager. Never infer trust from a neighbouring manifest.
temp_dir=$(mktemp -d /tmp/stacer-plus-install.XXXXXXXX)
trap 'rm -rf -- "$temp_dir"' EXIT
package="$temp_dir/$RPM_NAME"
if [[ $# == 1 ]]; then
    [[ -f $1 && ! -L $1 ]] || fail "Expected a regular RPM file: $1"
    cp -- "$1" "$package"
else
    curl --proto '=https' --proto-redir '=https' -fsSL -o "$package" "$URL" || fail "Could not download $RPM_NAME."
fi

digest=$(sha256sum < "$package")
[[ ${digest%% *} == "${expected,,}" ]] || fail "SHA-256 mismatch. Installation stopped."
rpm -K "$package" || fail "RPM integrity check failed."
format='%{NAME} %{VERSION} %{RELEASE} %{ARCH}'
identity="stacer-plus $VERSION 1 x86_64"
metadata=$(rpm -qp --qf "$format" "$package") || fail "Cannot read the RPM header."
[[ $metadata == "$identity" ]] || fail "Unexpected package identity: $metadata"
echo "Verified SHA-256 and package identity: $identity"
if $verify_only; then
    exit 0
fi

elevate=()
if (( EUID != 0 )); then
    if command -v sudo >/dev/null; then
        elevate=(sudo)
    elif command -v doas >/dev/null; then
        elevate=(doas)
    else
        fail "System installation requires sudo, doas or root."
    fi
fi
if command -v zypper >/dev/null; then
    "${elevate[@]}" zypper install "$package"
elif command -v dnf >/dev/null; then
    "${elevate[@]}" dnf install --setopt=localpkg_gpgcheck=1 "$package"
else
    fail "System installation requires Zypper or DNF."
fi
installed=$(rpm -q --qf "$format" stacer-plus) || fail "Could not confirm installation."
[[ $installed == "$identity" && -x /usr/bin/stacer-plus ]] || fail "Could not confirm the installed version and executable."
echo "Stacer Plus $VERSION is installed."
