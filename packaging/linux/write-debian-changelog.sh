#!/usr/bin/env bash
set -euo pipefail

package="${1:?package name}"
version="$(sed -n -E 's/^version = "([^"]+)".*/\1/p' "${package}/Cargo.toml" | head -n1)"
if [[ -z "${version}" ]]; then
    echo "could not read package version for ${package}" >&2
    exit 1
fi

output="target/debian-changelog/${package}.changelog.Debian"
mkdir -p "$(dirname "${output}")"
changelog_version="${version}-1"
date_header="$(LC_ALL=C date -R)"

cat >"${output}" <<EOF
${package} (${changelog_version}) unstable; urgency=medium

  * Release ${version}.

 -- Ellie Pratt <ellie@skfl.tech>  ${date_header}
EOF
