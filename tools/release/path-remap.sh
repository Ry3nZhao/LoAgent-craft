# Sourced (bash, on Windows): keeps the paths of the machine that builds out of published
# programs. tools/release/release.sh uses it, and so does the Craft packages' CI
# (tools/craft-ci/public/ci/build.sh), so packages built there carry the same paths as ones
# built here (docs/design-v3/plan/community-release.md, §3 step 7 and §10).
#
#   release_paths <repository root>
#
# Sets win_home, win_root and cargo_link, and exports CARGO_HOME and the per-target RUSTFLAGS
# and CFLAGS. Panic locations and debug paths are written as ~/…, ~/.cargo/… and loagent/…, the
# debug file without its directory. The repository goes last: rustc uses the last prefix that
# matches. Per target, not RUSTFLAGS: the Craft interfaces are built for wasm32 too, whose
# linker takes no /PDBALTPATH and whose own flags (tools/apps/apps.sh, web_cargo) RUSTFLAGS
# would replace.
release_paths() {
  local real_cargo_home remap
  win_home=$(cygpath -w "$HOME")
  win_root=$(cygpath -w "$1")
  # Cargo's home is reached as C:\loagent-cargo, outside the user's directory: a crate that keeps
  # env!("CARGO_MANIFEST_DIR") as a string (PdfCraft's OCR looked for its models in its source
  # tree) would otherwise name the account, and no --remap-path-prefix reaches env!. It is a
  # junction to Cargo's home (the same directory: nothing is fetched again), here and on the CI.
  # LOAGENT_CARGO_LINK names another one (a second build beside a running one, on another
  # Cargo home); it is remapped to ~/.cargo all the same.
  cargo_link=${LOAGENT_CARGO_LINK:-${SYSTEMDRIVE:-C:}\\loagent-cargo}
  real_cargo_home=$(cygpath -w "${CARGO_HOME:-$HOME/.cargo}")
  if [ "$real_cargo_home" != "$cargo_link" ]; then
    if [ ! -e "$(cygpath -u "$cargo_link")" ]; then
      cmd //c mklink //J "$cargo_link" "$real_cargo_home" >/dev/null \
        || { echo "could not make the junction $cargo_link -> $real_cargo_home" >&2; return 1; }
    fi
    # Git Bash resolves a junction like a symbolic link.
    [ "$(cd "$(cygpath -u "$cargo_link")" && pwd -P)" = "$(cd "$(cygpath -u "$real_cargo_home")" && pwd -P)" ] \
      || { echo "$cargo_link is not a junction to Cargo's home $real_cargo_home (set LOAGENT_CARGO_LINK to another path)" >&2; return 1; }
  fi
  export CARGO_HOME="$cargo_link"
  remap="--remap-path-prefix=$win_home=~ --remap-path-prefix=$cargo_link=~/.cargo --remap-path-prefix=$win_root=loagent"
  unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
  export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="$remap -C link-arg=/PDBALTPATH:%_PDB%"
  export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="$remap"
  # The same for C and C++ compiled into them (aws-lc's __FILE__, HarfBuzz's asserts): MSVC's
  # /d1trimfile cuts the home directory off, in its long and its short (CARGO~1) spelling alike;
  # clang (wasm32) maps it to ~. Per target, as the cc crate reads them.
  export CFLAGS_x86_64_pc_windows_msvc="/d1trimfile:$win_home\\ /d1trimfile:$cargo_link\\"
  export CXXFLAGS_x86_64_pc_windows_msvc="$CFLAGS_x86_64_pc_windows_msvc"
  export CFLAGS_wasm32_unknown_unknown="-ffile-prefix-map=$win_home=~ -ffile-prefix-map=$cargo_link=~/.cargo"
  export CXXFLAGS_wasm32_unknown_unknown="$CFLAGS_wasm32_unknown_unknown"
}
