# pcbz-engine

Builds `pcbcraft-cli`, the headless MCP engine of [PCBCraft](https://github.com/tangency-labs/pcbcraft),
from source on GitHub-hosted runners, because upstream publishes no release yet.

- `UPSTREAM_COMMIT`: the upstream commit built.
- `patches/`: changes applied on top, kept as small as possible.
  `0001-headless-snapshot-project.patch` adds a read-only `snapshot_project` tool to headless
  sessions: it returns the open project as the same portable `.pc` archive the desktop app writes
  (base64, with the session revision), so the host that runs the engine can store the project.
  Headless sessions otherwise have no way to save (`file.*` commands need a live editor).
- `.github/workflows/engine.yml`: builds Linux x64, macOS (Apple silicon) and Windows x64,
  runs `scripts/smoke.py` (handshake, snapshot, reopen) and, for a tag
  `engine-<first 9 of UPSTREAM_COMMIT>-<n>`, publishes a release with `SHA256SUMS.txt`.

PCBCraft is MIT OR Apache-2.0; each archive carries its licences, `ATTRIBUTION.md`, the
third-party licences of the crates built in, the patches and `SOURCE.txt`.
The files in this repository are likewise MIT OR Apache-2.0.

## Render server (M1 spike, M2 live editor)

`render-server/` is a new app, `pcbcraft-render-server`, copied into `apps/` of the upstream tree by
`.github/workflows/render-server.yml` (a separate workflow: `engine.yml` and its release path are untouched). It draws
the upstream editor with no window, offscreen on a headless wgpu device.

- `--snapshot DIR --frames N --size WxH --adapter auto|hardware|software --project FILE` (M1) writes `frame-0001.png`..
  and `frames.json`.
- `--stream 127.0.0.1:PORT` (M2) is the product's mode: SolidZ's wire protocol v1 on one loopback connection (frames as dirty
  tiles, raw RGBA small and JPEG stripes large with a lossless refinement, input, clipboard through the host, file dialogs
  asked of the host, `design_changed`, `ready`, `bye`), and upstream's live control endpoint on a port of its own whose secret
  comes in `ready`, so `pcbcraft-cli mcp --connect` drives the same session the pane draws. `render-server/PROTOCOL.md` is
  the protocol and lists every difference from SolidZ's.

The workflow builds the editor and the CLI together for Linux x64 (lavapipe), Windows x64 (WARP, static C runtime) and macOS
(Apple silicon, Metal), runs the snapshot smoke and `scripts/stream_proof.py` (a scripted host: frames, clicks, keys, text, IME, copy and paste,
`project.rename`, `snapshot_project`, `edit.undo`, the pane's Undo of a model edit, New/Open/Connect refused, a read-only session
whose UI edits leave the snapshot byte for byte, file dialogs asked of the host; on Linux under strace: no other program, no
network beyond loopback), and uploads the frame PNGs,
the protocol log, the timings and the logs. `workflow_dispatch` takes `targets` to build only some platforms.

Upstream patches added for it (each only adds or guards; `0001` and `0002` are unchanged):

| Patch | What |
|---|---|
| `0002-embedded-host.patch` | build the app without eframe; busy/revision/status queries (M1) |
| `0003-embedded-flag.patch` | `embedded` flag: embedded viewports (no OS windows), a "new project" refusal that does not wait on "unsaved" |
| `0004-recovery-dir.patch` | recovery snapshots go to the folder the host passes, never the per-user folder; no timed save to the project file |
| `0005-session-scope.patch` | `Session::set_scope` and `PcbApp::set_read_only`: a running session turned read-only by the host |
| `0006-live-snapshot-packed.patch` | the live control server answers `project.snapshot_packed` as the headless engine does; `PcbApp::start_control` |
| `0007-trash-guard.patch` | no system trash (no `gio`/`osascript`/`powershell`) from the embedded app |
| `0008-product-name.patch` | the name a user sees is PCBZ (strings only, the engine messages the editor shows included) |
| `0009-cjk-fonts.patch` | a system CJK font behind Plex, so Chinese draws |
| `0010-embedded-entry-points.patch` | embedded: New/Open/Open recent, Help > Connect AI assistants and the Assistant (AI features) do nothing but say why; no "Local MCP enabled" |
| `0013-control-stop.patch` | `ui.operations {cancel: "agent"}` on upstream's control channel, answered by the socket worker off the editor's UI thread: stops the in-flight deferred job (`pcb.check_design`), answers `cancelled`, and the waiting `engine.execute` answers `stopped: ... nothing was applied`. A job that lands first answers its real result; a read-only session or an idle editor refuses cleanly. Test-only `PCBZ_RENDER_TEST_CHECK_MS` holds a check so the proof can stop it (PROTOCOL.md) |

`render-server/workspace.patch` (applied by the render-server workflow only) replaces the `rfd` crate with `render-server/shims/rfd`, whose `FileDialog` asks the host process instead of the operating system; the workflow then runs `cargo update --workspace` for the lock entries that follow (the new member, `rfd` as a path crate) and prints that lock diff. They are not in `patches/` because `engine.yml`
builds the CLI with `--locked` from a tree that has no render server.

## The wasm page (0.6, M-wasm1)

The browser editor is the plugin's last editing surface (Linux's default; win/mac's fallback behind the 0.5 frame
stream). These patches are wasm-only; `engine.yml`, the CLI release path and the render server are untouched. The
separate workflow `.github/workflows/wasm-page.yml` applies every patch, builds `apps/pcbcraft-web` for
`wasm32-unknown-unknown`, and runs both the main-thread host-bridge proof (the spike) and the worker proof (the page
itself, which must never run on the host's main thread).

| Patch | What |
|---|---|
| `0011-wasm-host-bridge.patch` | the page's load/save/command/status exports across the wasm boundary, and the repaint wake an idle page needs |
| `0012-wasm-worker.patch` | the editor loop on a worker-owned OffscreenCanvas (`SurfaceTarget::OffscreenCanvas`, the page's input vocabulary, a wasm app constructor), the bundled OFL CJK face for the wasm build, `pcbz_host_read_only`, host-mode New/Open guards, and `pcbzOnExport` guards in the three inline download blocks |

The page's own files (HTML, worker, host bridge, font) are `src/client/wasm/` in the plugin; packaging writes them into
`<tree>/wasm/web/` with the trunk build and a generated `pcbz-build.json` (M-wasm3).

Licence: the wasm page is a second distribution surface of the same product, not a new grant. The owner's 11-26 decision
covers its artifact and the `ribbon-notices` it carries under the render server's organisation-internal approval; the
upstream MIT/Apache texts and the bundled font's OFL (`src/client/wasm/fonts/OFL.txt`, `SOURCES.txt`) ship beside the
tree, and `tree.mjs` refuses one without them (M-wasm3).

## Packaging the render server (candidate until M5)

The plugin ships the render server as `engine/pcbcraft-render-server[.exe]` beside `pcbcraft-cli`, on every platform
(`win-x64`, `mac-arm64`, and since 0.8.10 `linux-x64`, which draws with software Vulkan where the machine has no GPU). Upstream's MIT/Apache licence texts are the
engine's one copy; the render server's own `NOTICE` and `THIRD-PARTY-LICENSES.txt` ship beside it as
`engine/NOTICE-render-server` and `engine/THIRD-PARTY-LICENSES-render-server.txt` (any further licence text of the archive is
copied too, renamed when it would collide, e.g. `SOURCE-render-server.txt`).

- `pins.json` `renderServer` pins the release: `tag` must name the upstream commit the engine is pinned at
  (`engine-<commit9>-<n>`, the same tag as the CLI at M5), and each shipping target's archive has a `sha256`. Until M5
  publishes it, both sha256 fields are `PLACEHOLDER-...` and `scripts/package.sh` refuses to package `win-x64` or `mac-arm64`
  without a candidate.
- A candidate is a release layout, given in `PCBZ_RENDER_SERVER`: the archive itself (`.tar.gz`/`.zip`, e.g. a CI run's
  artifact), the directory that holds the binary, or the bare binary with its licence texts beside it. The layout is the
  binary, `<binary>.sha256`, `NOTICE`, `THIRD-PARTY-LICENSES.txt`, `LICENSE-MIT`, `LICENSE-APACHE` (and `ATTRIBUTION.md`,
  `SOURCE.txt` if present). `scripts/render-server.sh` checks `<binary>.sha256` when it is there and warns when the two
  required texts are missing (the tree is then not shippable).
  ```
  PCBZ_RENDER_SERVER=<file|directory> scripts/package.sh win-x64 <tree>   # or mac-arm64
  node scripts/tree.mjs <tree>
  node acceptance/checks/render-server.mjs [--tree <tree>]              # tag, asset sha256, archive, the tree's copy
  ```
- Where a candidate comes from today: the render-server workflow uploads `bin/` only on `linux-x64`, so a run's artifacts do
  not hold a Windows/macOS binary yet. Take one from a build's `target/release/` (or extend that workflow's archive step at M5
  to produce the layout above with the same tag as the CLI). The packaging contract is the layout, not a particular
  artifact name.
- The acceptance check fails while the pins are placeholders, by design; it is a release gate, and `scripts/tree.mjs` is what
  a candidate build runs (it requires the binary and the two notices on win/mac and forbids them on linux).
