# LoAgent-craft

The Craft app packages of [LoAgent](https://github.com/Ry3nZhao/LoAgent-community), built on
GitHub Actions. Each package wraps one of the Craft editors (CadCraft, DeckCraft, DesignCraft,
EffectCraft, FigCraft, FilmCraft, GridCraft, LightCraft, PdfCraft, PhotoCraft, SoundCraft,
VectorCraft, WordCraft): its interface compiled to WebAssembly for LoAgent's side panel, and a
backend that serves the editor's tools to LoAgent's agent.

This repository is generated from LoAgent's own (private) repository: every commit here is a
copy of the files below at one of its commits. Changes are made there, not here.

| path | what |
|---|---|
| `apps/craft-*/` | one package each: `app.toml` (its manifest), the backend crate, `web/` (the interface crate, built for `wasm32-unknown-unknown`) |
| `apps/craft-web-host/` | what the interfaces share: the canvas, files through LoAgent, the agent's calls on the open editor |
| `apps/craft-runtime/` | the fonts several packages share (from craft-fonts, listed in `files.tsv`) |
| `core/crates/loagent-app-sdk/` | what a package's backend needs from LoAgent: the launch contract, the manifest, the socket |
| `tools/apps/apps.sh` | how a package is built and staged (`APPS_PROFILE=release tools/apps/apps.sh build <id>`) |
| `tools/release/path-remap.sh` | the path remapping release builds use, so programs carry no path of the machine that built them |
| `ci/`, `.github/workflows/build.yml` | the build on Actions |

## Upstream

The editors are [storytold](https://github.com/storytold)'s Craft projects. The packages build
them from forks under [Ry3nZhao](https://github.com/Ry3nZhao), at the commits each package's
`app.toml` (`[upstream]`) and `Cargo.toml` pin; a fork carries a LoAgent fix only where a
package needs one.

## Building

Run the workflow **Build Craft packages** (Actions, or
`gh workflow run build.yml -f apps=all`). Each package is one Windows job; its artifact holds:

- `pkg/`: the staged package, as `tools/apps/apps.sh build` leaves it;
- `SHA256SUMS`: every file of `pkg/`;
- `build.json`: the commit of this repository, the upstream commits, and the tool versions.

The packages are packed, signed and published by LoAgent's release script on the release
machine; no key is ever used here.

## Licence

The code in this repository is under the MIT licence (`LICENSE`). The Craft projects it builds
on, and their dependencies, are under their own licences (MIT or Apache-2.0 for the editors, the
SIL Open Font Licence for the fonts); a LoAgent release lists them all in its
`THIRD-PARTY-NOTICES.txt`.
