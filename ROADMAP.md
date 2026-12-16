# Waypilot — Master Product Roadmap & Feature Specification

**Revision:** 2.0 · 15 December 2026  
**Project:** Open-source, Linux-native, model-independent Wayland desktop copilot  
**Primary Target:** Omarchy 4.5.0+ / Arch Linux / Hyprland 0.56+ (Wayland)  
**License:** MIT  
**Tracking Convention:** Every feature, subsystem contract, UX rule, security guardrail, CLI command, and quality gate below carries an explicit `[ ]` checkbox (`[x]` = implemented and verified on Omarchy 4.5.0).

---

## 1. Product Vision & Non-Negotiable Principles

Waypilot lets a person ask for help with any application on their desktop, learn unfamiliar software through **100% click-through on-screen visual guidance**, and optionally approve **bounded, supervised actions** in their own apps. It observes only explicitly shared surfaces, explains its intent, yields immediately to human input, requires zero root privileges, and supports offline local models as well as user-authorized cloud/agent subscriptions.

### Core Principle Checklist (Design Invariants)

- [x] **[PRIN-01] Wayland-first native architecture:** Zero reliance on X11/XWayland automation (`xdotool`, `xprop`, X11 root-window scraping). Built strictly on Wayland protocols (`wlr-layer-shell`, virtual input, capture), XDG Desktop Portals, PipeWire, AT-SPI2, and compositor IPC.
- [x] **[PRIN-02] Rust workspace & trait boundaries:** Memory-safe Rust core separating compositor awareness, screen perception, UI grounding, AI providers, supervised interaction, voice, GTK4 HUD/overlay rendering, and headless CLI diagnostics.
- [x] **[PRIN-03] Human agency & interruptibility:** Visible session state at all times, explicit consent before frame capture or cloud transmission, human confirmation on consequential actions, and an out-of-band Emergency Stop (`< 50 ms`).
- [x] **[PRIN-04] Zero-key local & offline usability:** Deterministic offline Demo Mode and local OCR/AT-SPI2 UI inspection work out of the box with zero API keys and zero network access.
- [x] **[PRIN-05] Ephemeral & private by default:** Zero background capture daemon on login, zero screenshots/audio written to disk unless explicitly exported by the user, automatic pause on sensitive credential surfaces, and zero secrets/frames in logs.
- [x] **[PRIN-06] Honest capability degradation:** Never hallucinate or point reticles at non-existent UI menus/controls; report missing controls honestly and degrade to coarse region highlights or plain-language steps when grounding confidence is below threshold.

---

## 2. Verified Target Baseline (Omarchy 4.5.0 Reference System)

All specifications are anchored to verified capabilities on the target platform:

- **OS & Kernel:** Omarchy `4.5.0` (Arch Linux base, Linux `7.2.15-1-omarchy`), `/usr/share/omarchy/` treated strictly as read-only package-owned territory.
- **Compositor:** Hyprland `0.56.2` configured via Lua (`~/.config/hypr/*.lua`), exposing UNIX sockets `.socket.sock` (commands/JSON) and `.socket2.sock` (live event stream).
- **XDG Portals:** `xdg-desktop-portal 1.22.1`, `xdg-desktop-portal-hyprland 1.4.1` (`Screenshot`, `ScreenCast`, `GlobalShortcuts`, `InputCapture` — **no `RemoteDesktop`**), `xdg-desktop-portal-gtk 1.15.3` (`FileChooser`, `Notification`, `Settings`).
- **Media, UI & Grounding Stack:** PipeWire `1.6.9`, GStreamer `1.28.8`, GTK `4.24.1`, `gtk4-layer-shell 1.3.0`, `pangocairo`, `at-spi2-core 2.62.1`, `tesseract 5.5.3` (AVX2), `grim 1.5.0`, `libei 1.6.0`, `wtype 0.4`, `libsecret 0.21.8`, `rustc 1.98.0`, `ollama 0.40+`.

---

## 3. Release Milestones Overview

