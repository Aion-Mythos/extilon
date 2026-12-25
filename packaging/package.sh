#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Makes the files to download, in dist/: a package for Arch Linux, its source
# code, and checksums. Packages the last commit, not uncommitted changes.
set -eu

cd "$(dirname "$0")/.."
root=$PWD
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
grep -qx "pkgver=$version" packaging/PKGBUILD || {
  echo "packaging/PKGBUILD has another version than Cargo.toml ($version)" >&2
  exit 1
}

# Not inside the project: makepkg writes the name of this folder into the package.
work=$(mktemp -d /var/tmp/extilon-package.XXXXXX)
trap 'rm -rf "$work"' EXIT
git archive --prefix="extilon-$version/" -o "$work/extilon-$version.tar.gz" HEAD
git show HEAD:packaging/PKGBUILD > "$work/PKGBUILD"

mkdir -p "$root/dist"
(cd "$work" && PKGDEST=$work SRCDEST=$work BUILDDIR=$work makepkg --force)
cp "$work"/extilon-"$version"* "$root/dist/"
cd "$root/dist"
sha256sum extilon-"$version"* > SHA256SUMS
ls -lh
