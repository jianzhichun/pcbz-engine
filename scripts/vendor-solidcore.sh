#!/usr/bin/env bash
# vendor-solidcore.sh <upstream dir>: SolidCraft's solidcore crate at the revision the patched upstream pins, with
# solidcraft-patches/*.patch applied, in <upstream>/vendor/solidcore-pcbz (patch 0031 points Cargo's [patch] there).
set -euo pipefail
HERE=$(cd "$(dirname "$0")/.." && pwd)
UP=$(cd "$1" && pwd)
# nothing to vendor once solidcraft-patches/ is empty (patch 0031 goes with it)
ls "$HERE"/solidcraft-patches/*.patch >/dev/null 2>&1 || { echo "no solidcraft patches: solidcore comes from the pinned revision as is"; exit 0; }
rev=$(grep -oE 'solidcore = \{ git = "https://github.com/tangency-labs/solidcraft.git", rev = "[0-9a-f]{40}"' "$UP/Cargo.toml" | grep -oE '[0-9a-f]{40}' | head -1)
[ -n "$rev" ] || { echo "no solidcore pin in $UP/Cargo.toml"; exit 1; }
work=$(mktemp -d)
git -C "$work" init -q sc
git -C "$work/sc" remote add origin https://github.com/tangency-labs/solidcraft.git
git -C "$work/sc" config core.sparseCheckout true
printf '/solidcore/crates/solidcore/src/\n/solidcore/crates/solidcore/build.rs\n' > "$work/sc/.git/info/sparse-checkout"
git -C "$work/sc" fetch -q --depth 1 --filter=blob:none origin "$rev"
git -C "$work/sc" checkout -q FETCH_HEAD
[ "$(git -C "$work/sc" rev-parse HEAD)" = "$rev" ] || { echo "fetched the wrong solidcraft commit"; exit 1; }
for p in "$HERE"/solidcraft-patches/*.patch; do git -C "$work/sc" apply --verbose "$p"; done
dest="$UP/vendor/solidcore-pcbz"
rm -rf "$dest"; mkdir -p "$dest"
cp -R "$work/sc/solidcore/crates/solidcore/src" "$work/sc/solidcore/crates/solidcore/build.rs" "$dest/"
cp "$HERE/solidcraft-patches/solidcore.Cargo.toml" "$dest/Cargo.toml"
rm -rf "$work"
echo "vendored solidcore at $rev with $(ls "$HERE"/solidcraft-patches/*.patch | wc -l) patch(es) into $dest"