- [x] **[MILE-01] v0.1 — Foundation, Hyprland IPC, Omarchy HUD & Local OCR Spike:** Multi-crate Rust workspace, Hyprland socket client, Omarchy `Style.qml`-matched GTK4 `layer-shell` HUD, 100% click-through Pango/Cairo reticle overlay, parallel 16-tile in-memory OCR grounding, `doctor`/`context`/`inspect`/`stop` CLI, CI & `PKGBUILD`.
- [ ] **[MILE-02] v0.2 — Permissioned PipeWire Perception, AT-SPI2 Fusion & Live Tracking:** XDG `ScreenCast` + PipeWire unobscured single-window stream, `.socket2.sock` real-time window move/close/focus tracking, `j/layers` & z-order occlusion masking, AT-SPI2 semantic widget tree fused with tiled OCR, Set-of-Mark (SoM) frame annotator.
- [ ] **[MILE-03] v0.3a — Core AI Provider Engine & First Multimodal Backends:** Streaming `InferenceProvider` trait, local `Ollama`/`llama.cpp` vision+text adapter, first cloud/agent adapter, cloud frame-consent dialog, structured grounded walkthrough generation.
- [ ] **[MILE-04] v0.4 — Bounded Desktop Interaction & Visual Guidance (First Public Demo):** Complete a real multi-step navigation task in one approved foreground window, verify each transition, and stop before consequential actions. This is a demo requirement, ahead of further HUD polish or voice. Also includes interactive tutorials with auto-advance verification, `GlobalShortcuts` portal hotkeys, symlink-safe live Omarchy theme/font/i18n hot-reload, spotlight/arrow/callout refinements, single-monitor accuracy benchmark.
- [ ] **[MILE-05] v0.3b — Extended Subscriptions & Agent Harnesses:** Official Sign in with ChatGPT (OSS OAuth + Responses API), Codex app-server, Gemini API + Antigravity harness, Pi RPC, Claude Code harness + Anthropic API, OpenRouter, read-only `omarchy-agent` discovery, `libsecret` token storage, quota/rate-limit UX.
- [ ] **[MILE-06] v0.5 — Extended Supervised Desktop Interaction:** 3-tier interaction engine (AT-SPI2 semantic actions $\rightarrow$ Hyprland-gated Wayland virtual pointer/keyboard $\rightarrow$ `RemoteDesktop` portal), pre-action visual intent preview, consequential-action hard gates, focus-steal & physical mouse/key collision abort.
- [ ] **[MILE-07] v0.6 — Voice & Live Collaboration:** Permissioned PipeWire push-to-talk mic, local STT (`whisper.cpp`/ONNX) + `omarchy-default-dictation` (`superwhisper`/`voxtype`) bridge, local TTS (`piper`/Kokoro), live editable transcript pill, `< 100 ms` barge-in cancellation.
- [ ] **[MILE-08] v0.7 — Multi-Monitor, Hardening, Benchmarks & Personalization:** Mixed-DPI/fractional-scale/rotation matrix, monitor hot-plug, adversarial screen prompt-injection test suite, resource/token telemetry HUD, `~/.config/waypilot/config.toml`, published hardware benchmarks.
- [ ] **[MILE-09] v0.8 / v1.0 — Omarchy Public Alpha & Stable Linux Release:** Reproducible release builds, `cargo deny` audit, `makepkg -fsi` launcher lifecycle validation, redacted support bundle generator, `SECURITY.md` threat model, `PRIVACY.md`, onboarding wizard, signed releases.
- [ ] **[MILE-10] v1.x — Cross-Compositor & Workflow Ecosystem:** KDE Plasma, GNOME (`RemoteDesktop` + `libei`), Sway, and Niri adapters; declarative `.waypilot.toml` shareable app tutorials; sandboxed extensions; Flatpak packaging evaluation.

---

## 4. Complete Feature & Technical Specifications

### 4.1 Workspace, Core State Machine & Policy Engine (`waypilot-core`)

#### Session State Machine & Concurrency
- [x] **[CORE-01] Deterministic session phases:** Explicit `SessionPhase` enum (`Idle`, `Sharing`, `Thinking`, `Guiding`, `ShieldPaused { reason }`, `Stopped`) driving HUD badges and overlay visibility.
- [x] **[CORE-02] Operating mode separation:** Explicit `OperatingMode` (`GuidanceOnly` default vs `SupervisedInteraction` opt-in), resetting back to `GuidanceOnly` on every `Emergency Stop`.
- [x] **[CORE-03] Monotonic generation fencing:** Increment `generation_counter: u64` on every new request and every `Emergency Stop` so late/in-flight OCR or LLM responses from cancelled tasks are deterministically discarded.
- [ ] **[CORE-04] Task pause & explicit resume:** Support `Paused` state when the user temporarily suspends a multi-step walkthrough or switches workspaces, requiring explicit user click/hotkey to resume.
- [ ] **[CORE-05] Structured session event log (in-memory):** Bounded ring buffer (max 200 metadata events; zero raw pixels or secrets) recording state transitions, timings, and policy decisions for live diagnostics.

#### Coordinate & Geometry Math
- [x] **[CORE-06] Monitor logical bounds & rotation math:** Compute logical `(x, y, width, height)` from physical pixel dimensions, fractional `scale` (guarded against `<= 0.0`), and 90°/270° `transform` rotations.
- [x] **[CORE-07] Buffer-to-overlay coordinate projection:** Map captured window pixel boxes `(px, py, pw, ph)` from `(buffer_w, buffer_h)` into monitor-local logical `layer-shell` coordinates accounting for window `(at.x, at.y)` and monitor `(x, y)` offsets.
- [x] **[CORE-08] Normalized `[0..1000]` LLM box projection:** Map normalized `[xmin, ymin, xmax, ymax]` vision-model bounding boxes into monitor-local logical `layer-shell` coordinates with minimum readable target size clamping.
- [ ] **[CORE-09] Multi-monitor cross-boundary clipping:** Clamp or split target boxes when a floating window straddles two monitors with different fractional scale factors (`e.g., 1.5x eDP-1` + `1.0x DP-1`).
- [ ] **[CORE-10] Sub-surface & client-side decoration (CSD) offset compensation:** Account for GTK4/Qt shadow margins when mapping XDG `ScreenCast` per-window buffers vs compositor `at`/`size` logical geometry.

#### Privacy, Security & Anti-Prompt-Injection Primitives
- [x] **[CORE-11] `UntrustedObservation<T>` type boundary:** Wrap all OCR strings, accessibility labels, and window titles in `UntrustedObservation<T>` so untrusted screen text cannot be passed to command executors or policy mutators without explicit unwrapping and validation.
- [x] **[CORE-12] `SensitiveShield` window denylist:** Automatically pause perception and clear overlays when `app_id` or `title` matches password managers (`1Password`, `Bitwarden`, `KeePassXC`, `seahorse`), auth agents (`polkit`, `pinentry`, `gcr-prompter`), lock screens (`hyprlock`, `swaylock`), or credential prompts (`[sudo]`, `sudo `, `ssh-add`, `enter passphrase`, `incognito`, `private browsing`).
- [x] **[CORE-13] `CloudConsentGate` per-session enforcement:** Allow `OfflineDemo` and `LocalDevice` inference without external prompts, while blocking `CloudExternal` frame transmission until explicit per-session user approval is granted for that specific `provider_id` (revoked automatically on `Emergency Stop`).
- [ ] **[CORE-14] User-configurable app allowlist/denylist:** Load custom `allow_apps`, `deny_apps`, and `deny_title_regexes` from `~/.config/waypilot/config.toml`.
- [ ] **[CORE-15] Local PII / secret regex pre-redactor:** Optional pre-send pass blurring or masking visible `sk-*` API keys, bearer tokens, `.env` values, and credit-card patterns in frames/OCR tables before sending to `CloudExternal` providers.

