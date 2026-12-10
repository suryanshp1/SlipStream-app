<script lang="ts">
  import {
    Plus,
    Play,
    Pause,
    Gauge,
    Search,
    X,
    Command,
    PanelBottom,
    HelpCircle,
  } from 'lucide-svelte';
  import type { TelemetrySnapshot } from '../lib/types';

  interface Props {
    telemetry: TelemetrySnapshot;
    filterText: string;
    inspectorOpen: boolean;
    onOpenIntake: () => void;
    onResumeAll: () => void;
    onPauseAll: () => void;
    onToggleAltSpeed: () => void;
    onOpenVpn: () => void;
    onOpenPalette: () => void;
    onToggleInspector: () => void;
    onStartTour: () => void;
  }

  let {
    telemetry,
    filterText = $bindable(),
    inspectorOpen,
    onOpenIntake,
    onResumeAll,
    onPauseAll,
    onToggleAltSpeed,
    onOpenVpn,
    onOpenPalette,
    onToggleInspector,
    onStartTour,
  }: Props = $props();
</script>

<header class="toolbar" data-tauri-drag-region>
  <div class="toolbar-left" data-tauri-drag-region>
    <button class="btn btn-primary" data-tour="add-magnet" onclick={onOpenIntake} title="Add Magnet or .torrent (⌘N)">
      <Plus size={14} strokeWidth={2.3} />
      <span>Add Magnet</span>
    </button>

    <div class="segmented" role="group" aria-label="Queue Transport">
      <button class="seg-btn" title="Resume All" onclick={onResumeAll}>
        <Play size={13} strokeWidth={2} />
        <span>Resume</span>
      </button>
      <button class="seg-btn" title="Pause All" onclick={onPauseAll}>
        <Pause size={13} strokeWidth={2} />
        <span>Pause</span>
      </button>
      <button
        class="seg-btn"
        class:alt-engaged={telemetry.alt_speed_engaged}
        title="Toggle Alt-Speed Scheduler Limit"
        onclick={onToggleAltSpeed}
      >
        <Gauge size={13} strokeWidth={2} />
        <span>{telemetry.alt_speed_engaged ? 'Alt-Speed ON' : 'Alt-Speed'}</span>
      </button>
    </div>
  </div>

  <div class="toolbar-right" data-tauri-drag-region>
    <button
      class="vpn-hud-btn"
      class:is-locked={telemetry.shield_status === 'locked_verified'}
      class:is-halted={telemetry.shield_status === 'halted_blocked'}
      class:is-warn={telemetry.shield_status === 'rebinding_or_warning'}
      onclick={onOpenVpn}
      title="Open VPN Sentinel"
    >
      {#if telemetry.shield_status === 'locked_verified'}
        <span class="dot dot-green"></span>
        <span class="mono">VPN · {telemetry.bound_vpn_interface}</span>
      {:else if telemetry.shield_status === 'halted_blocked'}
        <span class="dot dot-red"></span>
        <span class="mono">Kill-Switch Active</span>
      {:else if telemetry.shield_status === 'rebinding_or_warning'}
        <span class="dot dot-amber"></span>
        <span class="mono">DNS Warning</span>
      {:else}
        <span class="dot dot-muted"></span>
        <span>VPN Unbound</span>
      {/if}
    </button>

    <div class="filter-box">
      <Search size={13} class="filter-icon" />
      <input
        class="filter-input"
        type="text"
        placeholder="Filter queue…"
        aria-label="Filter transfer queue"
        bind:value={filterText}
      />
      {#if filterText}
        <button
          type="button"
          class="filter-clear"
          title="Clear filter"
          onclick={() => (filterText = '')}
        >
          <X size={12} />
        </button>
      {/if}
    </div>

    <button class="btn btn-icon" data-tour="command-palette" title="Command Palette (⌘K)" onclick={onOpenPalette}>
      <Command size={14} strokeWidth={1.9} />
    </button>

    <button
      class="btn"
      class:inspector-active={inspectorOpen}
      data-tour="inspector-toggle"
      title="Toggle Inspector Drawer (⌘I)"
      onclick={onToggleInspector}
    >
      <PanelBottom size={14} strokeWidth={1.9} />
      <span>Inspector</span>
    </button>

    <button class="btn btn-icon btn-ghost" title="Guided Onboarding Tour" aria-label="Start Guided Tour" onclick={onStartTour}>
      <HelpCircle size={15} strokeWidth={1.9} />
    </button>
  </div>
</header>

<style>
  .toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 14px;
    height: 52px;
    min-height: 52px;
    background: var(--bg-panel);
    border-bottom: 1px solid var(--border-subtle);
    gap: 10px;
  }

  .toolbar-left,
  .toolbar-right {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .segmented {
    display: inline-flex;
    align-items: center;
    height: 30px;
    padding: 2px;
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    gap: 1px;
  }

  .seg-btn {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 24px;
    padding: 0 9px;
    border-radius: 4px;
    font-size: 12px;
    font-weight: 540;
    color: var(--text-secondary);
    transition: background 110ms ease, color 110ms ease;
    white-space: nowrap;
  }

  .seg-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .seg-btn.alt-engaged {
    background: var(--accent-amber-soft);
    color: var(--accent-amber);
    font-weight: 620;
  }

  .vpn-hud-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 28px;
    padding: 0 10px;
    border-radius: 999px;
    font-size: 11.5px;
    font-weight: 560;
    background: var(--bg-panel-elevated);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    transition: border-color 120ms ease, background 120ms ease;
    white-space: nowrap;
  }

  .vpn-hud-btn:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .vpn-hud-btn.is-locked {
    color: var(--accent-emerald);
    border-color: rgba(16, 185, 129, 0.25);
  }

  .vpn-hud-btn.is-halted {
    color: var(--accent-crimson);
    border-color: rgba(239, 68, 68, 0.3);
    background: var(--accent-crimson-soft);
  }

  .vpn-hud-btn.is-warn {
    color: var(--accent-amber);
    border-color: rgba(245, 158, 11, 0.3);
  }

  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    flex-shrink: 0;
  }
  .dot-green {
    background: var(--accent-emerald);
    box-shadow: 0 0 6px var(--accent-emerald);
  }
  .dot-red {
    background: var(--accent-crimson);
    box-shadow: 0 0 6px var(--accent-crimson);
  }
  .dot-amber {
    background: var(--accent-amber);
  }
  .dot-muted {
    background: var(--text-muted);
  }

  .filter-box {
    position: relative;
    display: flex;
    align-items: center;
    width: 172px;
    height: 28px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-panel-elevated);
    padding: 0 8px;
    gap: 6px;
    transition: border-color 120ms ease, box-shadow 120ms ease;
  }

  .filter-box:focus-within {
    border-color: var(--accent-cyan);
    box-shadow: 0 0 0 2px var(--accent-cyan-soft);
  }

  :global(.filter-icon) {
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .filter-input {
    width: 100%;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 12px;
    outline: none;
  }

  .filter-input::placeholder {
    color: var(--text-muted);
  }

  .filter-clear {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
    padding: 2px;
    border-radius: 4px;
  }

  .filter-clear:hover {
    color: var(--text-primary);
    background: var(--bg-hover);
  }

  .inspector-active {
    background: var(--bg-selected);
    color: var(--accent-cyan);
    border-color: rgba(56, 189, 248, 0.28);
  }
</style>
