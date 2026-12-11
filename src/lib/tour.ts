import type { NavView } from './types';

export type TourPlacement = 'center' | 'top' | 'bottom' | 'left' | 'right';

export interface TourShortcutHint {
  keys: string;
  label: string;
}

export interface TourCodeSnippet {
  label: string;
  code: string;
}

export interface TourStep {
  id: string;
  title: string;
  description: string;
  tip?: string;
  view: NavView;
  targetSelector: string | null;
  preferredPlacement: TourPlacement;
  shortcuts?: TourShortcutHint[];
  codeSnippet?: TourCodeSnippet;
}

export const ONBOARDING_STORAGE_KEY = 'slipstream.onboarding.v1';
export const ONBOARDING_VERSION = 1;

export interface OnboardingRecord {
  version: number;
  completed: boolean;
  dismissedAt: number;
}

export const ONBOARDING_STEPS: TourStep[] = [
  {
    id: 'welcome',
    title: 'Welcome to Slipstream',
    description:
      'An Apple Silicon-first BitTorrent client built with pure Rust and native macOS ergonomics—zero telemetry, kernel-locked VPN protection, instant IINA/VLC streaming, and multi-engine search.',
    tip: 'Use the arrow keys (← / →) to step through this guide, or press Esc to skip anytime.',
    view: 'all',
    targetSelector: null,
    preferredPlacement: 'center',
    shortcuts: [
      { keys: '⌘N', label: 'Add Magnet / .torrent' },
      { keys: '⌘K', label: 'Command Palette' },
      { keys: '⌘I', label: 'Inspector Drawer' },
      { keys: '⌘,', label: 'Preferences' },
    ],
  },
  {
    id: 'intake-shield',
    title: 'Add Torrents & Malware Shield',
    description:
      'Click Add Magnet (⌘N) or drop any .torrent file onto the window. Before a single byte downloads, Malware Shield inspects the file tree for risky executables (.app, .pkg, .dmg, Mach-O) and stamps completed files with macOS quarantine metadata.',
    tip: 'Enable Watch & Purge in the intake modal for disposable streaming sessions.',
    view: 'all',
    targetSelector: '[data-tour="add-magnet"]',
    preferredPlacement: 'bottom',
  },
  {
    id: 'queue-streaming',
    title: '60 fps Queue & Instant Streaming',
    description:
      'Double-click any video transfer—or pick individual files in the Inspector (⌘I)—to stream straight into IINA or VLC over localhost HTTP 206 with eager MP4/MKV header pre-fetching.',
    tip: 'Use Resume, Pause, and Alt-Speed in the toolbar to control active queue bandwidth.',
    view: 'all',
    targetSelector: '[data-tour="inspector-toggle"]',
    preferredPlacement: 'bottom',
  },
  {
    id: 'search-cockpit',
    title: 'Zero-Python Search & Grab',
    description:
      'Query built-in public indexes, Prowlarr/Jackett Torznab endpoints, and custom Cardigann YAML concurrently in pure Rust. Toggle Deep Search for multi-page sweeps or Auto-Grab to start the healthiest swarm automatically.',
    tip: 'Filter live results by provider chip, minimum seeders, or quality tags (4K, HDR, FLAC, ARM64).',
    view: 'search',
    targetSelector: '[data-tour="search-deck"]',
    preferredPlacement: 'bottom',
  },
  {
    id: 'vpn-sentinel',
    title: 'Fail-Closed VPN Sentinel',
    description:
      'Lock every peer, DHT, and tracker socket directly to your utun interface via macOS IP_BOUND_IF / IPV6_BOUND_IF. If your VPN disconnects, Slipstream halts all traffic at 0 B/s instead of leaking over en0.',
    tip: 'Run "Verify Tunnel & DNS" anytime to audit your exit IP and macOS DNS resolver priority.',
    view: 'vpn',
    targetSelector: '[data-tour="vpn-policy"]',
    preferredPlacement: 'bottom',
  },
  {
    id: 'power-telemetry',
    title: 'MacBook Power, Thermal & SSD Guards',
    description:
      'Watch 4 Hz transfer sparklines alongside live hardware guards: IOPMAssertion idle-sleep locking with battery floor cutoffs, thermal-pressure protection, and low-SSD auto-pause.',
    tip: 'Closing the window unloads WebKit (0% UI CPU) while the Menu Bar HUD keeps running.',
    view: 'all',
    targetSelector: '[data-tour="sidebar-telemetry"]',
    preferredPlacement: 'right',
  },
  {
    id: 'mcp-agents',
    title: 'AI Agents via MCP (stdio)',
    description:
      'Connect Claude Desktop, Cursor, or Antigravity directly to Slipstream via slipstream-cli mcp over the 0600 ipc.sock socket. Agents can search indexers, inspect file trees, and queue downloads paused by default under VPN Sentinel & Malware Shield.',
    tip: 'Copy the mcpServers JSON from Preferences anytime—downloads start paused and block risky executables unless explicitly approved.',
    view: 'settings',
    targetSelector: '[data-tour="mcp-integration"]',
    preferredPlacement: 'left',
    shortcuts: [
      { keys: 'search_torrents', label: 'VPN-bound search' },
      { keys: 'inspect_torrent', label: 'Malware pre-flight' },
      { keys: 'download_torrent', label: 'Paused by default' },
      { keys: 'vpn_status', label: 'Kill-switch audit' },
    ],
    codeSnippet: {
      label: 'mcpServers JSON (Claude / Cursor / Antigravity)',
      code: `"slipstream": { "command": "/Applications/Slipstream.app/Contents/MacOS/slipstream-cli", "args": ["mcp"] }`,
    },
  },
  {
    id: 'command-palette',
    title: 'Command Palette & Preferences',
    description:
      'Press ⌘K to trigger any action from the keyboard, or open Preferences (⌘,) to configure MSE/PE RC4 encryption, *arr qBittorrent v2 API, RSS regex rules, and the Outbound Network Transparency audit.',
    tip: 'Replay this tour anytime from the ? button in the toolbar, ⌘K Command Palette, or Preferences.',
    view: 'all',
    targetSelector: '[data-tour="command-palette"]',
    preferredPlacement: 'bottom',
  },
];

export function hasCompletedOnboarding(): boolean {
  try {
    const raw = localStorage.getItem(ONBOARDING_STORAGE_KEY);
    if (!raw) return false;
    const parsed = JSON.parse(raw) as Partial<OnboardingRecord>;
    return Boolean(parsed && parsed.completed && (parsed.version ?? 0) >= ONBOARDING_VERSION);
  } catch {
    return false;
  }
}

export function markOnboardingCompleted(): void {
  try {
    const record: OnboardingRecord = {
      version: ONBOARDING_VERSION,
      completed: true,
      dismissedAt: Date.now(),
    };
    localStorage.setItem(ONBOARDING_STORAGE_KEY, JSON.stringify(record));
  } catch {
    // Ignore localStorage unavailability
  }
}
