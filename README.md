# Waypilot

Open-source, Linux-native, model-independent desktop copilot built Wayland-first for **Omarchy** and **Hyprland**.

Waypilot inspects an explicitly shared PipeWire window or, in region mode, the selected window's screen rectangle with `grim`. Region scans can include overlapping surfaces. Shared-window results appear in the HUD; region guidance uses a click-through `wlr-layer-shell` overlay.

See [ROADMAP.md](ROADMAP.md) for the full product and engineering architecture.

## Workspace structure

| Crate | Purpose |
|---|---|
| `crates/waypilot-core` | Session state machine, sensitive-window shield policy, Omarchy `colors.toml` theme parser, coordinate transforms, annotation primitives, offline demo fixtures |
| `crates/waypilot-perception` | XDG ScreenCast and PipeWire via GStreamer, on-demand `grim` regions and validated RGB frames |
| `crates/waypilot-grounding` | AT-SPI2 discovery and supervised actions, tiled Tesseract OCR, ephemeral cache and label matching |
| `crates/waypilot-providers` | Local Ollama and opt-in ChatGPT via Codex, with structured guidance validation |
| `crates/waypilot-runtime` | Headless scan orchestration, cancellation, shield transitions and result delivery for the HUD |
| `crates/waypilot-hyprland` | Direct UNIX socket Hyprland IPC client (`.socket.sock` & `.socket2.sock`), portal/PipeWire/AT-SPI/OCR capability prober, read-only `omarchy-agent` detector |
| `crates/waypilot-ui` | GTK4 + `gtk4-layer-shell` compact floating assistant bar + separate click-through annotation overlay canvas dynamically themed from Omarchy |
| `crates/waypilot-cli` | Unified `waypilot` binary (`waypilot` / `waypilot gui`, `waypilot doctor --json`, `waypilot context --json`, `waypilot stop`) |

## Quick start (Omarchy / Arch Linux)

