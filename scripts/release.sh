#!/usr/bin/env bash
# Releases runecord: tests, builds, tags, publishes on GitHub and updates both AUR packages.
#
#   scripts/release.sh VERSION [NOTES.md]
#
# NOTES.md is the top of the release notes; without it, they list the commits since the last
# release. Steps already done are skipped, so after a failure run the same command again.
#
# It builds on this machine unless a shell on another one is configured, a command that takes
# the script to run as its last argument:
#
#   git config runecord.buildShell "ssh builder"
set -euo pipefail

say() { printf '\n\033[1m==> %s\033[0m\n' "$*"; }
die() { printf 'release: %s\n' "$*" >&2; exit 1; }

version=${1:-} notes=${2:-}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "usage: scripts/release.sh VERSION [NOTES.md]"
[[ -z $notes || -f $notes ]] || die "no such file: $notes"
[[ -z $notes ]] || notes=$(realpath "$notes")
cd "$(dirname "${BASH_SOURCE[0]}")/.."

tag=v$version
name=runecord-$version-x86_64
tarball=$name-linux.tar.gz
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

build_shell() {
  local shell
  shell=$(git config runecord.buildShell || echo "bash -c")
  # The setting is a command line, so it is split into words.
  $shell "$1"
}

# Runs on the build machine. Reads the source on stdin; leaves the program in $1/runecord.
build_script=$(cat <<'EOF'
set -euo pipefail
rm -rf "$dir"; mkdir -p "$dir/src"; cd "$dir/src"
tar -xzf -
if ! pkg-config --exists libudev; then
  # Debian without libudev-dev and without root: unpack the headers here.
  (cd "$dir" && apt-get download libudev-dev >/dev/null && dpkg -x libudev-dev_*.deb udev)
  pc=$(find "$dir/udev" -name libudev.pc)
  lib=$(dirname "$(find "$dir/udev" -name libudev.so)")
  ln -sf "/${lib#"$dir"/udev/}/libudev.so.1" "$lib/libudev.so"
  sed -i "s|^prefix=.*|prefix=$dir/udev/usr|; s|^libdir=.*|libdir=$lib|; s|^includedir=.*|includedir=$dir/udev/usr/include|" "$pc"
  export CPATH=$dir/udev/usr/include PKG_CONFIG_PATH=$(dirname "$pc") RUSTFLAGS="-L $lib"
fi
export CARGO_TARGET_DIR=$dir/target CARGO_INCREMENTAL=0
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
quiet() { "$@" >"$dir/log" 2>&1 || { tail -60 "$dir/log" >&2; exit 1; }; }
quiet cargo test --locked
grep '^test result' "$dir/log"
rm -rf "$dir/target/debug"
quiet cargo build --locked --release --bin runecord
mv "$dir/target/release/runecord" "$dir/runecord"
EOF
)

bump() {
  [[ $current != "$version" ]] || return 0
  sed -i "0,/^version = /s/^version = .*/version = \"$version\"/" Cargo.toml
  sed -i "/^name = \"runecord\"\$/{n;s/.*/version = \"$version\"/}" Cargo.lock
  git commit -q -m "chore: bump runecord version to $version" -- Cargo.toml Cargo.lock
}