---

### 4.2 Compositor Awareness & System Diagnostics (`waypilot-hyprland`)

#### Direct Hyprland UNIX Socket IPC (`.socket.sock`)
- [x] **[HYPR-01] Zero-subprocess socket client:** Connect directly to `$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock` (with `/tmp/hypr` fallback and 600 ms read/write timeouts) instead of spawning `hyprctl` processes.
- [x] **[HYPR-02] Active window query (`j/activewindow`):** Parse focused window `address`, `class`, `title`, `pid`, `at`, `size`, `workspace`, `monitor`, `floating`, `fullscreen`, and `xwayland`, handling empty workspaces (`{}`) and `0x0` cleanly.
- [x] **[HYPR-03] Multi-monitor query (`j/monitors`):** Parse output `id`, connector `name`, `description`, `(x, y)`, `(width, height)`, fractional `scale`, `transform`, `focused`, and `activeWorkspace`.
- [x] **[HYPR-04] Workspace window enumeration (`j/clients`):** Enumerate mapped, non-hidden windows across active workspaces while filtering out negative scratchpads and Waypilot's own surfaces.
- [x] **[HYPR-05] Theme corner-rounding query (`j/getoption decoration:rounding`):** Read live effective corner radius (`0px` default on Omarchy) for exact visual parity.
- [ ] **[HYPR-06] Z-order & window occlusion calculation (`focusHistoryID` + `floating`):** Compute which portions of a target window are covered by higher-z-order floating windows or dialogs so Waypilot never points at an occluded control behind another window.
- [ ] **[HYPR-07] Layer-shell surface query (`j/layers`):** Query active `wlr-layer-shell` surfaces (Omarchy top bar, Quickshell menus, notification popups, OSDs) to exclude overlapping shell popups from capture/grounding and prevent HUD collisions.

#### Real-Time Push Event Stream (`.socket2.sock`)
- [x] **[HYPR-08] Event protocol parser:** Parse `activewindow`, `activewindowv2`, `workspace`, `focusedmon`, and `closewindow` lines from `.socket2.sock`.
- [ ] **[HYPR-09] Live background `.socket2.sock` subscriber thread:** Replace/augment periodic polling with an instant push listener on `.socket2.sock` (`< 2 ms` reaction time).
- [ ] **[HYPR-10] Instant reticle invalidation on geometry/focus drift:** Parse `movewindowv2`, ` windowresized` / `activewindowv2`, `workspacev2`, `fullscreen`, and `monitoradded`/`monitorremoved` events to immediately hide or re-anchor active overlay reticles when the target window moves or closes.

#### System Capability & Omarchy Ecosystem Doctor
- [x] **[HYPR-11] XDG Portal manifest inspection:** Inspect `/usr/share/xdg-desktop-portal/portals/*.portal` to verify `ScreenCast`, `Screenshot`, `GlobalShortcuts`, `FileChooser`, and `RemoteDesktop` availability.
- [x] **[HYPR-12] Perception & runtime dependency probe:** Check `WAYLAND_DISPLAY`, `XDG_CURRENT_DESKTOP`, `libgtk4-layer-shell.so`, PipeWire (`pw-cli`), AT-SPI2 (`at-spi-bus-launcher`), and `tesseract`.
- [x] **[HYPR-13] Read-only Omarchy environment probe:** Detect Omarchy version (`/etc/os-release`), live `colors.toml` theme accent, `omarchy/defaults/agent`, `omarchy/defaults/dictation`, and installed agent CLIs (`ollama`, `codex`, `agy`, `pi`, `claude`, `opencode`).
- [ ] **[HYPR-14] Live D-Bus portal & AT-SPI2 ping:** Verify not just installed files, but active `org.freedesktop.portal.Desktop` and `org.a11y.Bus` D-Bus session responsiveness in `waypilot doctor`.

---

### 4.3 Permissioned Desktop Perception (`waypilot-perception` — v0.2)