```bash
# Run unit & integration tests
cargo test --workspace

# Exercise a private PipeWire server with synthetic text, without desktop capture
cargo test -p waypilot-grounding --test pipewire -- --ignored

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

## Choose how Waypilot should help

Select **Use ChatGPT**, or launch with `gui --provider codex` or `gui --ollama MODEL`. Enter a goal, choose **Share window**, then select the app in the picker. Your question stays in the box.

- **Guide me** (default) shows instructions. It never operates the app.
- **Do it for me** shows reviews for supported actions. You can switch to it after receiving instructions without asking again. Choosing it does not authorize input. Check the named app, then approve or decline the specific action.

**More** contains local scanning, screenshots, shortcuts and other tools. In Guide me, it also shows automatic follow-up options after an answer. Those options watch for changes; they do not execute instructions. **Stop · Esc** cancels pending work and revokes sharing.

## Debug a test session

Diagnostic recording is **off by default**. **Debug mode saves submitted questions in plain text.** Do not enter secrets or personal information while debugging. Start the GUI with `--debug` for the run you want to investigate. Use your normal provider or local pointer mode. In another terminal, follow the trace or read it after the GUI closes:

```sh
waypilot gui --debug --provider codex
waypilot logs --follow        # Ctrl+C stops the reader, not Waypilot
waypilot logs --last-session  # most recent debug run, including an active one
```

The trace is local JSON Lines. Each record has `unix_ms`, `since_start_ms` and a cumulative `dropped` count. Timed operations also include `elapsed_ms`. Look for `review` before `action`. A pointer `gesture_queued` means the client queued input. `compositor_confirmed` means a protocol roundtrip finished, **not** that the application changed. Check the subsequent verification or task outcome. A failed review or a missing action is different from an unverified result.

`hud` records Waypilot button activations and explicit commands such as Enter and Ctrl+D, not system-wide clicks or keystrokes. `question` records the submitted text and intended route, for example `share_picker`, `chat_gpt_preview`, `ollama` or `local_pointer`. A submission is not proof of transmission: look for the separate consent and inference events. **Scan UI** ignores the entry; its `scan` event records whether the box contained a draft, not the draft itself.

Sensitive or stale desktop contexts, questions over 512 UTF-8 bytes and some likely secrets produce `text: null`. Filtering is best effort. Waypilot also records phase and policy transitions, dimensions and scale, OCR counts, confidence, provider and timing, mark IDs, action types and outcomes. It does not collect screenshots, titles, OCR labels, other apps’ field contents or raw model responses in the log. Review the trace before sharing it.

Each debug launch replaces `${XDG_STATE_HOME:-$HOME/.local/state}/waypilot/diagnostics/last.jsonl` (directory `0700`, file `0600`). Only one debug writer can run at a time. Normal launches leave the last trace alone. A bounded queue drops events rather than blocking the desktop; recording ends after 4,096 events with a `limit` marker. Reproduce a problem before starting another debug session.

## Share a window

On Arch install `gstreamer`, `gst-plugins-base`, `gst-plugin-pipewire`, `tesseract` and `tesseract-data-eng`. Choose **Share window** and select one non-sensitive application in the desktop picker. Waypilot requests a hidden cursor and no persistent permission. It rejects monitors and unconfirmed source types.

While sharing, **Scan UI** or a typed query inspects the latest frame locally. Unchanged grayscale tiles reuse previous OCR. Results show positions relative to the shared frame, not desktop reticles: the portal does not establish a Hyprland window address. The shield checks compositor focus and the selected desktop target, so do not share a sensitive window or enter secrets in it.

Closing a Hyprland window invalidates the last shared frame and any pending OCR. Since the portal doesn't identify the window by address, Waypilot waits up to one second for fresh video. If none arrives it closes the session. This can also stop a stalled or unusually slow stream when an unrelated window closes.

Choose **Stop sharing** or press `Esc` to revoke the session. After cancellation, failure or revocation, share again or choose **Use region mode** explicitly. The CLI `inspect` command still uses `grim`.

## Ask ChatGPT through Codex (cloud)

Use a recent official Codex CLI signed in with **ChatGPT**, not an API key. This uses your account's Codex allowance and workspace policies. Ollama is not required.

```bash
cargo build --locked -p waypilot-cli
codex login  # only if not already signed in with ChatGPT
target/debug/waypilot providers test codex
target/debug/waypilot gui --provider codex
```

`providers test codex` checks login only. To try vision:

1. Choose **Share window** and pick a non-sensitive application. Type a question such as “How can I save a copy?”
2. Press **Preview request**. Waypilot prepares one marked snapshot locally. Review the thumbnail and question. The preview expires after 60 seconds.
3. Click **Send this frame, labels and question to OpenAI once** to submit that observation through the default Codex model. By default, every request needs a new preview and approval. **Scan UI** remains local.

`Esc` stops sharing and cancels pending work. It cannot recall data already sent. Waypilot uses an ephemeral, read-only Codex invocation with shell tools and web search disabled, and a private temporary directory in `/dev/shm`. It does not read login tokens, switch to API keys or execute returned instructions. Codex runs as a separate application; use a trusted installation and review your account's data controls before sharing. This is a CLI integration, not native OAuth or the Codex app-server.

## Ask a local vision model

The default HUD uses deterministic search. To opt in to Ollama, start a trusted local server (`OLLAMA_NO_CLOUD=1 ollama serve` in a separate terminal if it's not running). Waypilot does not start the server or download models. Use an installed vision model that supports structured output, for example `gemma3:4b`:

```bash
cargo build --locked -p waypilot-cli
target/debug/waypilot providers list
target/debug/waypilot providers test gemma3:4b
target/debug/waypilot gui --ollama gemma3:4b
```

`providers test` checks model metadata, not inference. Choose **Share window**, select one non-sensitive application, then ask a question such as “How can I save a copy?” with **Ask Ollama** or Enter. **Scan UI** still uses OCR only. Before sharing, **Share window** opens the window picker without calling Ollama. Submit the goal again once sharing is active. Demo and automatic startup scans cannot be combined with `--ollama`.

Each question sends one marked PNG (up to 1568 pixels on its longest side), a table of up to 128 OCR labels and the question to `127.0.0.1:11434`. HTTP proxies, redirects and models identified as remote are disabled. Use a server you control: the client cannot verify what another process does with its inputs. Model output alone cannot operate the desktop. Press `Esc` to cancel and stop sharing.

The HUD shows the validated steps once streaming is complete. Positions are relative to the shared snapshot, not the current desktop. Unknown IDs and confidence below 0.70 produce no position. A valid model box without an ID is labeled as an estimate. After changing menus or windows, ask again for a fresh observation.

## Continue a walkthrough

After the first answer, keep the same window shared. **Next** and **Prev** only browse the current snapshot. To get a new observation, use the controls below the instruction:

| Control | What happens |
| --- | --- |
| **Continue** | Check a fresh frame against your original goal after you try the current step. Works even if the answer had only one step. |
| **I’m stuck** | Reassess the current window and ask for another route or an explanation of what’s missing. |
| **Watch once** | Before acting, arm a local change detector for up to 60 seconds. A stable visual change triggers one recheck. **Stop watching** cancels it. |
| **Done** | Forget the walkthrough, clear the prompt and stop sharing. |

For example, ask how to export a document. If the first instruction is to open File, click **Watch once**, tuck the HUD, then open the menu. With ChatGPT, restore the HUD when the strip says **REVIEW**. Check the new snapshot and expand the recent instructions before approving. Ollama runs locally without a cloud preview.

The compact strip shows **Watch once** when idle, **Stop watch** while armed, and **Review frame** when the next ChatGPT preview is ready. **SHARING** means the portal is open, not that the watcher is armed. Watch compares a small brightness grid every 350 ms against the last frame the model saw, even if you acted before arming it. It looks for a stable changed area, not proof of a completed step. Watch once never approves a cloud request.

With ChatGPT, **Continue** opens a local preview even when the change detector sees no difference. Check the frame number and age: the number counts video samples received during this share, not button presses. An unchanged number means no newer sample arrived. A higher number can still show identical content. Waypilot warns about similar views and waits for your approval.

If clicking the HUD closes a menu, choose **Retake in 3s** in the preview, then reopen the menu. This discards the previous approval and replaces the preview without adding a walkthrough step. If a separate dialog never appears in the preview, share that window explicitly. Automatic checks and unreviewed Ollama continuations still require a visible change; choose **I’m stuck** to deliberately reassess the same view.

Waypilot keeps the original goal and up to three recent instructions with feedback in memory for this walkthrough. New requests include only the latest marked frame and label table, never earlier screenshots or target coordinates. Manual and Assisted ChatGPT follow-ups each need a new approval. Submitting a new question starts over; editing the goal disables follow-ups until you restore the text or submit it as a new task.

## Choose how to continue

**Manual** is the default. After the first answer, **Assisted** automatically rearms change detection after each answer, but still waits for your approval on every ChatGPT preview. Ollama can recheck locally with **Continuous**.

**Continuous…** opens a separate confirmation. **Allow 3 automatic OpenAI requests** permits up to three changed frames, their OCR labels, the goal and recent instructions to go to OpenAI through Codex without another preview. The permission applies only to this walkthrough and window share for at most five minutes. Animations and unrelated changes can trigger requests. Do not use this mode on sensitive content. The compact HUD shows **AUTO · CLOUD** and **Stop auto** while active.

Both modes stop after three rechecks, five minutes, a 60-second watch timeout or a failed request. **Stop auto** cancels the current automatic request and returns to manual guidance. Manual navigation, a new question, pausing, a window-close check, the shield or ending the share also disarms automatic requests. **Esc** stops sharing. Neither mode grants permission to operate the desktop.

## Move Waypilot out of the way

Click **Tuck** (`Ctrl+M`) to shrink the HUD to a strip in the opposite right corner. Click **Restore** to return to the same step and position. Sharing stays active and **ESC** remains available. Neither action takes a new screenshot or sends another request.

On Wayland layer-shell, **Move** (`Ctrl+Shift+M`) cycles between top center, bottom center, top right and bottom right. While tucked it switches between the two right corners. The shortcuts work when Waypilot has keyboard focus.

## Do it for me: review a visual click

With `gui --provider codex` or `gui --ollama MODEL`, choose **Do it for me**. Type your goal and press **Share window** to choose a non-sensitive app. The question stays in the entry. Press **Preview request** and approve the marked snapshot for ChatGPT, or **Ask Ollama** for local inference. Do not switch to **Local pointer · no AI** for a model-assisted task.

For a new ChatGPT goal that names exactly one supported control in the preview, you can check **Also click … once** before sending. For example, ask for a blank document with the **Blank document** tile visible. Check the foreground app and title first: they can differ from the shared window. The checkbox is off by default. Sending the frame alone never grants input permission. Keep the mouse still after sending. The permission expires after 20 seconds and only applies if the model picks that same marked control on this turn.

If Waypilot cancels the permission while waiting, **Click cancelled** explains why. A new approval is required. When the answer contains a single supported press on a unique, high-confidence mark, choose **Run · click “…” once** to execute it without asking the model again. **More → Ask again** requests another assessment instead of running an action. This button authorizes one local check and click, not a workflow or a second model request. Both paths verify a fresh local region with `grim`, briefly show the amber target and click once if the checks still pass. Local regions may contain overlapping windows and are never sent to the model. Move the pointer or press Esc in the HUD to interrupt.

Before a visual click, Waypilot moves the HUD off the target window when space permits. Keep the mouse still until the click finishes. If ordinary OCR misses the label, Waypilot checks the same pixels for sparse text. It only joins closely adjacent words on a single line and rejects ambiguous or low-confidence matches.

The click requires the guarded virtual pointer on one unrotated output, including XWayland. A missing, ambiguous or unsupported target blocks execution. One observation can authorize at most one visual click. An unchanged label is not proof of success.

Choose **Continue** to reassess the new shared view with the same goal. Alternatively, before approval, opt in to watch once after the click. A settled change prepares another ChatGPT preview (not an upload) or asks local Ollama once. Neither choice approves another click. Unconfirmed delivery never triggers an automatic retry.

## Do it for me: review a group of display changes

In **Manual** mode, share a trusted native Wayland application and ask ChatGPT or Ollama for a change, for example “Wrap long lines and switch the theme to Dark.” Keep the relevant controls visible. For a dropdown or list, include the exact new option in the question. The model identifies the controls, not the option index or any desktop coordinates.

In **Do it for me**, **Review changes** appears when the entire answer consists of one to three supported, marked display checkbox or selection changes and the foreground app is eligible for native accessibility. Click it to check the controls locally. **Check the name and title of the foreground window**, which can differ from the portal share. Compare the amber targets and the list with what you asked for. Choose **Guide me instead** to decline or **Approve listed changes once** to run them.

Waypilot checks every control again between actions. It skips changes already satisfied by an earlier action and stops if a result is unclear, a control moves, focus changes, or an effect is reversed. Reviews expire after 18 seconds; execution has at most 10 seconds. Move the pointer, press Esc in the HUD or use `waypilot stop` to interrupt. Completed changes are not rolled back. The local loop sends no further frames. **Continue** requests a fresh model assessment under the usual sharing rules and cannot reuse approval.

This path requires AT-SPI. XWayland, custom-drawn widgets without accessibility support, hidden controls, and plans involving typing, buttons or menus are not eligible for grouped approval. Existing individual reviews remain separate.

## Find the suggested control

For both ChatGPT and Ollama, the HUD highlights the current step on a **snapshot**, not live video. Teal outlines a label found by OCR. Amber outlines a model estimate. Previous and Next change the highlight without another upload. A step without a validated target has no picture.

For a matched label, Waypilot can also offer **Find “label” in app · title**. Check the named window before pressing it: this is a separate local accessibility search in the focused application, which may differ from the shared window. No screenshot is taken or transmitted. Only one enabled, exact label match in a complete AT-SPI scan gets a three-second click-through ring. Its position comes from the live widget, never from the shared frame. If the app is unsupported or the result is ambiguous, use the snapshot instead. If a verified control is under the HUD on the same output, Waypilot moves to a clear anchor when one is available. It never guesses a desktop position from a portal screenshot.

## Let Waypilot open menus

In **Manual** mode, share a trusted native Wayland app with a traditional menu bar. Try “Show me where Export is under File. Start with the File menu.” When the model suggests a menu path anchored to a recognized label, **Review menu navigation** checks the named foreground window through AT-SPI. It does not use portal pixels as click coordinates. The focused app may differ from the shared app.

1. Check the app, title, window address, amber highlight and proposed route. If they do not match your intent, choose **Skip**.
2. **Open menus once** authorizes that route only. Waypilot can expand up to three named menus. It checks each newly exposed menu and stops before a command, missing item or ambiguous match. If Export is a command, it stays unselected.
3. Move the pointer away to interrupt navigation, use **Stop navigation**, or press **Esc** in the HUD to end sharing. Stopping cannot undo an already dispatched menu expansion. Use **Continue** for another observation.

This is not general pointer or keyboard automation. Only native menu branches with supported accessibility actions are eligible. The application must expose its menu bar and children, and report expansion or newly visible items. Web menus, unsupported toolkits and unverified targets remain guidance-only. The focus and cursor checks run between actions; Waypilot can detect keyboard input in its own HUD, not all keystrokes in other applications. No menu approval starts a model request.

## Press a button or change a checkbox

In **Do it for me**, open **More** for individual actions and try “Turn on Word wrap” with the **Word wrap** checkbox visible, or “Press Preview” with a visible **Preview** button. When the model identifies a supported label, choose **Review checkbox** or **Review button**. Waypilot independently looks up the named control in the focused native Wayland app. Verify the window, amber highlight and proposed change before approving it once. Use **Skip** to cancel.

The first version supports a limited set of English names for navigation and display controls, including Preview, Zoom In, Zoom Out, Settings, Word wrap, Show line numbers, Show grid and Match case. It does not activate arbitrary labels, type text or submit forms. The application defines what its buttons actually do; use trusted apps only. A control must be unique, visible, enabled, and expose the expected accessibility role and action. Ambiguous, already-satisfied, unsupported or stale requests never get a fallback coordinate click.

Waypilot checks the requested checkbox state again before dispatch and reads it back afterward. A button press can open another window or leave no observable change. If the result is unconfirmed, check the app and use **Continue**. Waypilot does not repeat an uncertain press. Cloud consent and Continuous mode never grant control permission.

## Fill an empty search field

In Manual mode, use a native Wayland app with an empty, visible **Find**, **Search** or **Filter** field. Try `Enter "café" in the Find field without submitting it.` Choose **Review text entry**, check the highlighted app and field, edit the proposed text if needed, then choose **Insert text once**. If the question contains exactly one supported double-quoted literal, Waypilot prefills the card from your question. Otherwise the card starts empty. The model can suggest a field but cannot supply the text.

The field must have a unique matching accessible name, a single-line editable role and a zero character count. The card accepts up to 128 non-sensitive characters. Waypilot inserts once via AT-SPI without using the clipboard or pressing Enter, then checks the character count, not the contents. It does not clear or replace existing text. Password fields, known terminal applications, web documents, multiline editors and unverified targets are unsupported.

Text typed only in the approval card is not included in the provider request. **The original question and later screenshots may contain the text**, and some applications search as soon as text changes. Do not use this for secrets or personal data.

## Choose an option or scroll

In **Manual** mode, try `Set Zoom to "150%"` with a named native dropdown in view. Choose **Review selection**, check the highlighted widget and current value, then choose a different value and press **Select once**. The options come from the focused application through AT-SPI, not a model-supplied index. A single quoted value in your question is preselected only if it matches an option exactly. Otherwise the first row is a placeholder.

Supported display controls include Zoom, Sort by, Layout, Orientation and Font size. The widget must expose one current selection and 2–64 distinct, enabled options. Editable combos, multi-select lists, unnamed controls and ambiguous choices stay guidance-only.

During a shared Manual walkthrough, **Scroll in app…** works independently of model targeting. Check the foreground window and highlighted vertical scrollbar, choose **Up** or **Down**, then **Scroll once**. This moves by up to three native increments, bounded by the scrollbar’s limits. Multiple visible vertical scrollbars, hidden overlay scrollbars and missing accessibility values prevent dispatch. Waypilot checks the new position without issuing a second scroll. Use **Continue** to refresh the shared snapshot.

Both reviews expire after 18 seconds. The app, options or initial position must still match when you approve. Neither operation uses pointer injection, captures an extra screenshot or sends choices to a provider. The foreground app can differ from the shared window; check the name before approving.

## Local pointer and Wordcraft tasks (experimental)

Launch your application normally. Choose **More → Local pointer · no AI** in Waypilot for a Wayland or XWayland window that lacks accessible controls. This separate mode uses `grim` and English Tesseract, not the portal or a model. Region capture can include overlapping content. Use a trusted, non-sensitive window with no overlays and one unrotated monitor.

Waypilot uses Hyprland’s logical coordinates and Wayland input for both window types. For XWayland the visible client list must also confirm the same unpinned window, process, class, title, workspace, output and bounds. These checks cannot authenticate an X11 application or detect every popup. AT-SPI actions remain native-only; Waypilot never silently substitutes a click.

```bash
target/debug/waypilot doctor --json
target/debug/waypilot gui --virtual-pointer
```

`virtual_pointer_advertised` reports whether Hyprland exposes the protocol, not whether it will accept a gesture. Discovery does not create a virtual device. Waypilot does not change compositor permissions or try a different input method on failure.

1. Focus the app and enter a visible label such as `Preview`, a supported request such as `click Preview`, or a local zoom goal such as `increase zoom to 150%`. Press Enter or **Review**. To search for the words themselves, use a quoted query, e.g. `text "increase zoom to 150%"`.
2. Check the foreground app, title, address and amber target. OCR locates text; it **cannot establish what a click will do**. Move Waypilot clear of the target. If the match is wrong, use **Clear** or `Esc`.
3. Within 30 seconds of starting the scan, explicitly choose **Wheel down once**, **Wheel up once**, or **Click once**. Click is offered only for the supported navigation/display button names. Do not hold modifiers or mouse buttons. The pointer moves to the label and stays there, even if the subsequent action is cancelled.

Waypilot checks the focused window, output, cursor, clients, layers and fresh OCR before moving and again before the gesture. It refuses uncertain targets and checks the label afterward when the same window is still available. A changed label is not proof of task completion. A new gesture requires a new lookup. Cursor movement during verification, a key received by the HUD, `Esc` or `waypilot stop` can interrupt pending work, but cannot recall dispatched input. Hyprland IPC checks and Wayland delivery are not atomic; pop-ups and physical keys delivered to another app may be invisible to Waypilot.

On Omarchy, the bar and notification deck can occupy large transparent surfaces. Waypilot checks the shell process against the layer owner and reads bar geometry and notification state from the local shell socket. A covered target, active notification over the task area, bar drag or unverifiable shell response stops the task. Wait for the area to clear and locate the control again.

**Switch without restarting.** `--virtual-pointer` starts locally and remains incompatible with demo, startup scans and provider flags. If a provider is selected, **Use AI · share window** keeps your question and opens the picker. Otherwise use **Back to guidance** and select ChatGPT before sharing. A model suggestion never authorizes input by itself.

### Wordcraft: open View and zoom to 150%

1. Open a non-sensitive document in English Wordcraft using your normal launcher. Leave its display setting unchanged.
   Maximize the window: a narrow View ribbon can collapse Zoom In and Zoom Out into a dropdown. Keep the bottom-right percentage visible and start at 100%, 110%, 120%, 130% or 140%. If approval is disabled, the card explains why. After correcting the issue, locate View again.
2. In **Local pointer**, type `increase zoom to 150%` and press Enter. Waypilot locates View and reads the current zoom rather than searching the document for the sentence. It supports a single absolute increase to 110%, 120%, 130%, 140% or 150% from a lower ten-point setting of at least 100%. It never rounds a request. This is a local command, not a general language model. Use a shared-window provider for broader questions.
3. Check the named window and target. Enter only prepares a review. Under **AWAITING APPROVAL**, click **Approve & run · zoom to 150%**. If the HUD shows **BLOCKED**, follow the reason on the card and review again. **RUNNING** reports the current step. The approval authorizes just this display change: open View if needed, then at most five Zoom In clicks. A typed goal only offers the matching task. For a separate one-shot tab click, enter e.g. `open View tab` or the label itself. Supported tabs include Home, Insert, Draw, Design, Layout, References, Mailings, Review and View. The whole task is limited to six clicks and 25 seconds. Each increase must show exactly ten more percentage points in the status bar. If the readout cannot be verified, the task stops rather than retrying.

**Known limitation:** In isolated XWayland tests, tab switching worked, but Zoom In sometimes left the readout unchanged. Waypilot stops in that case. Check the document and adjust zoom manually rather than assuming the task finished.

Leave the mouse still and release modifiers before approval. Move the mouse to interrupt, press Esc in the HUD or run `waypilot stop`. Global keyboard interruption is not available. A partially completed task can leave a tab open or a different zoom level; use Wordcraft’s zoom controls to change it back.

## Inspect controls without a screenshot

Build with `cargo build -p waypilot-cli`, then run the following and focus a non-sensitive test application before the delay expires:

```bash
sleep 3; target/debug/waypilot inspect --accessibility-only --query Settings --json
```

`--accessibility-only` never starts `grim` or Tesseract. The JSON includes `snapshot.accessibility` (status, control count and elapsed time) and a `semantic` object on accessible controls. It can include private labels and descriptions; review before sharing. The inspector requires a unique top-level window with the same process ID and title, ignores password subtrees, and never calls text-content, value or action methods.

Region scans and the default `inspect` command combine accessibility information with OCR. Matching labels with overlapping bounds use the widget bounds and set `semantic.ocr_confirmed`. Without a usable tree, OCR still works. Pass `--ocr-only` to skip AT-SPI2. Processing a portal frame, local screenshot or demo never queries the desktop accessibility tree. The separate **Find** button explicitly starts a local lookup by name.

## Searching for text

Type `text "waypilot for the win"` or simply `"waypilot for the win"` to require the whole phrase. Quoted searches ignore case and extra whitespace, but preserve word order, punctuation and words such as `for` and `the`. The phrase can span neighboring OCR boxes on the same line. `"win"` won't match `Window`. Unquoted queries prefer exact labels and phrases before offering possible keyword matches.

## Global shortcuts

Open **?** or **F1** → **Enable global shortcuts…** to request desktop bindings for tuck/restore (`Ctrl+Alt+W`), Continue (`Ctrl+Alt+N`) and emergency stop (`Ctrl+Alt+Esc`). These are preferences, not guaranteed bindings. The panel reports what the portal returns. Disable them from the same panel. No shortcut approves a cloud preview.

Hyprland’s portal may report no key. For a compositor binding of your choice, the equivalent commands are `waypilot toggle-hud`, `waypilot continue` and `waypilot stop`. These commands target the running HUD; Continue does nothing outside a current walkthrough. Waypilot does not change your compositor configuration.

## Keyboard shortcuts (in-app)

| Key | Action |
|---|---|
| `Escape` | Emergency Stop: clear annotations, cancel active request, halt session |
| `Ctrl+M` | Tuck or restore the HUD without ending the session |
| `Ctrl+Shift+M` | Move the HUD to another edge on layer-shell |
| `Ctrl+P` | Pause or resume guidance. Live guidance requires the original window and a fresh scan. |
| `Ctrl+D` | Toggle synthetic Demo guidance overlay annotations |
| `Ctrl+O` | Load local screenshot for offline inspection |
| `?` / `F1` | Toggle keyboard shortcut reference |
| `Ctrl+Q` | Quit Waypilot |

Hyprland desktop events cancel pending region scans and pause active region guidance. A periodic check covers geometry changes that don't emit events. Returning to a workspace doesn't automatically restart capture. The session keeps the last 200 transitions in memory, with monotonic timestamps, phase labels, generation numbers and policy decisions only.

## License

[MIT](LICENSE)
