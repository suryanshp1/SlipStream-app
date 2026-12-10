<script lang="ts">
  import {
    Play,
    Pause,
    FolderOpen,
    Trash2,
    Search,
    Plus,
    Shield,
    ArrowDownToLine,
    HelpCircle,
  } from 'lucide-svelte';
  import type { TorrentSummary } from '../lib/types';
  import { formatBytes, formatEta, formatSpeed } from '../lib/format';

  interface Props {
    torrents: TorrentSummary[];
    totalTorrents: number;
    viewportStart?: number;
    isFiltered?: boolean;
    filterText: string;
    selectedHash: string | null;
    onViewportChange?: (start: number, end: number) => void;
    onSelect: (hash: string) => void;
    onStream: (hash: string, fileIndex?: number, watchAndPurge?: boolean) => void;
    onTogglePause: (torrent: TorrentSummary) => void;
    onRevealInFinder: (path: string) => void;
    onRemove: (hash: string, deleteFiles: boolean) => void;
    onClearFilter: () => void;
    onOpenSearch: () => void;
    onOpenIntake: () => void;
    onOpenVpn: () => void;
    onStartTour: () => void;
  }

  let {
    torrents,
    totalTorrents,
    viewportStart = 0,
    isFiltered = false,
    filterText,
    selectedHash,
    onViewportChange,
    onSelect,
    onStream,
    onTogglePause,
    onRevealInFinder,
    onRemove,
    onClearFilter,
    onOpenSearch,
    onOpenIntake,
    onOpenVpn,
    onStartTour,
  }: Props = $props();

  const ROW_HEIGHT = 58;
  let tableScrollTop = $state(0);
  let tableViewportHeight = $state(600);

  let virtualSlice = $derived.by(() => {
    if (!isFiltered && totalTorrents > 0) {
      const startIdx = Math.max(0, Math.floor(tableScrollTop / ROW_HEIGHT) - 6);
      const visibleCount = Math.ceil(tableViewportHeight / ROW_HEIGHT) + 14;
      const endIdx = Math.min(totalTorrents, startIdx + visibleCount);
      // Backend already sliced [viewportStart..]; clamp local window cleanly against it
      const localStart = Math.max(0, startIdx - viewportStart);
      const localEnd = Math.max(localStart, Math.min(torrents.length, endIdx - viewportStart));
      const actualStart = viewportStart + localStart;
      return {
        startIdx,
        endIdx,
        totalHeight: totalTorrents * ROW_HEIGHT,
        offsetY: actualStart * ROW_HEIGHT,
        rows: torrents.slice(localStart, localEnd),
      };
    }

    const total = torrents.length;
    const startIdx = Math.max(0, Math.floor(tableScrollTop / ROW_HEIGHT) - 6);
    const visibleCount = Math.ceil(tableViewportHeight / ROW_HEIGHT) + 14;
    const endIdx = Math.min(total, startIdx + visibleCount);
    return {
      startIdx,
      endIdx,
      totalHeight: total * ROW_HEIGHT,
      offsetY: startIdx * ROW_HEIGHT,
      rows: torrents.slice(startIdx, endIdx),
    };
  });

  $effect(() => {
    if (!isFiltered && onViewportChange) {
      const startIdx = Math.max(0, Math.floor(tableScrollTop / ROW_HEIGHT) - 6);
      const visibleCount = Math.ceil(tableViewportHeight / ROW_HEIGHT) + 14;
      onViewportChange(startIdx, startIdx + visibleCount);
    }
  });
</script>

<section
  class="transfer-list-pane"
  bind:clientHeight={tableViewportHeight}
  onscroll={(e) => {
    tableScrollTop = (e.currentTarget as HTMLElement).scrollTop;
  }}
