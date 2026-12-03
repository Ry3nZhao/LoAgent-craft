#!/usr/bin/env bash
# App packages under apps/ (design v3, V4.6): each is its own Cargo workspace.
#
#   tools/apps/apps.sh build   [id…]   build the backends and stage packages in apps/target/pkg/<id>
#   tools/apps/apps.sh install [id…]   build, stage, and install into LoAgent's home
#                                      (LOAGENT_HOME, default ~/.loagent) with `loagentd apps install`
#   tools/apps/apps.sh check   [id…]   fmt, clippy and tests of each package (and of a JS
#                                      interface with a `test` script, apps/<id>/ui)
#
# With no ids: every apps/<id>/app.toml. APPS_PROFILE=release builds with --release
# (tools/apps/release.sh does). `install` also installs the runtime packages an app requires
# ([requires] runtimes) when they are not among the ids, before the apps.
#
# A package with an interface (apps/<id>/web, design v3 S2-8) also gets it built to wasm and
# staged in pkg/<id>/ui with its index.js. APPS_WASM_OPT=1 runs wasm-opt -Oz on it (about four
# minutes per app; smaller download, for releases); an interface crate can ask for it always
# (`wasm-opt = true` in [package.metadata.loagent]).
#
# A runtime package ([runtime] in app.toml, no Cargo.toml: apps/craft-runtime) is staged from
# its files.tsv. An app with an apps/<id>/package.sh (apps/motion) has it run after the cargo
# build, with PKG (the staging directory), PROFILE and TARGET (the cargo target directory).
#
# Large files of the interface and runtime packages (≥ 256 KB: wasm, js, fonts) are stored
# gzip'd (<name>.gz); loagentd sends them as they are with Content-Encoding: gzip (S3-3).
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
cmd=${1:-}
shift || true
ids=("$@")
if [ ${#ids[@]} -eq 0 ]; then
  for m in "$root"/apps/*/app.toml; do ids+=("$(basename "$(dirname "$m")")"); done
fi

# Local clones of the Craft repositories (read only: interface builds take files from the
# pinned commits with git show / git archive): CRAFT_DIR, else ~/Projects/Craft, else a Craft
# folder beside this checkout.
if [ -z "${CRAFT_DIR:-}" ]; then
  CRAFT_DIR=$HOME/Projects/Craft
  [ -d "$CRAFT_DIR" ] || [ ! -d "$root/../Craft" ] || CRAFT_DIR=$(cd "$root/../Craft" && pwd)
fi

# A craft-fonts checkout: the fonts of the craft-runtime package (apps/craft-runtime/files.tsv),
# and the faces some upstream web builds embed (`craft-fonts = true`).
CRAFT_FONTS_DIR=${CRAFT_FONTS_DIR:-$CRAFT_DIR/craft-fonts}

# Where cargo builds package $1: apps/target (apps/.cargo/config.toml), or the package's own
# target-dir (apps/motion); CARGO_TARGET_DIR overrides both, to share another checkout's build.
# Staged packages are always in apps/target/pkg.
target_of() {
  local own
  if [ -n "${CARGO_TARGET_DIR:-}" ]; then
    echo "$CARGO_TARGET_DIR"
  elif own=$(sed -n 's/^target-dir *= *"\(.*\)"/\1/p' "$root/apps/$1/.cargo/config.toml" 2>/dev/null) && [ -n "$own" ]; then
    echo "$root/apps/$1/$own"
  else
    echo "$root/apps/target"
  fi
}

profile=${APPS_PROFILE:-debug}
case "$profile" in
  debug) cargo_profile=() ;;
  release) cargo_profile=(--release) ;;
  *) echo "APPS_PROFILE must be debug or release" >&2; exit 2 ;;
esac

# Programs end in .exe on Windows (Git Bash); the manifest's command stays without it, and
# loagentd finds the file with it.
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) exe=.exe ;; *) exe= ;; esac

backend_of() { sed -n 's/^command *= *"\(.*\)"/\1/p' "$root/apps/$1/app.toml" | head -1; }
is_runtime() { grep -q '^\[runtime\]' "$root/apps/$1/app.toml"; }
# The runtime packages app $1 requires ([requires] runtimes = ["…", …]).
requires_of() {
  sed -n '/^\[requires\]/,/^\[/s/^runtimes *= *\[\(.*\)\]/\1/p' "$root/apps/$1/app.toml" | tr -d '" ' | tr ',' '\n' | sed '/^$/d'
}
# Stores the files of directory $1 that are 256 KB or larger (wasm, js, fonts) gzip'd: <name>.gz
# in place of <name>. loagentd serves them with Content-Encoding: gzip.
pack_dir() {
  [ -d "$1" ] || return 0
  find "$1" -type f -size +255k \( -name '*.wasm' -o -name '*.js' -o -name '*.mjs' -o -name '*.otf' \
    -o -name '*.ttf' -o -name '*.ttc' -o -name '*.json' \) -print0 |
    while IFS= read -r -d '' f; do gzip -9 -n -f "$f"; done
}

build() {
  local id=$1 cmdpath bin pkg target
  target=$(target_of "$id")
  pkg="$root/apps/target/pkg/$id"
  rm -rf "$pkg"
  mkdir -p "$pkg"
  cp "$root/apps/$id/app.toml" "$pkg/"
  if is_runtime "$id"; then
    build_runtime "$id" "$pkg"
    echo "staged $pkg"
    return
  fi
  (cd "$root/apps/$id" && cargo build --quiet ${cargo_profile[@]+"${cargo_profile[@]}"})
  cmdpath=$(backend_of "$id")
  bin=$(basename "$cmdpath")
  mkdir -p "$pkg/$(dirname "$cmdpath")"
  cp "$target/$profile/$bin$exe" "$pkg/$cmdpath$exe"
  build_ui "$id"
  if [ -x "$root/apps/$id/package.sh" ]; then
    (cd "$root/apps/$id" && PKG="$pkg" PROFILE="$profile" TARGET="$target" ./package.sh)
  fi
  pack_dir "$pkg/ui"
  echo "staged $pkg"
}

# A runtime package: the files its files.tsv lists, checked against their SHA-256.
build_runtime() {
  local id=$1 pkg=$2 dest src sum have
  while IFS=$'\t' read -r dest src sum; do
    case "$dest" in ''|'#'*) continue ;; esac
    if [ ! -f "$CRAFT_FONTS_DIR/$src" ]; then
      echo "error: $id: $CRAFT_FONTS_DIR/$src is missing (set CRAFT_FONTS_DIR to a craft-fonts checkout)" >&2
      exit 1
    fi
    if [ "$sum" != "-" ]; then
      # sha256sum on Linux and Git Bash (the CI's has no shasum), shasum on macOS.
      if command -v sha256sum >/dev/null; then
        have=$(sha256sum "$CRAFT_FONTS_DIR/$src" | awk '{print $1}')
      else
        have=$(shasum -a 256 "$CRAFT_FONTS_DIR/$src" | awk '{print $1}')
      fi
      if [ "$have" != "$sum" ]; then
        echo "error: $id: $CRAFT_FONTS_DIR/$src is not the expected file (sha256 $have)" >&2
        exit 1
      fi
    fi
    mkdir -p "$pkg/files/$(dirname "$dest")"
    cp "$CRAFT_FONTS_DIR/$src" "$pkg/files/$dest"
  done < "$root/apps/$id/files.tsv"
  pack_dir "$pkg/files"
}

web_crate() { sed -n 's/^name *= *"\(.*\)"/\1/p' "$root/apps/$1/web/Cargo.toml" | head -1; }

# Runs cargo on the interface crate of package $1 (in the package's workspace). A crate that
# says `craft-fonts = true` (in [package.metadata.loagent]) gets CRAFT_FONTS_DIR, for upstream
# font crates that embed their web faces from a craft-fonts checkout (DeckCraft's has none
# without it).
web_cargo() {
  local id=$1 flags vars=()
  shift
  # `rustflags = "…"`: rustc flags for the wasm target, as the app's own web build sets them
  # (FigCraft's +simd128), after any the caller set (tools/release/release.sh's path remapping).
  flags=$(web_meta "$id" rustflags)
  flags="${CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS:-}${CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS:+${flags:+ }}$flags"
  [ -n "$flags" ] && vars+=("CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS=$flags")
  if grep -q '^craft-fonts *= *true' "$root/apps/$id/web/Cargo.toml"; then
    vars+=("CRAFT_FONTS_DIR=$CRAFT_FONTS_DIR")
  fi
  (cd "$root/apps/$id" && env ${vars[@]+"${vars[@]}"} cargo "$@")
}

# A string from the interface crate's [package.metadata.loagent] of package $1 ("" when unset):
#   profile = "wasm-release"      the cargo profile (default release; the package's Cargo.toml
#                                 defines it, copied from upstream's)
#   rustflags = "-C …"            see web_cargo
#   wasm-opt-flags = "--enable-…" more wasm-opt flags (features the profile strips from the wasm)
web_meta() {
  sed -n '/^\[package\.metadata\.loagent\]/,/^\[/s/^'"$2"' *= *"\(.*\)"/\1/p' "$root/apps/$1/web/Cargo.toml" | head -1
}

build_ui() {
  local id=$1 web="$root/apps/$1/web" ui="$root/apps/target/pkg/$1/ui" crate lib want have
  [ -f "$web/Cargo.toml" ] || return 0
  crate=$(web_crate "$id")
  lib=${crate//-/_}
  want=$(grep -A1 '^name = "wasm-bindgen"$' "$root/apps/$id/Cargo.lock" | sed -n 's/^version = "\(.*\)"/\1/p')
  have=$(wasm-bindgen --version 2>/dev/null | awk '{print $2}')
  if [ "$have" != "$want" ]; then
    echo "error: $id needs wasm-bindgen $want (have: ${have:-none}): cargo install wasm-bindgen-cli --version $want --locked" >&2
    exit 1
  fi
  # The interface translations: craft-i18n at the commit upstream pins in craft-i18n.rev. Apps
  # without one say in `translations` (in [package.metadata.loagent]) whether theirs are
  # compiled into the code ("builtin") or the interface is English only ("english").
  local repo rev irev idir translations
  translations=$(web_meta "$id" translations)
  repo=$(sed -n 's/^repo *= *"\(.*\)"/\1/p' "$root/apps/$id/app.toml" | head -1)
  rev=$(sed -n 's/^rev *= *"\(.*\)"/\1/p' "$root/apps/$id/app.toml" | head -1)
  if irev=$(git -C "$CRAFT_DIR/$(basename "$repo")" show "$rev:craft-i18n.rev" 2>/dev/null) && [ -n "$irev" ]; then
    irev=$(echo "$irev" | tr -d '[:space:]')
    idir="$root/apps/target/craft-i18n/$irev"
    if [ ! -d "$idir/locales" ]; then
      mkdir -p "$idir"
      git -C "$CRAFT_DIR/craft-i18n" archive "$irev" | tar -x -C "$idir"
    fi
    export CRAFT_I18N_DIR="$idir"
  else
    unset CRAFT_I18N_DIR
    case "$translations" in
      builtin) ;;
      english) echo "note: $id: the interface is English only (upstream has no translations it can use)" >&2 ;;
      craft-i18n) echo "warning: $id: no craft-i18n.rev at $rev in $CRAFT_DIR/$(basename "$repo"); the interface will be English only" >&2 ;;
      *) echo "note: $id: no craft-i18n.rev at $rev, and its web crate does not say translations = \"builtin\" or \"english\"" >&2 ;;
    esac
  fi
  local profile
  profile=$(web_meta "$id" profile)
  profile=${profile:-release}
  web_cargo "$id" build --quiet --profile "$profile" --target wasm32-unknown-unknown -p "$crate"
  mkdir -p "$ui"
  wasm-bindgen --target web --weak-refs --out-dir "$ui" --out-name "$lib" \
    "$(target_of "$id")/wasm32-unknown-unknown/$profile/$lib.wasm"
  # A crate that says `wasm-opt = true` (in [package.metadata.loagent]) always gets it: GridCraft's
  # wasm as rustc leaves it crashes WebKit's optimizing compiler (embed-office.md).
  if [ -n "${APPS_WASM_OPT:-}" ] || grep -q '^wasm-opt *= *true' "$web/Cargo.toml"; then
    wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
      --enable-reference-types --enable-multivalue --enable-mutable-globals \
      $(web_meta "$id" wasm-opt-flags) "$ui/${lib}_bg.wasm" -o "$ui/${lib}_bg.opt.wasm"
    mv "$ui/${lib}_bg.opt.wasm" "$ui/${lib}_bg.wasm"
  fi
  cp "$web/index.js" "$ui/"
  # Files the interface loads beside its module (an audio worklet, a worker script): web/assets.
  if [ -d "$web/assets" ]; then cp -R "$web/assets/." "$ui/"; fi
}

case "$cmd" in
  build)
    for id in "${ids[@]}"; do build "$id"; done ;;
  install)
    (cd "$root/core" && cargo build --quiet -p loagentd)
    # Runtime packages first: the ones asked for, then those the apps require.
    order=()
    for id in "${ids[@]}"; do is_runtime "$id" && order+=("$id"); done
    for id in "${ids[@]}"; do
      while IFS= read -r r; do
        [[ " ${order[*]-} " == *" $r "* ]] || order+=("$r")
      done < <(requires_of "$id")
    done
    for id in "${ids[@]}"; do is_runtime "$id" || order+=("$id"); done
    for id in "${order[@]}"; do
      build "$id"
      "$root/core/target/debug/loagentd" apps install "$root/apps/target/pkg/$id"
    done ;;
  check)
    echo "== craft-web-host"
    (cd "$root/apps/craft-web-host" && cargo fmt --check && cargo clippy --quiet --all-targets -- -D warnings \
      && cargo clippy --quiet --target wasm32-unknown-unknown -- -D warnings && cargo test --quiet)
    for id in "${ids[@]}"; do
      echo "== $id"
      if [ ! -f "$root/apps/$id/Cargo.toml" ]; then
        # A runtime package: nothing to compile; its file list must be there.
        is_runtime "$id" && [ -f "$root/apps/$id/files.tsv" ] || { echo "$id: no Cargo.toml and not a runtime package" >&2; exit 1; }
        continue
      fi
      (cd "$root/apps/$id" && cargo fmt --all --check && cargo clippy --quiet --workspace --all-targets -- -D warnings && cargo test --quiet --workspace)
      if [ -f "$root/apps/$id/web/Cargo.toml" ]; then
        web_cargo "$id" clippy --quiet --release --target wasm32-unknown-unknown -p "$(web_crate "$id")" -- -D warnings
      fi
      # A JS interface with its own tests (apps/bots/ui): `pnpm test` in it.
      if [ -f "$root/apps/$id/ui/package.json" ] && grep -q '"test"' "$root/apps/$id/ui/package.json"; then
        [ -d "$root/apps/$id/ui/node_modules" ] || pnpm --dir "$root/apps/$id/ui" install --frozen-lockfile
        pnpm --dir "$root/apps/$id/ui" test
      fi
    done ;;
  *)
    sed -n '2,15p' "$0"; exit 2 ;;
esac
