# DESIGN.md

Design system and UX specification for **Slipstream** — *macOS Adaptive Surface & Precision Telemetry*.

## 1. Aesthetic Direction & Principles

Slipstream is a native-feeling macOS utility designed to replace both disjointed floating-inspector clients (Transmission) and dense cross-platform Qt interfaces (qBittorrent).

- **Adaptive Native Surfaces**: Crisp titanium & translucent slate in Light Mode; deep anodized graphite & precision cyan in Dark Mode (`@media (prefers-color-scheme: dark)`).
- **Single-Window macOS HIG Ergonomics**: One unified workspace (`1220 × 780` default, `920 × 580` minimum) using `TitleBarStyle::Overlay` with hidden window title and draggable `data-tauri-drag-region` chrome.
- **High-Density Telemetry Without Clutter**: Tabular monospaced figures (`font-variant-numeric: tabular-nums`) for speeds, ETAs, ratios, and info-hashes, paired with calm, scannable status pills.
- **Zero-Latency Perceived Speed**: Virtualized queue rows (`58px` fixed height) for 60 fps scrolling at 2,000+ torrents, crisp `80–120ms` micro-transitions, and keyboard-first navigation (`⌘K`, `⌘N`, `⌘I`, `⌘,`).

---

## 2. Color System & Semantic Tokens

Defined in `src/app.css` under `:root`:

### Surfaces & Borders
| Token | Light Mode | Dark Mode | Usage |
| :--- | :--- | :--- | :--- |
| `--bg-app` | `#f4f5f7` | `#0c1018` | Root window canvas |
| `--bg-sidebar` | `rgba(236, 239, 244, 0.86)` | `rgba(16, 21, 31, 0.85)` | Translucent left navigation rail |
| `--bg-panel` | `#ffffff` | `#121824` | Primary cards, inputs, modals |
| `--bg-panel-elevated` | `#f8f9fb` | `#171f2e` | Buttons, elevated toolbars, drawer headers |
| `--bg-subtle` | `rgba(15, 23, 42, 0.035)` | `rgba(255, 255, 255, 0.03)` | Badges, recessed wells |
| `--bg-hover` | `rgba(15, 23, 42, 0.055)` | `rgba(255, 255, 255, 0.055)` | Row & button hover states |
| `--bg-selected` | `rgba(0, 114, 229, 0.1)` | `rgba(56, 189, 248, 0.14)` | Selected torrent row |
| `--border-subtle` | `rgba(15, 23, 42, 0.08)` | `rgba(255, 255, 255, 0.075)` | Hairline dividers & control borders |
| `--border-strong` | `rgba(15, 23, 42, 0.16)` | `rgba(255, 255, 255, 0.14)` | Input borders, modal frames |

### Typography & Semantic Accents
| Token | Light Mode | Dark Mode | Usage |
| :--- | :--- | :--- | :--- |
| `--text-primary` | `#0f172a` | `#eef2f7` | Primary labels, torrent names |
| `--text-secondary` | `#475569` | `#94a3b8` | Metadata, secondary controls |
| `--text-muted` | `#7b889c` | `#64748b` | Subtle hints, section headers |
| `--accent-cyan` | `#0072e5` | `#38bdf8` | Primary actions, active nav, focus rings |
| `--accent-emerald` | `#059669` | `#10b981` | VPN Locked, Stream to IINA/VLC CTA |
| `--accent-amber` | `#d97706` | `#f59e0b` | Post-wake rebinding, DNS warning, Alt-Speed |
| `--accent-crimson` | `#dc2626` | `#ef4444` | VPN Halted, Malware Shield alert, destructive actions |

### Radius & Elevation
- `--radius-sm`: `6px` (buttons, inputs)
- `--radius-md`: `8px` (cards, segmented controls)
- `--radius-lg`: `11px` (modals, command palette)
- `--shadow-sm`: Subtle `1px` surface lift
- `--shadow-modal`: Deep ambient drop shadow + `1px` hairline ring

---

## 3. Typography

- **UI Font (`--font-ui`)**: `-apple-system, BlinkMacSystemFont, "SF Pro Text", "SF Pro Display", "Helvetica Neue", sans-serif`
  - Base body size: `13px`, line-height `1.45`, `-webkit-font-smoothing: antialiased`.