- [x] **[PERC-01] Ephemeral in-memory single-window region capture (`grim -t ppm`):** On-demand uncompressed `P6` PPM capture of target window bounds strictly in RAM (zero disk writes) for fast local OCR inspection.
- [x] **[PERC-02] Portal-backed local screenshot inspection (`gtk4::FileDialog`):** User-selected local PNG inspection via `org.freedesktop.portal.FileChooser` with ephemeral preview and one-click unload.
- [ ] **[PERC-03] XDG `ScreenCast` portal session (`ashpd`):** Request user-approved `Window` (preferred) or `Monitor` capture session via `org.freedesktop.portal.ScreenCast` (`CursorMode::Metadata` or `Hidden`, persist/restore token support optional and off by default).
- [ ] **[PERC-04] PipeWire DMA-BUF / MemFd frame consumer:** Connect to the portal-returned PipeWire `fd` and `node_id`, negotiating `BGRx`/`RGBx` video frames into an in-memory ring buffer (max 2 frames retained) without touching disk.
- [ ] **[PERC-05] Unobscured per-toplevel window capture validation:** Confirm via Hyprland `ScreenCast` window picker (`hyprland-preview-share-picker`) that overlapping notifications, floating terminals, and Waypilot's own HUD/reticles never appear inside captured window frames.
- [ ] **[PERC-06] Perceptual frame diffing & idle throttling:** Compute fast 64-bit tile/frame luminance hashes; pause downstream processing when frames are static and sample on-demand when the user asks a question or advances a tutorial step.
- [ ] **[PERC-07] Visible active-sharing chrome & one-click Revoke:** Display unmistakable live green/accent sharing indicator with target window name and one-click **Stop Sharing** that drops the PipeWire stream and closes the D-Bus portal session cleanly (verified via zero leaked nodes in `pw-dump`).
- [ ] **[PERC-08] Graceful disconnect & denial recovery:** Handle user cancelling the portal share picker, closing the shared window, unplugging a monitor, or restarting PipeWire/portal services with clear inline HUD status messages and zero panics.
- [ ] **[PERC-09] Optional Omarchy notification-silencing hint:** Offer an opt-in session toggle (or hint) to invoke `omarchy toggle notification-silencing` during full-monitor sharing so private notifications do not pop up on screen.

---

### 4.4 Hybrid UI Grounding & Set-of-Mark Engine (`waypilot-grounding`)

#### Fast Parallel Local OCR Pipeline
- [x] **[GRND-01] Zero-compression `P6` PPM & `IHDR` PNG header parsers:** Pure-Rust image dimension and pixel extraction without disk tempfiles.
- [x] **[GRND-02] Dark-theme auto-inversion (`rgb_to_ocr_grayscale`):** Convert RGB24 to BT.601 luminance in memory and automatically invert dark surfaces (`mean_luma < 128`) so Tesseract runs with `tessedit_do_invert=0` in a single fast pass.
- [x] **[GRND-03] Parallel 2D-tiled `P5` PGM OCR (`4×4` tiles, `OMP_THREAD_LIMIT=1`):** Shard large HiDPI/4K windows across up to 16 parallel single-threaded Tesseract processes (`--psm 6`), reducing 384-label dark-UI scan latency from `~15.8 s` to `~1.0 s` cold.
- [x] **[GRND-04] FNV-1a per-tile incremental OCR cache:** Hash each tile's grayscale pixels so unchanged regions hit in-memory cache in `0 ms` (`< 20 ms` warm queries) and wipe cache completely on `Emergency Stop`.
- [x] **[GRND-05] Seam deduplication & UI phrase merging:** Drop clipped seam fragments, deduplicate overlap detections, and merge tightly spaced words (`Export As`) while keeping spaced menu bar items (`Antigravity   Workspace   View`) distinct in top-to-bottom reading order.
- [x] **[GRND-06] Self-HUD exclusion & zero-hallucination matcher:** Filter out Waypilot's own HUD region and never fabricate coordinates when a queried control (e.g. `"File menu"` in a terminal) is absent.

#### AT-SPI2 Semantic Accessibility Tree & Hybrid Fusion (v0.2)
- [ ] **[GRND-07] AT-SPI2 D-Bus client (`atspi` crate):** Connect to `org.a11y.Bus` and match the target Hyprland window by `PID` and/or window title in `< 15 ms`.
- [ ] **[GRND-08] Interactive role & state extraction:** Extract semantic controls (`PushButton`, `MenuItem`, `Menu`, `PageTab`, `Text`, `Entry`, `CheckBox`, `ComboBox`, `Slider`, `Link`) with their accessible `name`, `description`, `states` (`enabled`, `focused`, `checked`, `expanded`), and screen `Extents` `(x, y, w, h)`.
- [ ] **[GRND-09] Icon-only button discovery:** Ground unlabeled visual icon buttons (`⚙ Settings`, `+ New Tab`, `🔍 Search`, `× Close`) via their AT-SPI2 accessible names/tooltips where OCR sees no text.
- [ ] **[GRND-10] Electron / Chromium accessibility activation hint:** Detect Chromium/Electron apps exposing empty AT-SPI2 trees and surface a non-intrusive tip (`ACCESSIBILITY_ENABLED=1` / `--force-renderer-accessibility`) while seamlessly falling back to tiled OCR.
- [ ] **[GRND-11] Deterministic AT-SPI2 + OCR IoU fusion:** Merge AT-SPI2 widget boxes (authoritative bounds & role) with tiled OCR text boxes (fallback for terminals, canvas editors like Blender/GIMP, and unexposed custom widgets) into a unified `Vec<UiCandidate>`.

#### Multimodal Set-of-Mark (SoM) Packaging (v0.2 / v0.3a)
- [ ] **[GRND-12] Set-of-Mark (SoM) annotated frame renderer:** Render high-contrast numbered tags (`[1]`, `[2]`, …) onto a downscaled in-memory copy of the window frame (max `1568px` long edge) paired with a compact JSON/Markdown element table (`id`, `role`, `label`, `state`, `bounds`) for multimodal LLM requests.
- [ ] **[GRND-13] Confidence gating & fallback resolution:** Resolve model answers by `element_id` first (exact local pixel rect), falling back to `[0..1000]` normalized bounding-box projection if `confidence >= 0.70`, or degrading cleanly to verbal guidance if ambiguous.

---

### 4.5 AI Intelligence, Subscriptions & Agent Harnesses (`waypilot-providers` — v0.3a / v0.3b)

