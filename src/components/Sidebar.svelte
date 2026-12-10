<script lang="ts">
  import {
    Layers,
    ArrowDownToLine,
    ArrowUpFromLine,
    CheckCircle2,
    PauseCircle,
    Search,
    Shield,
    ShieldCheck,
    ShieldAlert,
    SlidersHorizontal,
    ArrowDown,
    ArrowUp,
    HardDrive,
    Zap,
    Moon,
  } from 'lucide-svelte';
  import type { NavView, TelemetrySnapshot } from '../lib/types';
  import { formatBytes, formatSpeed, sparklineAreaPath, sparklinePath } from '../lib/format';
  import appIcon from '../../src-tauri/icons/128x128@2x.png';

  export type { NavView };

  interface Props {
    activeView: NavView;
    telemetry: TelemetrySnapshot;
    enabledSearchEngineCount: number;
    onSelectView: (view: NavView) => void;
  }

  let { activeView, telemetry, enabledSearchEngineCount, onSelectView }: Props = $props();
</script>

<aside class="sidebar">
  <div class="titlebar-spacer" data-tauri-drag-region>
    <div class="brand" data-tauri-drag-region>
      <img class="brand-glyph" src={appIcon} alt="Slipstream" draggable="false" />
      <div class="brand-text" data-tauri-drag-region>
        <div class="brand-name">Slipstream</div>
        <div class="brand-sub">BitTorrent Client</div>
      </div>
    </div>
  </div>

  <nav class="nav-sections" aria-label="Primary">
    <div class="nav-group">
      <div class="nav-heading">Transfers</div>
      <button class="nav-item" class:active={activeView === 'all'} onclick={() => onSelectView('all')}>
        <span class="nav-label">
          <Layers size={15} strokeWidth={1.9} />
          <span>All Transfers</span>
        </span>
        <span class="nav-count mono">{telemetry.total_torrents}</span>
      </button>
      <button class="nav-item" class:active={activeView === 'downloading'} onclick={() => onSelectView('downloading')}>
        <span class="nav-label">
          <ArrowDownToLine size={15} strokeWidth={1.9} />
          <span>Downloading</span>
        </span>
        <span class="nav-count mono">{telemetry.active_downloads}</span>
      </button>
      <button class="nav-item" class:active={activeView === 'seeding'} onclick={() => onSelectView('seeding')}>
        <span class="nav-label">
          <ArrowUpFromLine size={15} strokeWidth={1.9} />
          <span>Seeding</span>
        </span>
        <span class="nav-count mono">{telemetry.seeding_count}</span>
      </button>
      <button class="nav-item" class:active={activeView === 'completed'} onclick={() => onSelectView('completed')}>
        <span class="nav-label">
          <CheckCircle2 size={15} strokeWidth={1.9} />
          <span>Completed</span>
        </span>
        <span class="nav-count mono">{telemetry.completed_count ?? 0}</span>
      </button>
      <button class="nav-item" class:active={activeView === 'paused'} onclick={() => onSelectView('paused')}>
        <span class="nav-label">
          <PauseCircle size={15} strokeWidth={1.9} />
          <span>Paused</span>
        </span>
        <span class="nav-count mono">{telemetry.paused_count}</span>
      </button>
    </div>

    <div class="nav-group">
      <div class="nav-heading">Network & Tools</div>
      <button class="nav-item" class:active={activeView === 'search'} onclick={() => onSelectView('search')}>
        <span class="nav-label">
          <Search size={15} strokeWidth={1.9} />
          <span>Search & Grab</span>
        </span>
        <span class="nav-count mono">{enabledSearchEngineCount}</span>
      </button>
      <button class="nav-item" class:active={activeView === 'vpn'} onclick={() => onSelectView('vpn')}>
        <span class="nav-label">
          {#if telemetry.shield_status === 'locked_verified'}
            <ShieldCheck size={15} strokeWidth={1.9} />
          {:else if telemetry.shield_status === 'halted_blocked' || telemetry.shield_status === 'rebinding_or_warning'}
            <ShieldAlert size={15} strokeWidth={1.9} />
          {:else}
            <Shield size={15} strokeWidth={1.9} />
          {/if}
          <span>VPN Sentinel</span>
        </span>
        {#if telemetry.shield_status === 'locked_verified'}
          <span class="pill pill-green">Locked</span>
        {:else if telemetry.shield_status === 'halted_blocked'}
          <span class="pill pill-red">Halted</span>
        {:else if telemetry.shield_status === 'rebinding_or_warning'}
          <span class="pill pill-amber">DNS</span>
        {:else}
          <span class="nav-count">Off</span>
        {/if}
      </button>
      <button class="nav-item" class:active={activeView === 'settings'} onclick={() => onSelectView('settings')}>
        <span class="nav-label">
          <SlidersHorizontal size={15} strokeWidth={1.9} />
          <span>Preferences</span>
        </span>
        <span class="kbd mono">⌘,</span>
      </button>
    </div>
  </nav>

  <div class="sidebar-telemetry" data-tour="sidebar-telemetry">
    <div class="telem-block">
      <div class="telem-row">
        <span class="telem-label">
          <ArrowDown size={12} strokeWidth={2.2} />
          <span>Download</span>
        </span>
        <span class="telem-val down mono">{formatSpeed(telemetry.global_download_bps)}</span>
      </div>
      <svg class="sparkline" viewBox="0 0 180 28" preserveAspectRatio="none" aria-hidden="true">
        <defs>
          <linearGradient id="downGrad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stop-color="var(--accent-cyan)" stop-opacity="0.24" />
            <stop offset="100%" stop-color="var(--accent-cyan)" stop-opacity="0.0" />
          </linearGradient>
        </defs>
        <path d={sparklineAreaPath(telemetry.down_sparkline, 180, 28)} fill="url(#downGrad)" />
        <path d={sparklinePath(telemetry.down_sparkline, 180, 28)} fill="none" stroke="var(--accent-cyan)" stroke-width="1.6" stroke-linecap="round" />
      </svg>
    </div>

    <div class="telem-block">
      <div class="telem-row">
        <span class="telem-label">
          <ArrowUp size={12} strokeWidth={2.2} />
          <span>Upload</span>
        </span>
        <span class="telem-val up mono">{formatSpeed(telemetry.global_upload_bps)}</span>
      </div>
      <svg class="sparkline" viewBox="0 0 180 24" preserveAspectRatio="none" aria-hidden="true">
        <defs>
          <linearGradient id="upGrad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stop-color="var(--accent-emerald)" stop-opacity="0.22" />
            <stop offset="100%" stop-color="var(--accent-emerald)" stop-opacity="0.0" />
          </linearGradient>
        </defs>
        <path d={sparklineAreaPath(telemetry.up_sparkline, 180, 24)} fill="url(#upGrad)" />
        <path d={sparklinePath(telemetry.up_sparkline, 180, 24)} fill="none" stroke="var(--accent-emerald)" stroke-width="1.5" stroke-linecap="round" />
      </svg>
    </div>

    <div class="guard-footer">
      <div class="guard-line">
        <span class="guard-key"><Moon size={11} /> Sleep</span>
        <span class="mono">{telemetry.power_disk.assertion_active ? 'Awake Lock' : 'Idle OK'}</span>
      </div>
      <div class="guard-line">
        <span class="guard-key"><HardDrive size={11} /> Free SSD</span>
        <span class="mono" class:warn-text={telemetry.power_disk.low_disk_paused}>
          {formatBytes(telemetry.power_disk.disk_free_bytes)} ({telemetry.power_disk.disk_free_percent}%)
        </span>
      </div>
      <div class="guard-line">
        <span class="guard-key"><Zap size={11} /> Power</span>
        <span class="mono">
          {telemetry.power_disk.on_ac_power ? 'AC' : `${telemetry.power_disk.battery_percent ?? '—'}%`} · {telemetry.power_disk.thermal_level}
        </span>
      </div>
    </div>
  </div>
</aside>

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    background: var(--bg-sidebar);
    backdrop-filter: blur(24px);
    -webkit-backdrop-filter: blur(24px);
    border-right: 1px solid var(--border-subtle);
    padding: 0 10px 10px;
    height: 100vh;
    overflow: hidden;
  }

  .titlebar-spacer {
    padding: 38px 8px 12px;
  }

  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .brand-glyph {
    display: block;
    width: 28px;
    height: 28px;
    border-radius: 7px;
    object-fit: contain;
    flex-shrink: 0;
  }

  .brand-name {
    font-weight: 700;
    font-size: 13.5px;
    letter-spacing: -0.015em;
    color: var(--text-primary);
    line-height: 1.2;
  }

  .brand-sub {
    font-size: 11px;
    color: var(--text-muted);
    font-weight: 500;
  }

  .nav-sections {
    display: flex;
    flex-direction: column;
    gap: 14px;
    margin-top: 4px;
    overflow-y: auto;
  }

  .nav-group {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .nav-heading {
    font-size: 10.5px;
    font-weight: 650;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--text-muted);
    padding: 2px 9px 4px;
  }

  .nav-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 31px;
    padding: 0 9px;
    border-radius: 7px;
    font-size: 12.5px;
    font-weight: 520;
    color: var(--text-secondary);
    transition: background 110ms ease, color 110ms ease;
  }

  .nav-item:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .nav-item.active {
    background: var(--bg-selected);
    color: var(--accent-cyan);
    font-weight: 620;
  }

  .nav-label {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .nav-count {
    font-size: 11px;
    color: var(--text-muted);
    font-weight: 550;
  }

  .nav-item.active .nav-count {
    color: var(--accent-cyan);
  }

  .kbd {
    font-size: 10.5px;
    color: var(--text-muted);
    padding: 1px 5px;
    border-radius: 4px;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
  }

  .sidebar-telemetry {
    margin-top: auto;
    padding: 10px 11px;
    border-radius: var(--radius-md);
    background: var(--bg-panel);
    border: 1px solid var(--border-subtle);
    box-shadow: var(--shadow-sm);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .telem-block {
    display: flex;
    flex-direction: column;
  }

  .telem-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 11.5px;
  }

  .telem-label {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: var(--text-secondary);
    font-weight: 520;
  }

  .telem-val.down {
    color: var(--accent-cyan);
    font-weight: 650;
  }

  .telem-val.up {
    color: var(--accent-emerald);
    font-weight: 650;
  }

  .sparkline {
    width: 100%;
    height: 24px;
    margin-top: 3px;
  }

  .guard-footer {
    padding-top: 8px;
    border-top: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 10.5px;
    color: var(--text-secondary);
  }

  .guard-line {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .guard-key {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    color: var(--text-muted);
  }

  .warn-text {
    color: var(--accent-crimson);
    font-weight: 700;
  }
</style>