>
  {#if torrents.length === 0 && totalTorrents > 0 && filterText.trim()}
    <div class="empty-hero">
      <div class="empty-icon-well">
        <Search size={22} strokeWidth={1.8} />
      </div>
      <h2>No matching transfers</h2>
      <p>No items in this view match <code class="mono">"{filterText}"</code>.</p>
      <div class="empty-actions">
        <button class="btn btn-primary" onclick={onClearFilter}>Clear Filter</button>
      </div>
    </div>
  {:else if torrents.length === 0}
    <div class="empty-hero">
      <div class="empty-icon-well">
        <ArrowDownToLine size={22} strokeWidth={1.8} />
      </div>
      <h2>No active transfers</h2>
      <p>
        Drop a <code class="mono">.torrent</code> file anywhere, paste a <code class="mono">magnet:</code> link,
        or stream MKV/MP4 directly to IINA or VLC with HTTP 206 byte-range seeking.
      </p>
      <div class="empty-actions">
        <button class="btn btn-primary" onclick={onOpenSearch}>
          <Search size={14} strokeWidth={2} />
          <span>Search Torrents</span>
        </button>
        <button class="btn" onclick={onOpenIntake}>
          <Plus size={14} strokeWidth={2} />
          <span>Add Magnet</span>
        </button>
        <button class="btn" onclick={onOpenVpn}>
          <Shield size={14} strokeWidth={1.9} />
          <span>VPN Sentinel</span>
        </button>
        <button class="btn btn-ghost" onclick={onStartTour}>
          <HelpCircle size={14} strokeWidth={1.9} />
          <span>Guided Tour</span>
        </button>
      </div>
    </div>
  {:else}
    <div class="virtual-spacer" style="height: {virtualSlice.totalHeight}px;">
      <div class="virtual-window" style="transform: translateY({virtualSlice.offsetY}px);">
        {#each virtualSlice.rows as t (t.info_hash)}
          <div
            class="torrent-row"
            class:selected={selectedHash === t.info_hash}
            role="row"
            tabindex="0"
            onclick={() => onSelect(t.info_hash)}
            ondblclick={() => onStream(t.info_hash, undefined, t.watch_and_purge)}
            onkeydown={(e) => {
              if (e.key === 'Enter') onSelect(t.info_hash);
            }}
          >
            <div
              class="status-stripe"
              class:is-downloading={t.state === 'downloading' || t.state === 'checking'}
              class:is-seeding={t.state === 'seeding'}
              class:is-completed={t.state === 'paused' && t.finished}
              class:is-error={t.state === 'error'}
            ></div>

            <div class="row-main">
              <div class="row-title-line">
                <span class="row-title" title={t.name}>{t.name}</span>
                {#if t.is_private}
                  <span class="pill pill-amber" title="Strict BEP-27 Private Torrent (DHT/PEX/LSD Disabled)">Private</span>
                {/if}
                {#if t.is_sequential}
                  <span class="pill pill-cyan">Sequential</span>
                {/if}
                {#if t.watch_and_purge}
                  <span class="pill pill-green">Watch & Purge</span>
                {/if}
              </div>

              <div class="progress-track">
                <div
                  class="progress-fill"
                  class:seeding={t.state === 'seeding'}
                  class:completed={t.state === 'paused' && t.finished}
                  class:paused={t.state === 'paused' && !t.finished}
                  class:error={t.state === 'error'}
                  style="width: {Math.min(100, t.progress_pct)}%;"
                ></div>
              </div>

              <div class="row-sub mono">
                <span class="state-chip">{t.state === 'paused' && t.finished ? 'COMPLETED' : t.state.toUpperCase()}</span>
                <span>{t.progress_pct.toFixed(1)}% · {formatBytes(t.progress_bytes)} / {formatBytes(t.total_bytes)}</span>
                <span class="speed-down">↓ {formatSpeed(t.download_speed_bps)}</span>
                <span class="speed-up">↑ {formatSpeed(t.upload_speed_bps)}</span>
                <span>{t.peers_live}/{t.peers_seen} peers</span>
                <span>{t.ratio.toFixed(2)} ratio</span>
                <span>ETA {formatEta(t.eta_secs)}</span>
              </div>
            </div>

            <div class="row-actions">
              <button
                class="btn btn-emerald btn-sm"
                title="Stream via HTTP 206 in IINA / VLC"
                onclick={(e) => {
                  e.stopPropagation();
                  onStream(t.info_hash, undefined, t.watch_and_purge);
                }}
              >
                <Play size={12} strokeWidth={2.3} />
                <span>Stream</span>
              </button>
              <button
                class="btn btn-icon btn-ghost"
                title={t.state === 'paused' ? 'Resume transfer' : 'Pause transfer'}
                onclick={(e) => {
                  e.stopPropagation();
                  onTogglePause(t);
                }}
              >
                {#if t.state === 'paused'}
                  <Play size={14} strokeWidth={2} />
                {:else}
                  <Pause size={14} strokeWidth={2} />
                {/if}
              </button>
              <button
                class="btn btn-icon btn-ghost"
                title="Reveal in Finder"
                onclick={(e) => {
                  e.stopPropagation();
                  onRevealInFinder(t.output_folder);
                }}
              >
                <FolderOpen size={14} strokeWidth={1.9} />
              </button>
              <button
                class="btn btn-icon btn-ghost danger-hover"
                title="Remove Torrent (Shift+Click to also delete files)"
                onclick={(e) => {
                  e.stopPropagation();
                  onRemove(t.info_hash, e.shiftKey);
                }}
              >
                <Trash2 size={14} strokeWidth={1.9} />
              </button>
            </div>
          </div>
        {/each}
      </div>
    </div>
  {/if}
</section>

<style>
  .transfer-list-pane {
    flex: 1;
    overflow-y: auto;
    position: relative;
  }

  .virtual-spacer {
    position: relative;
    width: 100%;
  }

  .virtual-window {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
  }

  .torrent-row {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 58px;
    padding: 7px 14px 7px 16px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-panel);
    gap: 14px;
    transition: background 100ms ease;
  }

  .torrent-row:hover {
    background: var(--bg-hover);
  }

  .torrent-row.selected {
    background: var(--bg-selected);
  }

  .status-stripe {
    position: absolute;
    left: 0;
    top: 8px;
    bottom: 8px;
    width: 3px;
    border-radius: 0 2px 2px 0;
    background: var(--text-muted);
    opacity: 0.35;
  }

  .status-stripe.is-downloading {
    background: var(--accent-cyan);
    opacity: 1;
  }

  .status-stripe.is-seeding {
    background: var(--accent-emerald);
    opacity: 1;
  }

  .status-stripe.is-completed {
    background: var(--accent-emerald);
    opacity: 0.55;
  }

  .status-stripe.is-error {
    background: var(--accent-crimson);
    opacity: 1;
  }

  .row-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .row-title-line {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
  }

  .row-title {
    font-weight: 600;
    font-size: 13px;
    color: var(--text-primary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .progress-track {
    width: 100%;
    height: 3px;
    border-radius: 2px;
    background: var(--border-subtle);
    overflow: hidden;
  }

  .progress-fill {
    height: 100%;
    background: var(--accent-cyan);
    transition: width 220ms linear;
  }
  .progress-fill.seeding {
    background: var(--accent-emerald);
  }
  .progress-fill.completed {
    background: var(--accent-emerald);
    opacity: 0.72;
  }
  .progress-fill.paused {
    background: var(--text-muted);
  }
  .progress-fill.error {
    background: var(--accent-crimson);
  }

  .row-sub {
    display: flex;
    align-items: center;
    gap: 12px;
    font-size: 11px;
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
  }

  .state-chip {
    font-weight: 700;
    font-size: 10.5px;
    letter-spacing: 0.03em;
    color: var(--text-primary);
  }

  .speed-down {
    color: var(--accent-cyan);
  }

  .speed-up {
    color: var(--accent-emerald);
  }

  .row-actions {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }

  :global(.danger-hover:hover) {
    color: var(--accent-crimson) !important;
    background: var(--accent-crimson-soft) !important;
  }

  .empty-hero {
    max-width: 480px;
    margin: 92px auto;
    text-align: center;
    padding: 24px;
    display: flex;
    flex-direction: column;
    align-items: center;
  }

  .empty-icon-well {
    width: 48px;
    height: 48px;
    border-radius: 12px;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--accent-cyan-soft);
    color: var(--accent-cyan);
    margin-bottom: 14px;
  }

  .empty-hero h2 {
    font-size: 17px;
    font-weight: 660;
    letter-spacing: -0.015em;
    margin-bottom: 8px;
    color: var(--text-primary);
  }

  .empty-hero p {
    font-size: 13px;
    color: var(--text-secondary);
    line-height: 1.55;
    margin-bottom: 18px;
  }

  .empty-actions {
    display: flex;
    gap: 8px;
    justify-content: center;
    flex-wrap: wrap;
  }
</style>
