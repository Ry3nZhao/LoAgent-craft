#!/usr/bin/env bash
# One package of the matrix (.github/workflows/build.yml), on a Windows runner in Git Bash:
#
#   ci/build.sh <id> <out>
#
# 1. the tools a local release uses, at the same versions: wasm-bindgen (the one the package's
#    Cargo.lock names) and binaryen's wasm-opt (ci/tools.txt), downloaded and checked by SHA-256;
# 2. what tools/apps/apps.sh reads from Craft checkouts, from the forks at the pinned commits:
#    the app's upstream (for its craft-i18n.rev), craft-i18n at that commit, and craft-fonts at
#    ci/craft-fonts.rev. In ~/Project/Craft, as on the release machine, so any path of them that
#    ends up in a program reads ~/Project/Craft/… once remapped;
# 3. the paths remapped as a local release remaps them (tools/release/path-remap.sh);
# 4. APPS_PROFILE=release tools/apps/apps.sh build <id>, and the package's Cargo.lock must not
#    have changed;
# 5. <out>/pkg (the staged package, as apps/target/pkg/<id> after a local build),
#    <out>/SHA256SUMS (every file of pkg/) and <out>/build.json (what it was built from).
set -euo pipefail
id=$1
out=$2
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
[ -f "apps/$id/app.toml" ] || { echo "no package apps/$id" >&2; exit 1; }
mkdir -p "$out"
out=$(cd "$out" && pwd)
toml() { sed -n "s/^$2 *= *\"\(.*\)\"/\1/p" "$1" | head -1; }

# 1. Tools, into ~/.ci-tools (the workflow caches it).
tools="$HOME/.ci-tools"
tool() { # <name> <version> <url> <sha256> <path of the exe in the archive>
  local dir="$tools/$1-$2"
  if [ ! -x "$dir/$5" ]; then
    rm -rf "$dir"
    mkdir -p "$dir"
    curl -fsSL --retry 3 -o "$dir.tar.gz" "$3"
    echo "$4  $dir.tar.gz" | sha256sum -c --quiet -
    tar -xzf "$dir.tar.gz" -C "$dir"
    rm "$dir.tar.gz"
  fi
  PATH="$dir/$(dirname "$5"):$PATH"
}
if [ -f "apps/$id/web/Cargo.toml" ]; then
  want=$(grep -A1 '^name = "wasm-bindgen"$' "apps/$id/Cargo.lock" | sed -n 's/^version = "\(.*\)"/\1/p')
  while read -r name version sha url exe; do
    case "$name" in ''|'#'*) continue ;; esac
    [ "$name" = wasm-bindgen ] && [ "$version" != "$want" ] && continue
    tool "$name" "$version" "$url" "$sha" "$exe"
  done < ci/tools.txt
  [ "$(wasm-bindgen --version | awk '{print $2}')" = "$want" ] \
    || { echo "ci/tools.txt has no wasm-bindgen $want (apps/$id/Cargo.lock): add it" >&2; exit 1; }
fi

# 2. Craft checkouts.
export CRAFT_DIR="$HOME/Project/Craft"
export CRAFT_FONTS_DIR="$CRAFT_DIR/craft-fonts"
fetch() { # <repository URL> <commit> [blob filter]: <commit> alone, shallow, in $CRAFT_DIR/<name>
  local dir
  dir="$CRAFT_DIR/$(basename "$1" .git)"
  if [ ! -d "$dir/.git" ]; then
    git init -q "$dir"
    git -C "$dir" remote add origin "$1"
    if [ -n "${3:-}" ]; then
      git -C "$dir" config remote.origin.promisor true
      git -C "$dir" config remote.origin.partialclonefilter blob:none
    fi
  fi
  git -C "$dir" fetch -q --depth 1 ${3:+--filter=blob:none} origin "$2"
}
upstream=
upstream_rev=
irev=
fonts_rev=
if [ -f "apps/$id/Cargo.toml" ]; then
  upstream=$(toml "apps/$id/app.toml" repo)
  upstream_rev=$(toml "apps/$id/app.toml" rev)
  fetch "$upstream" "$upstream_rev" filter
  if irev=$(git -C "$CRAFT_DIR/$(basename "$upstream" .git)" show "$upstream_rev:craft-i18n.rev" 2>/dev/null); then
    irev=$(echo "$irev" | tr -d '[:space:]')
    fetch https://github.com/Ry3nZhao/craft-i18n "$irev"
  fi
fi
if [ -f "apps/$id/files.tsv" ] || grep -qs '^craft-fonts *= *true' "apps/$id/web/Cargo.toml"; then
  fonts_rev=$(tr -d '[:space:]' < ci/craft-fonts.rev)
  fetch https://github.com/Ry3nZhao/craft-fonts "$fonts_rev"
  git -C "$CRAFT_FONTS_DIR" -c advice.detachedHead=false checkout -q FETCH_HEAD
fi

# 3. Paths. Cargo's home is reached through C:\loagent-cargo, as on the release machine.
mkdir -p "$HOME/.cargo/registry"
# shellcheck source=../tools/release/path-remap.sh
. tools/release/path-remap.sh
release_paths "$root"
export CARGO_NET_GIT_FETCH_WITH_CLI=true

# 4. The build.
lock_before=$(sha256sum "apps/$id/Cargo.lock" 2>/dev/null | cut -d' ' -f1 || true)
start=$(date +%s)
APPS_PROFILE=release bash tools/apps/apps.sh build "$id"
seconds=$(( $(date +%s) - start ))
lock_after=$(sha256sum "apps/$id/Cargo.lock" 2>/dev/null | cut -d' ' -f1 || true)
[ "$lock_before" = "$lock_after" ] || { echo "apps/$id/Cargo.lock changed in the build: pin it in LoAgent first" >&2; git diff --stat; exit 1; }

# 5. What goes in the artifact.
rm -rf "$out/pkg"
cp -R "apps/target/pkg/$id" "$out/pkg"
(cd "$out/pkg" && find . -type f | sed 's|^\./||' | LC_ALL=C sort | xargs -d '\n' sha256sum) > "$out/SHA256SUMS"
commit=$(git rev-parse HEAD)
jq -n --arg id "$id" --arg version "$(toml "apps/$id/app.toml" version)" --arg commit "$commit" \
  --arg tree "$(git rev-parse HEAD^{tree})" --arg run "${GITHUB_RUN_ID:-}" \
  --arg upstream "$upstream" --arg upstream_rev "$upstream_rev" --arg craft_i18n "$irev" \
  --arg craft_fonts "$fonts_rev" --arg rustc "$(rustc -V)" \
  --arg wasm_bindgen "$(wasm-bindgen --version 2>/dev/null || true)" \
  --arg wasm_opt "$(wasm-opt --version 2>/dev/null || true)" --argjson seconds "$seconds" \
  '{id: $id, version: $version, commit: $commit, tree: $tree, run: $run,
    upstream: {repo: $upstream, rev: $upstream_rev}, craft_i18n: $craft_i18n, craft_fonts: $craft_fonts,
    rustc: $rustc, wasm_bindgen: $wasm_bindgen, wasm_opt: $wasm_opt, build_seconds: $seconds}' > "$out/build.json"
cat "$out/build.json"
echo "staged $id: $(du -sh "$out/pkg" | cut -f1), built in ${seconds}s"
df -h . "$HOME" 2>/dev/null || true