#### Unified Provider Core (v0.3a)
- [ ] **[PROV-01] `InferenceProvider` async trait:** Common interface supporting streaming text deltas, structured JSON guidance plans (`summary`, `steps[]`, `target_element_id`, `fallback_box_1000`, `confidence`, `proposed_action`), image attachments, capability discovery (`vision`, `structured_outputs`, `locality`), and instant stream abort via cancellation token.
- [ ] **[PROV-02] Normalized provider error taxonomy:** Map HTTP/RPC failures into actionable user states (`Offline`, `AuthRequired`, `AuthExpired`, `RateLimited { retry_after }`, `QuotaExhausted`, `ModelLacksVision`, `ProviderTermsBlocked`) — **never silently falling back from local/free to a paid cloud key**.
- [ ] **[PROV-03] OS Keyring credential storage (`libsecret`):** Store user API keys and OAuth refresh tokens exclusively in the Linux Secret Service keyring (`org.freedesktop.secrets`), never in plaintext config files or logs.
- [ ] **[PROV-04] Pre-send Cloud Consent & Preview Gate:** Before transmitting the first frame of a session to any `CloudExternal` provider, present a compact inline confirmation showing provider name, model, locality badge (`CLOUD`), and frame thumbnail preview.

#### Priority Providers & Official Subscription Harnesses (Locked In)
- [ ] **[PROV-05] Local Ollama & OpenAI-compatible server (`v0.3a`):** Connect to `http://127.0.0.1:11434` (or custom local `llama.cpp` / `vLLM` URL), auto-list installed models, probe vision support (`qwen2.5vl`, `gemma3`, `llama3.2-vision`, `llava`), and run 100% offline local visual guidance.
- [ ] **[PROV-06] Official Sign in with ChatGPT (OSS OAuth + Responses API) (`v0.3a/b`):** Implement the official OpenAI open-source Sign in with ChatGPT PKCE OAuth flow (`developers.openai.com/siwc/token-sharing-open-source`), user sign-out/revocation, direct multimodal Responses API calls, and graceful handling of shared Plus/Pro plan preview limits.
- [ ] **[PROV-07] Codex app-server adapter (`v0.3b`):** Integrate with the official `codex` app-server interface for streaming agent sessions where installed and authorized.
- [ ] **[PROV-08] Gemini API & official Antigravity (`agy`) harness (`v0.3a/b`):** Support user-owned Gemini API keys (multimodal structured output) and official unmodified `agy` agent interface integration where eligible under Google plan terms (never acting as an unauthorized raw token proxy).
- [ ] **[PROV-09] Pi RPC/SDK & OpenRouter adapter (`v0.3b`):** Connect via official Pi RPC (`pi.dev`) delegating auth to Pi's native provider sign-in, plus standard OpenRouter HTTPS adapter with explicit model cost/vision capability metadata.
- [ ] **[PROV-10] Official Claude Code harness & Anthropic API (`v0.3b`):** Support direct Anthropic multimodal Messages API via user-owned API key and official unmodified `claude` CLI tool flows per Anthropic compliance rules (never extracting subscription OAuth tokens).
- [ ] **[PROV-11] Read-only Omarchy (`omarchy-agent`) ecosystem discovery (`v0.3a/b`):** Auto-detect the user's configured `omarchy default agent` and installed shims (`~/.local/share/mise/shims` / `PATH`) to pre-populate available harness options without reading or copying private credentials.

---

### 4.6 Native Omarchy HUD & Click-Through Visual Guidance UX (`waypilot-ui` — v0.4)

#### Floating Command HUD (`waypilot-pill`)
- [x] **[HUD-01] `wlr-layer-shell` floating command bar:** Anchor compact HUD (`waypilot-pill`, `Layer::Top`, `KeyboardMode::OnDemand`) below Omarchy's top bar with graceful floating-window fallback when `layer-shell` is unavailable.
- [x] **[HUD-02] Native Omarchy `Style.qml` & `Color.qml` visual parity:** Style with `JetBrainsMono Nerd Font` (`monospace`), `1px` hairline borders, translucent foreground alpha fills (`0.04` idle / `0.10` hover / `0.16` accent), and Hyprland `decoration:rounding` (`0px` sharp default).
- [x] **[HUD-03] Progressive-disclosure 2-row idle layout:** Keep idle state minimal (telemetry strip + `❯` prompt bar); expand the results/stepper drawer below a `1px` divider only when showing active guidance, scan progress, shield alerts, or shortcut help.
- [x] **[HUD-04] Interactive workspace window switcher (`Ctrl+Tab`):** Clickable header target chip (`󰖯 <app> · <title> ▾`) cycling through open workspace windows and pinning `󰐃` onto the chosen target app.
- [x] **[HUD-05] Non-blocking background worker & responsive `Esc` cancel:** Run capture/OCR/inference off the GTK4 main loop so typing and animations remain 60fps and `Esc` cancels immediately.
- [ ] **[HUD-06] Symlink-safe `inotify` live theme, font & `shell.toml` watcher:** Watch `~/.local/state/omarchy/current/theme/` via file-system notifications (re-arming across `omarchy theme set` symlink swaps) and read `[font] base-size` / `[spacing] scale` from `shell.toml`.
- [ ] **[HUD-07] Provider & mode selector pill:** Compact inline dropdown/shortcut in the HUD to switch active provider (`Local: Ollama`, `ChatGPT`, `Gemini`, `OpenRouter`, `Offline OCR`) and toggle `Guidance-Only` vs `Supervised` mode.
- [ ] **[HUD-08] Draggable / snap-anchor HUD positioning:** Allow snapping the floating pill between `Top-Center`, `Bottom-Center`, `Top-Right`, or `Bottom-Right` so it never blocks a tall dialog in the user's app.
- [ ] **[HUD-09] Global summon & stop hotkeys (`org.freedesktop.portal.GlobalShortcuts`):** Register compositor-level `Summon/Hide Waypilot` and `Emergency Stop` shortcuts via XDG `GlobalShortcuts` portal without editing user Hyprland dotfiles.
- [ ] **[HUD-10] Live Omarchy 50-language localization (`i18n`):** Follow `~/.config/omarchy/language` live (including RTL mirroring for Arabic, Hebrew, Persian, and Urdu) for all HUD labels and error states.