write_notes() {
  local since sum
  sum=$(sha256sum "$tmp/$tarball" | cut -d' ' -f1)
  if [[ -n $notes ]]; then
    cat "$notes"
  else
    since=$(git describe --tags --abbrev=0 --match 'v*' "$commit^")
    printf '## Highlights\n\n'
    git log --reverse --format='- %s' "$since..$commit" | grep -v '^- chore: '
  fi
  cat <<EOF

## Download

The Linux x86_64 archive contains the executable, \`LICENSE\`, \`README.md\`, and \`THIRD_PARTY_NOTICES.txt\`.

SHA-256: \`$sum\`

## Important

This is an unofficial personal Discord client using user tokens. Discord does not officially support user-token clients; automating a normal user account may violate Discord's Terms of Service and can lead to account restriction or termination. This project is not affiliated with or endorsed by Discord. Use at your own risk.
EOF
}

publish_github() {
  local dir=/dev/shm/runecord-release file
  if ! git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    bump
    commit=$(git rev-parse HEAD)
  else
    commit=$(git rev-parse "$tag^{commit}")
  fi

  say "Testing and building $version (about 7 minutes)"
  git archive --format=tar.gz "$commit" | build_shell "dir=$dir; $build_script"
  mkdir "$tmp/$name"
  build_shell "gzip -c $dir/runecord" | gunzip >"$tmp/$name/runecord"
  build_shell "rm -rf $dir"
  chmod 755 "$tmp/$name/runecord"
  for file in LICENSE README.md THIRD_PARTY_NOTICES.txt; do
    git show "$commit:$file" >"$tmp/$name/$file"
  done
  tar -C "$tmp" --owner=0 --group=0 -czf "$tmp/$tarball" "$name"
  write_notes >"$tmp/notes.md"

  say "Publishing $tag on GitHub"
  git rev-parse -q --verify "refs/tags/$tag" >/dev/null ||
    git tag -a "$tag" -m "runecord $version" "$commit"
  if git merge-base --is-ancestor "$commit" origin/master; then
    git push origin "$tag"
  else
    git push --atomic origin "$commit:refs/heads/master" "$tag"
  fi
  gh release create "$tag" "$tmp/$tarball" --verify-tag --title "runecord $version" --notes-file "$tmp/notes.md"
}

# Updates one AUR package from packaging/aur.
publish_aur() {
  local pkg=$1 pkgver=$2 sum=${3:-} dir=$tmp/aur/$1
  git clone -q "ssh://aur@aur.archlinux.org/$pkg.git" "$dir"
  cp "packaging/aur/$pkg/PKGBUILD" packaging/aur/runecord.{desktop,svg} "$dir"
  sed -i "s/^pkgver=.*/pkgver=$pkgver/; s/'SKIP' # set by .*/'$sum'/" "$dir/PKGBUILD"
  (
    cd "$dir"
    makepkg --printsrcinfo >.SRCINFO
    if git diff --quiet; then
      echo "$pkg is already at $pkgver"
      exit
    fi
    # The binary package only downloads and packs, so try it before anyone else does.
    [[ -z $sum ]] || PKGDEST=$tmp SRCDEST=$tmp BUILDDIR=$tmp/makepkg makepkg --nodeps --noconfirm
    git add PKGBUILD .SRCINFO runecord.desktop runecord.svg
    git commit -q -m "Update to $version"
    git push -q origin HEAD:master
    echo "$pkg is now $pkgver"
  )
}

say "Checking"
current=$(sed -n '0,/^version = /s/^version = "\(.*\)"/\1/p' Cargo.toml)
[[ $(printf '%s\n' "$current" "$version" | sort -V | tail -1) == "$version" ]] ||
  die "$version is older than $current"
for tool in gh makepkg git; do command -v "$tool" >/dev/null || die "$tool is missing"; done
[[ $(git branch --show-current) == master ]] || die "not on master"
[[ -z $(git status --porcelain --untracked-files=no) ]] || die "commit or undo your changes first"
git fetch -q --tags origin
git merge-base --is-ancestor origin/master HEAD || die "master is behind GitHub; pull first"
gh auth status >/dev/null 2>&1 || die "not logged in to GitHub; run: gh auth login"
for pkg in runecord-bin runecord-git; do
  git ls-remote -q "ssh://aur@aur.archlinux.org/$pkg.git" >/dev/null || die "can't reach the AUR over SSH"
done

if gh release view "$tag" >/dev/null 2>&1; then
  echo "$tag is already on GitHub"
else
  publish_github
fi

say "Updating the AUR"
gh release download "$tag" --pattern "$tarball" --output "$tmp/released.tar.gz"
sum=$(sha256sum "$tmp/released.tar.gz" | cut -d' ' -f1)
publish_aur runecord-bin "$version" "$sum"
publish_aur runecord-git "$version.r$(git rev-list --count "$tag").g$(git rev-parse --short "$tag^{commit}")"

say "Released runecord $version"
