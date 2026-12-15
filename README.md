# Waypilot

Open-source, Linux-native, model-independent desktop copilot built Wayland-first for **Omarchy** and **Hyprland**.

Waypilot currently inspects the selected window's screen region on request with `grim`. Overlapping surfaces may appear in that region. This is not isolated window sharing. Waypilot renders **100% click-through** on-screen visual guidance (`wlr-layer-shell`), pauses automatically when sensitive surfaces (`1Password`, `polkit`, `hyprlock`, `sudo`) appear, and gives you an instant emergency stop.

See [ROADMAP.md](ROADMAP.md) for the full product and engineering architecture.

## Workspace structure

| Crate | Purpose |
|---|---|
| `crates/waypilot-core` | Session state machine, sensitive-window shield policy, Omarchy `colors.toml` theme parser, coordinate transforms, annotation primitives, offline demo fixtures |
| `crates/waypilot-perception` | Capture backend interface, on-demand `grim` regions, validated RGB frames and two-frame session buffer |
| `crates/waypilot-grounding` | Cancellable tiled Tesseract OCR, ephemeral cache and control matching |
| `crates/waypilot-runtime` | Headless scan orchestration, cancellation, shield transitions and result delivery for the HUD |
| `crates/waypilot-hyprland` | Direct UNIX socket Hyprland IPC client (`.socket.sock` & `.socket2.sock`), portal/PipeWire/AT-SPI/OCR capability prober, read-only `omarchy-agent` detector |
| `crates/waypilot-ui` | GTK4 + `gtk4-layer-shell` compact floating assistant bar + separate click-through annotation overlay canvas dynamically themed from Omarchy |
| `crates/waypilot-cli` | Unified `waypilot` binary (`waypilot` / `waypilot gui`, `waypilot doctor --json`, `waypilot context --json`, `waypilot stop`) |

## Quick start (Omarchy / Arch Linux)

```bash
# Run unit & integration tests
cargo test --workspace

# Time cold and warm OCR tiles on a blank synthetic 4K frame (requires Tesseract)
cargo test --release -p waypilot-grounding synthetic_4k_tile_timings -- --ignored --nocapture

# Inspect live Wayland, Hyprland, Portal, PipeWire, AT-SPI2, OCR & Omarchy agent capabilities
cargo run -p waypilot-cli -- doctor
cargo run -p waypilot-cli -- doctor --json

# Query active desktop context (or synthetic offline demo context)
cargo run -p waypilot-cli -- context
cargo run -p waypilot-cli -- context --demo --json

# Launch the GTK4 floating assistant & click-through visual guidance overlay
cargo run -p waypilot-cli -- gui
cargo run -p waypilot-cli -- gui --demo
```

## Window-sharing diagnostic

In the live HUD, choose **Test share** to open the desktop portal picker. Select one non-sensitive test window. Waypilot requests a hidden cursor and no persistent permission. It rejects monitor selections and unconfirmed source types. The **Sharing** badge means the portal granted a PipeWire remote; this test does not read frames. Use **Stop sharing** or `Esc` to close it. Cancelling does not start a region scan.

**Scan UI** still uses a separate on-demand `grim` region capture, not the portal-selected window. Scanning is disabled during the sharing test.

## Keyboard shortcuts (in-app)

| Key | Action |
|---|---|
| `Escape` | Emergency Stop: clear annotations, cancel active request, halt session |
| `Ctrl+P` | Pause or resume guidance. Live guidance requires the original window and a fresh scan. |
| `Ctrl+D` | Toggle synthetic Demo guidance overlay annotations |
| `Ctrl+O` | Load local screenshot for offline inspection |
| `?` / `F1` | Toggle keyboard shortcut reference |
| `Ctrl+Q` | Quit Waypilot |

Hyprland desktop events cancel pending live scans and pause active live guidance. A periodic check covers geometry changes that don't emit events. Returning to a workspace doesn't automatically restart capture. The session keeps the last 200 transitions in memory, with monotonic timestamps, phase labels, generation numbers and policy decisions only.

## License

[MIT](LICENSE)
