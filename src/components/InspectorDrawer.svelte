<script lang="ts">
  import { Play, ShieldCheck, ShieldAlert } from 'lucide-svelte';
  import type { TorrentInspectorDetail, TorrentSummary } from '../lib/types';
  import { formatBytes } from '../lib/format';

  export type InspectorTab = 'files' | 'peers' | 'trackers' | 'pieces' | 'shield';

  interface Props {
    torrent: TorrentSummary;
    inspectorData: TorrentInspectorDetail | null;
    inspectorTab: InspectorTab;
    onSelectTab: (tab: InspectorTab) => void;
    onSetSequential: (hash: string, sequential: boolean) => void;
    onUpdateSelectedFiles: (hash: string, files: number[]) => void;
    onStreamFile: (hash: string, fileIndex: number) => void;
  }

  let {
    torrent,
    inspectorData,
    inspectorTab,
    onSelectTab,
    onSetSequential,
    onUpdateSelectedFiles,
    onStreamFile,
  }: Props = $props();
</script>

<aside class="inspector-drawer" aria-label="Torrent Inspector">
  <div class="inspector-header">
    <div class="inspector-meta">
      <div class="inspector-title" title={torrent.name}>{torrent.name}</div>
      <div class="inspector-hash mono">
        BTIH {torrent.info_hash} · {torrent.output_folder}
      </div>
    </div>

    <div class="inspector-tabs" role="tablist">
      <button role="tab" aria-selected={inspectorTab === 'files'} class:active={inspectorTab === 'files'} onclick={() => onSelectTab('files')}>Files</button>
      <button role="tab" aria-selected={inspectorTab === 'peers'} class:active={inspectorTab === 'peers'} onclick={() => onSelectTab('peers')}>Peers</button>
      <button role="tab" aria-selected={inspectorTab === 'pieces'} class:active={inspectorTab === 'pieces'} onclick={() => onSelectTab('pieces')}>Pieces</button>
      <button role="tab" aria-selected={inspectorTab === 'trackers'} class:active={inspectorTab === 'trackers'} onclick={() => onSelectTab('trackers')}>Trackers</button>
      <button role="tab" aria-selected={inspectorTab === 'shield'} class:active={inspectorTab === 'shield'} onclick={() => onSelectTab('shield')}>Malware Shield</button>
    </div>
  </div>

  <div class="inspector-body">
    {#if !inspectorData}
      <div class="muted-note">Loading torrent metadata…</div>
    {:else if inspectorTab === 'files'}
      <div class="inspector-toolbar">
        <label class="toggle-inline">
          <input
            type="checkbox"
            checked={inspectorData.is_sequential}
            onchange={(e) =>
              onSetSequential(inspectorData!.info_hash, (e.currentTarget as HTMLInputElement).checked)}
          />
          <span>On-Demand Sequential + MP4 Tail Pre-Fetch</span>
        </label>
      </div>
      <div class="file-table">
        {#each inspectorData.files as f}
          <div class="file-row">
            <input
              type="checkbox"
              checked={f.selected}
              onchange={(e) => {
                const checked = (e.currentTarget as HTMLInputElement).checked;
                const next = inspectorData!.files
                  .filter((x) => (x.index === f.index ? checked : x.selected))
                  .map((x) => x.index);
                onUpdateSelectedFiles(inspectorData!.info_hash, next);
              }}
            />
            <span class="file-path" title={f.path}>{f.path}</span>
            <span class="mono muted-val">{formatBytes(f.downloaded_bytes)} / {formatBytes(f.length)}</span>
            {#if f.is_streamable_media}
              <button class="btn btn-emerald btn-sm" onclick={() => onStreamFile(inspectorData!.info_hash, f.index)}>
                <Play size={11} strokeWidth={2.3} />
                <span>IINA / VLC</span>
              </button>
            {/if}
          </div>
        {/each}
      </div>
    {:else if inspectorTab === 'peers'}
      {#if inspectorData.peers.length === 0}
        <div class="muted-note">No active peer connections right now.</div>
      {:else}
        <div class="file-table">
          {#each inspectorData.peers as p}
            <div class="file-row mono">
              <span class="peer-addr">{p.addr}</span>
              <span class="pill pill-cyan">{p.state}</span>
              <span class="muted-val">Fetched {formatBytes(p.downloaded_bytes)}</span>
              <span class="muted-val">Errors {p.errors}</span>
            </div>
          {/each}
        </div>
      {/if}
    {:else if inspectorTab === 'pieces'}
      <div class="pieces-summary">
        <span>Total Pieces: <strong class="mono">{inspectorData.piece_count}</strong></span>
        <span>Strategy: <strong>{inspectorData.is_sequential ? 'Sequential + Tail (moov) Window' : 'Swarm Rarest-First (BEP-3)'}</strong></span>
      </div>
      <div class="piece-grid">
        {#each inspectorData.piece_have_bitmap as pct}
          <div
            class="piece-cell"
            style="opacity: {0.14 + (pct / 100) * 0.86}; background: {pct > 0 ? 'var(--accent-cyan)' : 'var(--border-strong)'};"
            title="{pct}% complete"
          ></div>
        {/each}
      </div>
    {:else if inspectorTab === 'trackers'}
      {#if inspectorData.is_private}
        <div class="pill pill-amber" style="margin-bottom: 8px;">
          BEP-27 Strict Private Mode: DHT, PEX, and LSD disabled.
        </div>
      {/if}
      <div class="file-table">
        {#each inspectorData.trackers as tr}
          <div class="file-row mono">{tr}</div>
        {:else}
          <div class="muted-note">Trackerless (DHT / PEX magnet swarm)</div>
        {/each}
      </div>
    {:else if inspectorTab === 'shield'}
      <div class="shield-box">
        <div class="shield-row">
          {#if inspectorData.malware_report.severity === 'clean'}
            <ShieldCheck size={16} class="shield-ok" />
          {:else}
            <ShieldAlert size={16} class="shield-warn" />
          {/if}
          <span><strong>Pre-Flight Verdict:</strong></span>
          <span
            class="pill"
            class:pill-green={inspectorData.malware_report.severity === 'clean'}
            class:pill-red={inspectorData.malware_report.severity === 'high_risk'}
            class:pill-amber={inspectorData.malware_report.severity === 'caution'}
          >
            {inspectorData.malware_report.severity.toUpperCase()}
          </span>
        </div>
        <div class="shield-detail">
          <strong>macOS Quarantine:</strong> Completed files are stamped with
          <code class="mono">com.apple.quarantine</code> (<code class="mono">0081;…;Slipstream</code>) for Gatekeeper &amp; XProtect verification.
        </div>
        {#if inspectorData.malware_report.banner_detail}
          <p class="shield-detail">{inspectorData.malware_report.banner_detail}</p>
        {/if}
      </div>
    {/if}
  </div>
</aside>

<style>
  .inspector-drawer {
    height: 248px;
    border-top: 1px solid var(--border-strong);
    background: var(--bg-panel-elevated);
    display: flex;
    flex-direction: column;
  }

  .inspector-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 14px;
    border-bottom: 1px solid var(--border-subtle);
    gap: 14px;
  }

  .inspector-meta {
    min-width: 0;
  }

  .inspector-title {
    font-weight: 640;
    font-size: 12.5px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .inspector-hash {
    font-size: 10.5px;
    color: var(--text-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .inspector-tabs {
    display: inline-flex;
    padding: 2px;
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    gap: 2px;
    flex-shrink: 0;
  }

  .inspector-tabs button {
    padding: 4px 10px;
    border-radius: 4px;
    font-size: 11.5px;
    font-weight: 540;
    color: var(--text-secondary);
    transition: background 110ms ease, color 110ms ease;
  }

  .inspector-tabs button:hover {
    color: var(--text-primary);
  }

  .inspector-tabs button.active {
    background: var(--bg-panel);
    color: var(--accent-cyan);
    font-weight: 620;
    box-shadow: var(--shadow-sm);
  }

  .inspector-body {
    flex: 1;
    overflow-y: auto;
    padding: 10px 14px;
  }

  .inspector-toolbar {
    margin-bottom: 8px;
  }

  .file-table {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .file-row {
    display: flex;
    align-items: center;
    gap: 9px;
    padding: 6px 9px;
    border-radius: var(--radius-sm);
    background: var(--bg-panel);
    border: 1px solid var(--border-subtle);
    font-size: 12px;
  }

  .file-path {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .peer-addr {
    flex: 1;
  }

  .muted-val {
    color: var(--text-secondary);
    font-size: 11.5px;
  }

  .muted-note {
    font-size: 12.5px;
    color: var(--text-secondary);
  }

  .pieces-summary {
    display: flex;
    gap: 18px;
    font-size: 12px;
    color: var(--text-secondary);
    margin-bottom: 8px;
  }

  .piece-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(9px, 1fr));
    gap: 2px;
  }

  .piece-cell {
    height: 11px;
    border-radius: 2px;
  }

  .shield-box {
    padding: 12px;
    border-radius: var(--radius-md);
    background: var(--bg-panel);
    border: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 8px;
    font-size: 12.5px;
  }

  .shield-row {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .shield-detail {
    color: var(--text-secondary);
    line-height: 1.45;
  }

  :global(.shield-ok) {
    color: var(--accent-emerald);
  }

  :global(.shield-warn) {
    color: var(--accent-amber);
  }
</style>