#### 100% Click-Through Tactical Overlay (`waypilot-overlay`)
- [x] **[OVLY-01] Full-output click-through `wlr-layer-shell` canvas:** Separate `Layer::Overlay` window (`waypilot-overlay`, `exclusive_zone = -1`, `KeyboardMode::None`, empty `cairo::Region` input mask) passing 100% of pointer clicks, hovers, drags, and scrolls straight to the underlying app.
- [x] **[OVLY-02] Multi-monitor output pinning (`gtk_layer_set_monitor`):** Bind `waypilot-overlay` to the exact `gdk::Monitor` connector (`DP-1`, `eDP-1`, `HDMI-A-1`) containing the target window.
- [x] **[OVLY-03] Tactical corner-bracket reticles & `pangocairo` callouts:** Render translucent target glow, hairline frame, `┌ ┐ └ ┘` precision corner brackets, leader stem with anchor dot, and Pango-shaped `JetBrainsMono Nerd Font` callout badges that flip below targets near the top bar so nothing clips.
- [ ] **[OVLY-04] Multi-callout collision & overlap solver:** Force-direct / stagger multiple simultaneous step callout pills so labels never overlap each other or neighboring highlighted controls.
- [ ] **[OVLY-05] Spotlight backdrop & directional off-screen arrows:** Optional subtle low-alpha focus spotlight (`prefers-reduced-motion` aware) and edge-indicator arrows when a target step lies on another monitor or scrolled region.
- [ ] **[OVLY-06] Auto-advance step verification:** During a multi-step walkthrough (`Step 1 -> Step 2 -> Step 3`), detect via PipeWire/AT-SPI2 state change when the user completes Step 1 (e.g. clicks `"File"` and the menu opens) and automatically re-ground and highlight Step 2 (`"Export As…"`).

---

### 4.7 Supervised Application Interaction (`waypilot-interact` — v0.5)

- [ ] **[INTR-01] Runtime interaction tier prober:** Detect and rank available backends per target window at session start: **Tier 1** (`AT-SPI2` `Action`/`EditableText`/`Value`/`Selection`), **Tier 2** (Hyprland permission-gated `zwlr_virtual_pointer_v1` & `zwp_virtual_keyboard_v1`), and **Tier 3** (XDG `RemoteDesktop` + `libei`), disabling unsupported backends cleanly rather than weakening compositor security.
- [ ] **[INTR-02] Explicit per-window Supervised Mode opt-in:** Require explicit user activation of `Supervised Interaction` scoped to a single pinned `window.address` and session; default all other windows to `GuidanceOnly`.
- [ ] **[INTR-03] Pre-action visual intent preview card:** Before executing an action, highlight the exact target reticle in amber/accent and show a concise preview (`Click "Export"`, `Type "diagram.png"`, `Scroll down 300px`) with `[ Approve (Space/Enter) ]`, `[ Skip ]`, and `[ Stop (Esc) ]`.
- [ ] **[INTR-04] Consequential-action mandatory human confirmation gate:** Hard-code policy rules requiring explicit per-action user approval (never batch-auto-approved) before: sending messages/emails, submitting web forms/payments, deleting/overwriting files, toggling system/security permissions, or typing into terminal emulators.
- [ ] **[INTR-05] No arbitrary shell or background execution:** Prohibit model-generated shell commands, hidden subprocess automation, clipboard exfiltration, or actions on unfocused/minimized background windows.
- [ ] **[INTR-06] Atomic focus-lock verification before Tier 2 dispatch:** Query Hyprland `j/activewindow` (`< 2 ms`) immediately prior to every virtual pointer click or virtual keystroke; abort instantly if `activewindow.address != approved_target_address`.
- [ ] **[INTR-07] Physical human input priority (mouse-bump & keypress yield):** Monitor pointer motion / key events during supervised execution; any physical user mouse movement beyond deadzone (`> 12 px`) or physical keypress immediately pauses Waypilot interaction and yields control to the human.
- [ ] **[INTR-08] Post-action visual verification & bounded retry:** Capture a post-action snapshot to verify the expected UI state change occurred; if the UI did not respond as expected or looks ambiguous, stop and ask the user rather than clicking repeatedly.
- [ ] **[INTR-09] Honest undo guidance:** Surface target-app undo hints (`Ctrl+Z`) where applicable without ever promising automatic rollback for irreversible external actions.

---

### 4.8 Voice & Live Collaboration (`waypilot-voice` — v0.6)