- **Monospace Font (`--font-mono`)**: `"SF Mono", ui-monospace, Menlo, Monaco, monospace`
  - Applied via `.mono` with `font-variant-numeric: tabular-nums` for transfer speeds, byte counts, ETAs, piece indices, and BTIH hashes so numbers never jitter at 4 Hz updates.

---

## 4. Layout Architecture & Component Hierarchy

```text
+-------------------------------------------------------------------------+
| (macOS traffic lights)   Toolbar [Add Magnet] [Resume|Pause|Alt] [VPN]  |
+------------------+------------------------------------------------------+
| Sidebar          |  Main Workspace                                      |
| - Brand header   |  - TransferQueue (virtualized 58px rows)             |
| - Transfers:     |    OR SearchCockpit / VpnSentinelView / SettingsView |
|   All / Down /   |                                                      |
|   Seed / Paused  |------------------------------------------------------|
| - Network/Tools: |  InspectorDrawer (collapsible bottom pane)           |
|   Search & Grab  |  Tabs: Files | Peers | Pieces | Trackers | Shield    |
|   VPN Sentinel   |                                                      |
|   Preferences    |                                                      |
| - Live Telemetry |                                                      |
|   Sparklines &   |                                                      |
|   Power/Disk HUD |                                                      |
+------------------+------------------------------------------------------+
```

### Key Components (`src/components/`)
- **`Sidebar.svelte`**: Fixed translucent left rail. Houses `NavView` switching (`all`, `downloading`, `seeding`, `paused`, `search`, `vpn`, `settings`), live counts, VPN status pill (`Locked`, `Halted`, `DNS`, `Off`), and live download/upload sparklines + power/disk status.
- **`Toolbar.svelte`**: Draggable top bar (`data-tauri-drag-region`) with primary `Add Magnet` CTA, segmented transport group (`Resume`, `Pause`, `Alt-Speed`), VPN Sentinel HUD pill, queue filter input, Command Palette trigger, and Inspector toggle.
- **`TransferQueue.svelte`**: Virtualized list (`ROW_HEIGHT = 58`) rendering only visible rows + overscan buffer. Supports single-click selection, double-click instant streaming, and contextual empty states.
- **`InspectorDrawer.svelte`**: Unified bottom drawer (replaces floating windows) with 5 tabs:
  - **Files**: Per-file checkboxes, sequential + MP4 tail pre-fetch toggle, and inline emerald `Stream` button for playable media.
  - **Peers**, **Pieces**, **Trackers**, and **Malware Shield** (highlights flagged executables).
- **`SearchCockpit.svelte`**: Zero-Python meta-search across built-in engines, Torznab (Prowlarr/Jackett), and BYO Cardigann YAML with category, min-seeders, quality, and sort controls.
- **`VpnSentinelView.svelte`**: Interface binding controls, one-click leak diagnostics, and macOS Tahoe DNS interface-ranking check.
- **`IntakeModal.svelte`**: Non-blocking `.torrent` / `magnet:` intake popover showing resolved file tree, Malware Shield warnings, destination disk free space, and split `Download` vs. `Stream in IINA` actions.
- **`CommandPalette.svelte`**: `540px` centered modal (`⌘K`) for instant keyboard-driven actions.

---

## 5. Interaction, Motion & Accessibility

- **Keyboard Shortcuts**:
  - `⌘N`: Open Intake Modal (Add Magnet / `.torrent`)
  - `⌘K`: Open Command Palette
  - `⌘I`: Toggle Inspector Drawer
  - `⌘,`: Open Preferences (`SettingsView`)
  - `Enter`: Select focused torrent row; `Double-click`: Stream in IINA/VLC
- **Drag & Drop**: Dropping any `.torrent` file onto the window opens `IntakeModal` pre-populated with file metadata and Malware Shield inspection.
- **Motion**: Keep transitions restrained (`120ms ease` for hover/border, `80ms ease` for button press `scale(0.98)`). Avoid decorative animations that compete with 4 Hz telemetry updates.
- **Selection & Focus**:
  - App chrome uses `user-select: none` for native desktop feel; `input`, `textarea`, `select`, and `code` enable `user-select: text`.
  - All interactive controls expose `2px solid var(--accent-cyan)` `:focus-visible` outlines.
- **Menu Bar HUD & Zero-Footprint Mode**: Closing the main window unloads `WKWebView` while the Menu Bar icon reflects live transfer activity and VPN Shield state (Green = verified, Amber = rebinding/DNS warning, Red = halted).
