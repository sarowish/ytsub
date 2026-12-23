#!/usr/bin/env bash
# Prints whether crates.io has a version of ytsub, as `published` or
# `unpublished`:
#
#   .github/crate-status.sh 0.12.0 <commit>
#
# Fails if the published crate was built from a different commit, or if
# crates.io gives an unexpected answer.
set -euo pipefail

version=$1
commit=$2

crate=$(mktemp)
trap 'rm -f "$crate"' EXIT

http_status=$(curl --silent --show-error --location \
  --retry 3 --max-time 60 --output "$crate" --write-out '%{http_code}' \
  "https://static.crates.io/crates/ytsub/ytsub-$version.crate")

case $http_status in
  200) ;;
  404)
    echo unpublished
    exit
    ;;
  *)
    echo "::error::crates.io answered with status $http_status" >&2
    exit 1
    ;;
esac

# Cargo records the commit a crate was packaged from in this file.
crate_commit=$(tar -xzOf "$crate" "ytsub-$version/.cargo_vcs_info.json" |
  jq --raw-output .git.sha1)

if [[ $crate_commit != "$commit" ]]; then
  echo "::error::ytsub $version on crates.io was built from commit $crate_commit, not $commit" >&2
  exit 1
fi

echo published