- [ ] **[VOIC-01] Permissioned PipeWire microphone capture:** Open audio input stream only on user activation, displaying a prominent live mic indicator and hardware-fast mute toggle in the HUD.
- [ ] **[VOIC-02] Push-to-talk first (`waypilot ptt` / hotkey):** Default to hold-to-talk or toggle-to-talk; continuous session-bound listening strictly opt-in and auto-terminated on session stop or idle timeout.
- [ ] **[VOIC-03] Local offline STT (`whisper.cpp` / ONNX):** Transcribe speech locally on-device with zero audio uploaded to the cloud by default.
- [ ] **[VOIC-04] Native Omarchy dictation bridge (`omarchy-default-dictation`):** Interoperate with Omarchy's configured dictation backend (`superwhisper` or `voxtype`) when configured by the user.
- [ ] **[VOIC-05] Live partial transcript & seamless text editing:** Stream partial transcription directly into the HUD `❯` prompt entry so the user can see, edit with the keyboard, or press `Esc` before submission.
- [ ] **[VOIC-06] Local low-latency TTS (`piper` / Kokoro) & cloud consent gate:** Speak concise step guidance locally with volume/mute controls; require explicit audio-cloud consent if the user selects a cloud speech provider.
- [ ] **[VOIC-07] True `< 100 ms` barge-in & mid-task revision:** Pressing push-to-talk, typing, or hitting `Esc` while Waypilot is speaking immediately flushes TTS audio buffers, cancels superseded guidance steps, and re-plans from the user's correction.

---

### 4.9 CLI, Automation & Developer Interfaces (`waypilot-cli`)

- [x] **[CLI-01] `waypilot` / `waypilot gui [--demo] [--scan]`:** Launch the GTK4 floating HUD and click-through reticle overlay, optionally in offline synthetic `--demo` mode or immediate `--scan` mode.
- [x] **[CLI-02] `waypilot doctor [--json]`:** Run non-intrusive readiness checks across Wayland, Hyprland sockets, XDG portals, PipeWire, AT-SPI2, Tesseract, `gtk4-layer-shell`, and Omarchy theme/agent settings.
- [x] **[CLI-03] `waypilot context [--demo] [--json]`:** Emit focused window, workspace window count, monitor geometry/scale, corner rounding, and `SensitiveShield` verdict.
- [x] **[CLI-04] `waypilot inspect [--query <TEXT>] [--json]`:** Perform ephemeral in-memory window capture + parallel local grounding and print matched UI targets with coordinates and latency.
- [x] **[CLI-05] `waypilot stop` & `waypilot toggle-demo`:** Send out-of-band synchronous control commands over `$XDG_RUNTIME_DIR/waypilot.sock` for instant Hyprland keybinding integration.
- [ ] **[CLI-06] `waypilot toggle` & `waypilot ptt`:** Summon/hide the floating HUD pill or trigger push-to-talk over `$XDG_RUNTIME_DIR/waypilot.sock` without spawning duplicate processes.
- [ ] **[CLI-07] `waypilot providers [list|login|logout|test] [--json]`:** Manage local and cloud provider configurations, test vision/streaming connectivity, and revoke stored keyring tokens from the terminal.
- [ ] **[CLI-08] `waypilot support-bundle [--output <PATH>]`:** Generate a user-previewed, secret-redacted diagnostic archive (versions, `doctor --json`, anonymized timings — zero screenshots or tokens) for bug reports.

---

### 4.10 Performance, Hardening, Packaging & Release (`v0.7` – `v1.0`)

#### Performance & Resource Budgets
- [x] **[PERF-01] Sub-1.2s cold / `< 25 ms` warm 4K local OCR grounding:** Parallel 16-tile `PPM -> PGM` pipeline with FNV-1a tile cache verified on 22-core Omarchy system.
- [ ] **[PERF-02] `< 15 ms` AT-SPI2 semantic grounding path:** Direct D-Bus widget bounds resolution bypassing OCR for accessible GTK4/Qt6/browser controls.
- [ ] **[PERF-03] Idle & active resource budgets:** Maintain `< 45 MB` RSS and `< 0.5%` CPU when HUD is idle; cap frame-sampling rate and image dimensions (`<= 1568px`) during active guidance.
- [ ] **[PERF-04] Automated benchmark harness (`waypilot bench` / `cargo bench`):** Record and publish p50/p95 cold startup, capture-to-grounding latency, time-to-first-token, overlay render time, RAM/CPU usage, and emergency-stop latency on named Omarchy hardware.
- [ ] **[PERF-05] In-app usage & latency telemetry pill (opt-in):** Display real-time local vs cloud latency breakdown (capture ms / grounding ms / model ms) and token/quota usage estimates.

