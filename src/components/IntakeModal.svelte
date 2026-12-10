<script lang="ts">
  import { X, FileUp, Play, ArrowDownToLine, ShieldAlert } from 'lucide-svelte';
  import type { IntakePreview } from '../lib/types';
  import { formatBytes } from '../lib/format';

  interface Props {
    intakeInput: string;
    intakeTorrentB64: string | null;
    intakeTorrentFilename: string | null;
    intakeSavePath: string;
    intakeWatchAndPurge: boolean;
    intakeSequential: boolean;
    intakeLoading: boolean;
    intakePreview: IntakePreview | null;
    intakeSelectedFiles: number[];
    onClose: () => void;
    onPreview: () => void;
    onFileSelected: (file: File) => void;
    onSubmit: (streamImmediately: boolean) => void;
  }

  let {
    intakeInput = $bindable(),
    intakeTorrentB64,
    intakeTorrentFilename,
    intakeSavePath = $bindable(),
    intakeWatchAndPurge = $bindable(),
    intakeSequential = $bindable(),
    intakeLoading,
    intakePreview,
    intakeSelectedFiles = $bindable(),
    onClose,
    onPreview,
    onFileSelected,
    onSubmit,
  }: Props = $props();
</script>

<div class="modal-backdrop" role="presentation" onclick={onClose}>
  <div class="modal-card" role="dialog" aria-label="Add Torrent or Magnet" tabindex="-1" onclick={(e) => e.stopPropagation()} onkeydown={() => {}}>
    <div class="modal-header">
      <h3>Add Torrent or Magnet</h3>
      <button class="btn btn-icon btn-ghost" onclick={onClose} aria-label="Close">
        <X size={15} />
      </button>
    </div>

    <div class="modal-body">
      {#if intakeTorrentFilename}
        <div class="pill pill-cyan" style="margin-bottom: 10px;">Loaded: {intakeTorrentFilename}</div>
      {:else}
        <label class="field-label">
          <span>Magnet URI or .torrent URL</span>
          <div class="search-bar-row">
            <input
              class="input-field mono"
              placeholder="magnet:?xt=urn:btih:…"
              bind:value={intakeInput}
            />
            <button class="btn" onclick={onPreview} disabled={intakeLoading}>
              {intakeLoading ? 'Inspecting…' : 'Inspect'}
            </button>
          </div>
        </label>
      {/if}

      <div class="file-picker-bar">
        <label class="btn">
          <FileUp size={13} />
          <span>Choose .torrent…</span>
          <input
            type="file"
            accept=".torrent"
            style="display: none;"
            onchange={(e) => {
              const f = (e.currentTarget as HTMLInputElement).files?.[0];
              if (f) onFileSelected(f);
            }}
          />
        </label>
        <input class="input-field mono" placeholder="Destination folder" bind:value={intakeSavePath} />
      </div>

      <div class="checks-row">
        <label class="toggle-inline">
          <input type="checkbox" bind:checked={intakeWatchAndPurge} />
          <span><strong>Watch &amp; Purge</strong> (auto-delete cache when player closes)</span>
        </label>
        <label class="toggle-inline">
          <input type="checkbox" bind:checked={intakeSequential} />
          <span>Sequential Download</span>
        </label>
      </div>

      {#if intakePreview}
        <div class="preview-panel">
          <div class="preview-meta">
            <strong>{intakePreview.name}</strong>
            <span class="mono">{formatBytes(intakePreview.total_bytes)} · Free SSD: {formatBytes(intakePreview.destination_free_bytes)}</span>
          </div>

          {#if intakePreview.malware_report.banner_title}
            <div
              class="alert-strip"
              class:alert-red={intakePreview.malware_report.severity === 'high_risk'}
              class:alert-amber={intakePreview.malware_report.severity === 'caution'}
              style="border-radius: 6px; margin: 8px 0;"
            >
              <ShieldAlert size={14} />
              <span>
                <strong>{intakePreview.malware_report.banner_title}:</strong>
                {intakePreview.malware_report.banner_detail}
              </span>
            </div>
          {/if}

          <div class="preview-files">
            {#each intakePreview.malware_report.files as f}
              <label class="file-row">
                <input
                  type="checkbox"
                  checked={intakeSelectedFiles.includes(f.index)}
                  onchange={(e) => {
                    const on = (e.currentTarget as HTMLInputElement).checked;
                    if (on) intakeSelectedFiles = [...intakeSelectedFiles, f.index];
                    else intakeSelectedFiles = intakeSelectedFiles.filter((x) => x !== f.index);
                  }}
                />
                <span class="file-path">{f.path}</span>
                {#if f.warning_reason}
                  <span class="pill pill-red" title={f.warning_reason}>Blocked Payload</span>
                {/if}
                <span class="mono muted-val">{formatBytes(f.size_bytes)}</span>
              </label>
            {/each}
          </div>
        </div>
      {/if}
    </div>

    <div class="modal-footer">
      <button class="btn" onclick={onClose}>Cancel</button>
      <button
        class="btn btn-emerald"
        disabled={intakeLoading || (!intakeTorrentB64 && !intakeInput.trim())}
        onclick={() => onSubmit(true)}
      >
        <Play size={12} strokeWidth={2.3} />
        <span>Stream in IINA / VLC</span>
      </button>
      <button
        class="btn btn-primary"
        disabled={intakeLoading || (!intakeTorrentB64 && !intakeInput.trim())}
        onclick={() => onSubmit(false)}
      >
        <ArrowDownToLine size={13} strokeWidth={2.1} />
        <span>Start Download</span>
      </button>
    </div>
  </div>
</div>

<style>
  .modal-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 13px 16px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .modal-header h3 {
    font-size: 14.5px;
    font-weight: 660;
  }

  .modal-body {
    padding: 16px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .field-label {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 12px;
    color: var(--text-secondary);
  }

  .search-bar-row,
  .file-picker-bar {
    display: flex;
    gap: 8px;
    align-items: center;
  }

  .checks-row {
    display: flex;
    flex-wrap: wrap;
    gap: 16px;
    padding-top: 2px;
  }

  .preview-panel {
    margin-top: 4px;
    padding: 10px;
    border-radius: var(--radius-md);
    background: var(--bg-panel-elevated);
    border: 1px solid var(--border-subtle);
  }

  .preview-meta {
    display: flex;
    justify-content: space-between;
    gap: 12px;
    font-size: 12px;
    margin-bottom: 8px;
  }

  .preview-files {
    max-height: 210px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .file-row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 8px;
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

  .muted-val {
    color: var(--text-secondary);
    font-size: 11px;
  }

  .modal-footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding: 12px 16px;
    border-top: 1px solid var(--border-subtle);
    background: var(--bg-panel-elevated);
  }
</style>