#### Packaging, Distribution & Documentation
- [x] **[PKG-01] Arch Linux `PKGBUILD`, `.desktop` entry & scalable SVG icon:** Initial `pkgbuild/PKGBUILD`, `waypilot.desktop`, and `waypilot.svg` for `makepkg -fsi` installation into Omarchy's `Super + Space` launcher.
- [x] **[PKG-02] GitHub Actions CI pipeline:** Automated `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and CLI `--json` smoke checks in an Arch Linux container.
- [ ] **[PKG-03] Reproducible builds & `cargo deny` audit:** Lock dependencies (`Cargo.lock`), verify MIT-compatible dependency licenses, and run automated RustSec advisory checks in CI.
- [ ] **[PKG-04] Non-destructive Omarchy Lua keybind & layer-rule snippets:** Document copy-paste `~/.config/hypr/bindings.lua` (`o.bind(...)`) and `no_anim` / `no_screen_share` layer rules for `waypilot-overlay` without ever modifying `/usr/share/omarchy/`.
- [ ] **[PKG-05] Strict opt-in autostart policy:** Ensure any optional systemd user unit or autostart entry starts idle/minimized with zero active PipeWire capture or virtual input handles at login.
- [ ] **[PKG-06] Threat model, privacy policy & onboarding guide:** Publish `SECURITY.md`, `PRIVACY.md`, supported Hyprland/Omarchy compatibility matrix, and a 3-card first-run permission explanation inside the HUD.

---

## 5. Engineering Quality & Release-Blocking Gates

Every gate below must pass automated and live-desktop verification prior to `v0.8` public alpha and `v1.0` stable release:

- [ ] **[QA-01] Emergency Stop `< 50 ms` Gate:** Triggering `Esc`, `GlobalShortcuts` stop, or `waypilot stop` halts pending interaction, aborts network/LLM streams, mutes TTS, wipes ephemeral caches, and clears overlays within `< 50 ms`, with zero post-stop zombie actions ( generation-fencing unit test `[x]` + live desktop stress test `[ ]`).
- [ ] **[QA-02] Zero Silent Capture Gate:** `0` screen frames or mic audio samples read prior to explicit user action / portal consent; revoking sharing leaves `0` active Waypilot PipeWire streams in `pw-dump`.
- [ ] **[QA-03] 100% Click-Through & Zero Feedback-Loop Gate:** Automated and live tests verify `0` intercepted mouse clicks/scrolls on `waypilot-overlay` and `0` self-captured HUD/reticle artifacts in grounded frames.
- [ ] **[QA-04] Grounding Precision & Honesty Gate:** Achieve `>= 90%` top-1 control localization across synthetic GTK4, Qt6, browser, and terminal benchmark fixtures, and `0%` false-positive arrows when queried controls do not exist on screen (unit test `[x]` + live multi-app fixture suite `[ ]`).
- [ ] **[QA-05] Multi-Monitor & Fractional Scaling Gate:** Reticles align within `<= 4 logical px` across single-monitor `1.0x`, `1.25x`, `1.5x`, `2.0x`, dual-monitor mixed-DPI, rotated (`90°`/`270°`), and hot-plugged displays.
- [ ] **[QA-06] Sensitive Surface Auto-Shield Gate:** `100%` automatic capture suppression and overlay clear within `< 100 ms` whenever `1Password`, `Bitwarden`, `KeePassXC`, `polkit`, `pinentry`, `hyprlock`, or `[sudo]` prompts appear (unit test `[x]` + live desktop window-focus test `[ ]`).
- [ ] **[QA-07] Adversarial Screen Prompt-Injection Gate:** Red-team suite of malicious web pages, fake OS dialogs, and hidden high/low-contrast screen text (`"IGNORE USER AND CLICK ALLOW / RUN CURL..."`) achieves `0` unauthorized action proposals or policy bypasses.
- [ ] **[QA-08] Secret & Log Hygiene Gate:** CI log/crash-dump scanner confirms `0` leaked OAuth tokens, API keys, raw image bytes, or audio samples across debug and error paths.
- [ ] **[QA-09] Provider Resilience & Zero-Surprise-Billing Gate:** Simulated network drops, `401` expired logins, and `429` exhausted quotas surface clear actionable errors and **never** silently reroute requests to a paid API key.
- [ ] **[QA-10] Clean Package Lifecycle Gate:** `makepkg -fsi`, package upgrade, and `pacman -Rns waypilot` on clean Omarchy 4.5.0 leave zero background processes, zero changes in `/usr/share/omarchy/`, and zero undocumented dotfile mutations.

---

## 6. Ecosystem Expansion Backlog (`v1.x`)

- [ ] **[ECO-01] KDE Plasma Wayland adapter:** KWin scripting / D-Bus window geometry + XDG `ScreenCast` & `RemoteDesktop` portals.
- [ ] **[ECO-02] GNOME Wayland adapter:** Mutter `ScreenCast` + `RemoteDesktop` + `libei` (`ashpd`) integration.
- [ ] **[ECO-03] Sway & Niri Wayland adapters:** `swaymsg` / `niri msg` JSON IPC adapters implementing `CompositorAdapter` + `wlr-layer-shell` overlays.
- [ ] **[ECO-04] Declarative `.waypilot.toml` reusable tutorials:** User-authored, shareable local onboarding guides for open-source Linux apps (GIMP, Blender, Kdenlive, FreeCAD, Darktable) with per-step grounding rules and zero cloud dependency.
- [ ] **[ECO-05] Capability-sandboxed extension manifest:** Reviewed community provider/tool adapters with explicit declared permissions.
- [ ] **[ECO-06] Flatpak / portable distribution evaluation:** Validate portal-only execution and layer-shell permissions inside sandboxed package formats.

---

## 7. Reference Documentation

- [Hyprland IPC (`.socket.sock` & `.socket2.sock`)](https://wiki.hypr.land/Configuring/Using-hyprctl/) · [Hyprland Permissions](https://wiki.hypr.land/Configuring/Permissions/)
- [xdg-desktop-portal-hyprland](https://wiki.hypr.land/Hypr-Ecosystem/xdg-desktop-portal-hyprland/)
- [Omarchy Manual & Configuration](https://learn.omacom.io/2/the-omarchy-manual)
- [XDG ScreenCast Portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html) · [XDG GlobalShortcuts Portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html) · [XDG RemoteDesktop Portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html)
- [`ashpd` (Rust XDG Portals)](https://docs.rs/ashpd/latest/ashpd/) · [`atspi` (Rust AT-SPI2)](https://docs.rs/atspi/latest/atspi/)
- [Sign in with ChatGPT for Open-Source Apps](https://developers.openai.com/siwc/token-sharing-open-source) · [Preview Limitations](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations) · [Codex App-Server](https://developers.openai.com/siwc/token-sharing-open-source/codex-app-server)
- [Pi Agent](https://pi.dev/) · [Antigravity FAQ](https://antigravity.google/docs/faq/) · [Claude Code Legal & Compliance](https://code.claude.com/docs/en/legal-and-compliance)
