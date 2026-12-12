<script lang="ts">
  import { invoke } from '@tauri-apps/api/core';
  import { Activity, Check, Copy, FileUp, HelpCircle, Plus, Save, Terminal, Trash2 } from 'lucide-svelte';
  import type {
    AppSettings,
    CardigannSummary,
    NetworkTransparencyReport,
    TelemetrySnapshot,
    TorznabIndexerConfig,
  } from '../lib/types';
  import { extractCardigannMeta } from '../lib/format';

  interface Props {
    settings: AppSettings;
    telemetry: TelemetrySnapshot;
    transparency: NetworkTransparencyReport | null;
    onSave: () => void;
    onStartTour: () => void;
    onNotify?: (msg: string) => void;
  }

  let {
    settings = $bindable(),
    telemetry,
    transparency,
    onSave,
    onStartTour,
    onNotify,
  }: Props = $props();

  let newIndexerName = $state('');
  let newIndexerUrl = $state('');
  let newIndexerKey = $state('');
  let testingIndexerId = $state<string | null>(null);
  let indexerTestFeedback = $state<Record<string, { ok: boolean; text: string }>>({});
  let newCardigannYaml = $state('');
  let cardigannError = $state<string | null>(null);
  let cardigannFileInputEl: HTMLInputElement | null = $state(null);
  let newRssName = $state('');
  let newRssUrl = $state('');
  let newRssRegex = $state('');
  let mcpCommandMode = $state<'app' | 'brew'>('app');
  let mcpCopied = $state(false);

  const TORZNAB_PRESETS: { label: string; name: string; base_url: string }[] = [
    { label: 'Bitmagnet (Local DHT)', name: 'Bitmagnet DHT', base_url: 'http://127.0.0.1:3333/torznab' },
    { label: 'Prowlarr', name: 'Prowlarr', base_url: 'http://127.0.0.1:9696/1/api' },
    {
      label: 'Jackett',
      name: 'Jackett',
      base_url: 'http://127.0.0.1:9117/api/v2.0/indexers/all/results/torznab',
    },
  ];

  async function runTorznabTest(idx: TorznabIndexerConfig) {
    testingIndexerId = idx.id;
    try {
      const msg = await invoke<string>('test_torznab_indexer', { indexer: idx });
      indexerTestFeedback = { ...indexerTestFeedback, [idx.id]: { ok: true, text: msg } };
      onNotify?.(msg);
    } catch (e) {
      const text = String(e);
      indexerTestFeedback = { ...indexerTestFeedback, [idx.id]: { ok: false, text } };
      onNotify?.(`Indexer test failed: ${text}`);
    } finally {
      testingIndexerId = null;
    }
  }

  async function addValidatedCardigannYaml(rawYaml: string) {
    const trimmed = rawYaml.trim();
    if (!trimmed) return;
    cardigannError = null;
    try {
      const summary = await invoke<CardigannSummary>('validate_cardigann_yaml', { yaml: trimmed });
      settings.cardigann_yamls.push(trimmed);
      newCardigannYaml = '';
      onNotify?.(`Added Cardigann indexer: ${summary.name}`);
    } catch (e) {
      cardigannError = String(e);
    }
  }

  async function handleCardigannFilePick(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    const text = await file.text();
    await addValidatedCardigannYaml(text);
  }

  const MCP_CONFIG_SNIPPETS: Record<'app' | 'brew', string> = {
    app: `{
  "mcpServers": {
    "slipstream": {
      "command": "/Applications/Slipstream.app/Contents/MacOS/slipstream-cli",
      "args": ["mcp"]
    }
  }
}`,
    brew: `{
  "mcpServers": {
    "slipstream": {
      "command": "slipstream",
      "args": ["mcp"]
    }
  }
}`,
  };

  const MCP_TOOLS = [
    { name: 'vpn_status', role: 'Read-only VPN & DNS audit' },
    { name: 'search_torrents', role: 'VPN-bound multi-engine search' },
    { name: 'inspect_torrent', role: 'Pre-flight Malware Shield scan' },
    { name: 'download_torrent', role: 'Paused by default, shield-gated' },
    { name: 'list_transfers', role: 'Queue & progress inspection' },
    { name: 'control_transfer', role: 'Pause / resume transfers' },
  ];

  async function copyMcpConfig() {
    try {
      await navigator.clipboard.writeText(MCP_CONFIG_SNIPPETS[mcpCommandMode]);
      mcpCopied = true;
      setTimeout(() => {
        mcpCopied = false;
      }, 1600);
    } catch {
      // Ignore clipboard permission errors
    }
  }
</script>

<section class="page-pane">
  <div class="page-header">
    <div>
      <h2>Preferences</h2>
      <p class="muted-note">BitTorrent engine, macOS power &amp; thermal guards, *arr API, MCP AI agents, indexers, and RSS automation.</p>
    </div>
    <div class="header-actions">
      <button type="button" class="btn" onclick={onStartTour}>
        <HelpCircle size={13} strokeWidth={2} />
        <span>Replay Tour</span>
      </button>
      <button class="btn btn-primary" onclick={onSave}>
        <Save size={13} strokeWidth={2.1} />
        <span>Save Preferences</span>
      </button>
    </div>
  </div>

  <div class="card-grid">
    <!-- Transfers & Protocol -->
    <div class="settings-card">
      <h3>BitTorrent Engine &amp; Encryption</h3>
      <label class="field-label">
        <span>Default Download Folder</span>
        <input class="input-field mono" bind:value={settings.download_dir} />
      </label>
      <div class="two-col">
        <label class="field-label">
          <span>Listen Port (TCP + uTP)</span>
          <input class="input-field mono" type="number" bind:value={settings.listen_port} />
        </label>
        <label class="field-label">
          <span>MSE/PE RC4 Protocol Encryption</span>
          <select class="input-field" bind:value={settings.encryption_mode}>
            <option value="prefer">Prefer Encrypted (Default)</option>
            <option value="require">Require Encrypted Only</option>
            <option value="off">Off (Plaintext)</option>
          </select>
        </label>
      </div>
      <div class="two-col">
        <label class="field-label">
          <span>Download Limit (KiB/s, 0 = ∞)</span>
          <input class="input-field mono" type="number" bind:value={settings.download_limit_kbps} />
        </label>
        <label class="field-label">
          <span>Upload Limit (KiB/s, 0 = ∞)</span>
          <input class="input-field mono" type="number" bind:value={settings.upload_limit_kbps} />
        </label>
      </div>
      <label class="field-label">
        <span>SOCKS5 Proxy URL (e.g. socks5h://127.0.0.1:1080)</span>
        <input class="input-field mono" placeholder="None" bind:value={settings.socks5_proxy_url} />
      </label>
      <div class="switch-group">
        <label class="switch-row">
          <span>DHT (BEP-5)</span>
          <input type="checkbox" bind:checked={settings.enable_dht} />
        </label>
        <label class="switch-row">
          <span>Local Peer Discovery (BEP-14)</span>
          <input type="checkbox" bind:checked={settings.enable_lsd} />
        </label>
        <label class="switch-row">
          <span>UPnP Port Forwarding</span>
          <input type="checkbox" bind:checked={settings.enable_upnp} />
        </label>
        <label class="switch-row">
          <span>IPv4 Only</span>
          <input type="checkbox" bind:checked={settings.ipv4_only} />
        </label>
        <label class="switch-row" title="Automatically pauses torrent and drops all peer/tracker connections as soon as download hits 100%">
          <span>Stop Seeding on Download Complete (Cut Connections)</span>
          <input type="checkbox" bind:checked={settings.stop_seeding_on_complete} />
        </label>
        {#if !settings.stop_seeding_on_complete}
          <label class="switch-row">
            <span>Stop Seeding at Share Ratio Limit</span>
            <input type="checkbox" bind:checked={settings.max_seed_ratio_enabled} />
          </label>
        {/if}
      </div>
      {#if !settings.stop_seeding_on_complete && settings.max_seed_ratio_enabled}
        <label class="field-label">
          <span>Max Share Ratio (e.g. 1.0 = 100% uploaded)</span>
          <input class="input-field mono" type="number" step="0.1" min="0" bind:value={settings.max_seed_ratio} />
        </label>
      {/if}
    </div>

    <!-- MacBook Power, Thermal & SSD Guard -->
    <div class="settings-card">
      <h3>Power, Thermal &amp; Disk Guard</h3>
      <div class="switch-group">
        <label class="switch-row">
          <span>Prevent macOS Idle Sleep (<code class="mono">IOPMAssertion</code>)</span>
          <input type="checkbox" bind:checked={settings.power_disk.prevent_idle_sleep} />
        </label>
        <label class="switch-row">
          <span>AC-Power Closed-Lid Assertion Mode</span>
          <input type="checkbox" bind:checked={settings.power_disk.closed_lid_ac_sleep_override} />
        </label>
        <label class="switch-row">
          <span>Release Sleep Lock on High Thermal Pressure</span>
          <input type="checkbox" bind:checked={settings.power_disk.pause_on_thermal_serious} />
        </label>
        <label class="switch-row">
          <span>Low-Disk Space Auto-Pause Guard</span>
          <input type="checkbox" bind:checked={settings.power_disk.low_disk_guard_enabled} />
        </label>
      </div>
      <div class="two-col">
        <label class="field-label">
          <span>Battery Auto-Release Floor (%)</span>
          <input class="input-field mono" type="number" min="5" max="90" bind:value={settings.power_disk.battery_floor_percent} />
        </label>
        <label class="field-label">
          <span>Low-Disk Free Floor (%)</span>
          <input class="input-field mono" type="number" min="1" max="25" bind:value={settings.power_disk.low_disk_min_percent} />
        </label>
      </div>
      <label class="field-label">
        <span>Preferred External Media Player</span>
        <select class="input-field" bind:value={settings.preferred_player}>
          <option value="iina">IINA (Apple VideoToolbox HDR)</option>
          <option value="vlc">VLC Media Player</option>
        </select>
      </label>
    </div>

    <!-- *arr Automation & Indexers -->
    <div class="settings-card">
      <h3>*arr Automation &amp; Search Indexers</h3>
      <label class="switch-row">
        <span>qBittorrent v2 API on <code class="mono">127.0.0.1:{telemetry.localhost_http_port}</code></span>
        <input type="checkbox" bind:checked={settings.qbit_api_enabled} />
      </label>
      <label class="field-label">
        <span>Watch Folder (auto-ingest .torrent / .magnet)</span>
        <input class="input-field mono" placeholder="/Users/…/Downloads/Watch" bind:value={settings.watch_folder} />
      </label>
      <label class="field-label">
        <span>Post-Download Shell Hook (<code class="mono">/bin/zsh -c</code>)</span>
        <input class="input-field mono" placeholder="Optional script" bind:value={settings.post_download_hook} />
      </label>

      <hr class="sep" />
      <h4>Public Search Providers</h4>
      <div class="providers-grid">
        {#each settings.builtin_providers ?? [] as prov}
          <label class="toggle-inline">
            <input type="checkbox" bind:checked={prov.enabled} />
            <span>{prov.name}</span>
          </label>
        {/each}
      </div>

      <hr class="sep" />
      <h4>Custom Torznab Endpoints (Prowlarr / Jackett / Bitmagnet)</h4>
      <div class="preset-row">
        <span class="preset-label mono">QUICK FILL</span>
        {#each TORZNAB_PRESETS as preset}
          <button
            type="button"
            class="btn btn-sm"
            onclick={() => {
              newIndexerName = preset.name;
              newIndexerUrl = preset.base_url;
            }}
          >
            {preset.label}
          </button>
        {/each}
      </div>
      {#each settings.torznab_indexers as idx, i}
        <div class="mini-item mono">
          <label class="toggle-inline" style="flex: 1; min-width: 0;">
            <input type="checkbox" bind:checked={idx.enabled} />
            <span class="mini-text">{idx.name} — {idx.base_url}</span>
          </label>
          <button
            type="button"
            class="btn btn-sm"
            disabled={testingIndexerId === idx.id}
            title="Verify Torznab ?t=caps connectivity over active VPN route"
            onclick={() => runTorznabTest(idx)}
          >
            <Activity size={12} />
            <span>{testingIndexerId === idx.id ? 'Testing…' : 'Test'}</span>
          </button>
          <button class="btn btn-icon btn-sm btn-danger" title="Remove" onclick={() => settings.torznab_indexers.splice(i, 1)}>
            <Trash2 size={12} />
          </button>
        </div>
        {#if indexerTestFeedback[idx.id]}
          <p class="test-status mono" class:ok={indexerTestFeedback[idx.id].ok} class:err={!indexerTestFeedback[idx.id].ok}>
            {indexerTestFeedback[idx.id].text}
          </p>
        {/if}
      {/each}
      <div class="two-col">
        <input class="input-field" placeholder="Name (e.g. Bitmagnet DHT)" bind:value={newIndexerName} />
        <input class="input-field mono" placeholder="http://127.0.0.1:3333/torznab" bind:value={newIndexerUrl} />
      </div>
      <div class="two-col">
        <input class="input-field mono" placeholder="Torznab API Key (optional for Bitmagnet)" bind:value={newIndexerKey} />
        <button
          class="btn"
          onclick={() => {
            if (!newIndexerName.trim() || !newIndexerUrl.trim()) return;
            settings.torznab_indexers.push({
              id: crypto.randomUUID(),
              name: newIndexerName.trim(),
              base_url: newIndexerUrl.trim(),
              api_key: newIndexerKey.trim(),
              enabled: true,
              proxy_url: null,
              categories: [],
            });
            newIndexerName = '';
            newIndexerUrl = '';
            newIndexerKey = '';
          }}
        >
          <Plus size={13} />
          <span>Add Torznab</span>
        </button>
      </div>

      <hr class="sep" />
      <h4>Cardigann v11/v12 YAML ({settings.cardigann_yamls.length} loaded)</h4>
      {#each settings.cardigann_yamls as yaml, i}
        {@const meta = extractCardigannMeta(yaml, i)}
        <div class="mini-item mono">
          <span class="mini-text">{meta.name} ({meta.id})</span>
          <button
            type="button"
            class="btn btn-icon btn-sm btn-danger"
            title="Remove Cardigann YAML"
            onclick={() => settings.cardigann_yamls.splice(i, 1)}
          >
            <Trash2 size={12} />
          </button>
        </div>
      {/each}
      <textarea class="input-field mono" rows="3" placeholder="Paste custom Cardigann YAML definition…" bind:value={newCardigannYaml}></textarea>
      {#if cardigannError}
        <p class="test-status err mono">{cardigannError}</p>
      {/if}
      <div class="btn-row">
        <button
          type="button"
          class="btn btn-sm"
          onclick={() => addValidatedCardigannYaml(newCardigannYaml)}
        >
          <Plus size={13} />
          <span>Validate &amp; Add YAML</span>
        </button>
        <input
          bind:this={cardigannFileInputEl}
          type="file"
          accept=".yml,.yaml,text/yaml"
          style="display: none;"
          onchange={handleCardigannFilePick}
        />
        <button
          type="button"
          class="btn btn-sm"
          onclick={() => cardigannFileInputEl?.click()}
        >
          <FileUp size={13} />
          <span>Import .yml File</span>
        </button>
      </div>
    </div>

    <!-- RSS & Network Transparency -->
    <div class="settings-card">
      <h3>RSS Auto-Downloader &amp; Network Audit</h3>
      {#each settings.rss_rules as rule, i}
        <div class="mini-item mono">
          <span class="mini-text">{rule.name}: /{rule.must_match_regex}/</span>
          <button class="btn btn-icon btn-sm btn-danger" title="Remove" onclick={() => settings.rss_rules.splice(i, 1)}>
            <Trash2 size={12} />
          </button>
        </div>
      {/each}
      <div class="two-col">
        <input class="input-field" placeholder="Rule Name" bind:value={newRssName} />
        <input class="input-field mono" placeholder="RSS Feed URL" bind:value={newRssUrl} />
      </div>
      <div class="two-col">
        <input class="input-field mono" placeholder="Regex (e.g. Ubuntu.*arm64)" bind:value={newRssRegex} />
        <button
          class="btn"
          onclick={() => {
            if (!newRssName.trim() || !newRssUrl.trim() || !newRssRegex.trim()) return;
            settings.rss_rules.push({
              id: crypto.randomUUID(),
              name: newRssName.trim(),
              feed_url: newRssUrl.trim(),
              must_match_regex: newRssRegex.trim(),
              must_not_match_regex: null,
              save_path: null,
              category: null,
              enabled: true,
              poll_interval_mins: 15,
            });
            newRssName = '';
            newRssUrl = '';
            newRssRegex = '';
          }}
        >
          <Plus size={13} />
          <span>Add RSS Rule</span>
        </button>
      </div>

      <hr class="sep" />
      <h4>Outbound Network Transparency</h4>
      {#if transparency}
        <ul class="transparency-list">
          {#each transparency.outbound_non_bittorrent_summary as line}
            <li>{line}</li>
          {/each}
        </ul>
      {/if}
    </div>

    <!-- MCP Server (AI Agents) -->
    <div class="settings-card" data-tour="mcp-integration">
      <div class="mcp-header">
        <div class="mcp-title-wrap">
          <Terminal size={15} strokeWidth={2} />
          <h3>MCP Server (AI Agents)</h3>
        </div>
        <div class="mcp-mode-tabs" role="tablist" aria-label="MCP binary path">
          <button
            type="button"
            role="tab"
            aria-selected={mcpCommandMode === 'app'}
            class="mcp-mode-tab"
            class:active={mcpCommandMode === 'app'}
            onclick={() => (mcpCommandMode = 'app')}
          >
            App Bundle
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={mcpCommandMode === 'brew'}
            class="mcp-mode-tab"
            class:active={mcpCommandMode === 'brew'}
            onclick={() => (mcpCommandMode = 'brew')}
          >
            Homebrew CLI
          </button>
        </div>
      </div>

      <p class="muted-note">
        Connect Claude Desktop, Cursor, Antigravity, or Zed over <code class="mono">stdio</code>.
        Slipstream stays headless via <code class="mono">ipc.sock</code> (<code class="mono">0600</code>),
        enforces VPN Sentinel + Malware Shield, and queues <code class="mono">download_torrent</code> paused by default.
      </p>

      <div class="mcp-snippet-wrap">
        <div class="mcp-snippet-bar">
          <span class="mono">~/Library/Application Support/com.slipstream.app/ipc.sock</span>
          <button type="button" class="btn btn-sm" onclick={copyMcpConfig}>
            {#if mcpCopied}
              <Check size={12} strokeWidth={2.2} />
              <span>Copied</span>
            {:else}
              <Copy size={12} strokeWidth={2} />
              <span>Copy JSON</span>
            {/if}
          </button>
        </div>
        <pre class="mcp-code mono">{MCP_CONFIG_SNIPPETS[mcpCommandMode]}</pre>
      </div>

      <div class="mcp-tools-grid">
        {#each MCP_TOOLS as tool}
          <div class="mcp-tool-chip">
            <code class="mono">{tool.name}</code>
            <span>{tool.role}</span>
          </div>
        {/each}
      </div>

      <p class="muted-note">
        Keep Slipstream running (GUI or <code class="mono">slipstream --headless</code>) before invoking tools.
        Pure executables require explicit <code class="mono">allow_executables: true</code>.
      </p>
    </div>
  </div>
</section>

<style>
  .page-pane {
    flex: 1;
    overflow-y: auto;
    padding: 20px 24px;
  }

  .page-header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 16px;
    margin-bottom: 18px;
  }

  .page-header h2 {
    font-size: 18px;
    font-weight: 680;
    letter-spacing: -0.02em;
    margin-bottom: 4px;
  }

  .header-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .muted-note {
    font-size: 12.5px;
    color: var(--text-secondary);
    line-height: 1.5;
  }

  .card-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(400px, 1fr));
    gap: 14px;
  }

  .settings-card {
    background: var(--bg-panel);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-lg);
    padding: 16px;
    box-shadow: var(--shadow-sm);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .settings-card h3 {
    font-size: 14px;
    font-weight: 660;
  }

  .settings-card h4 {
    font-size: 12px;
    font-weight: 640;
    color: var(--text-secondary);
  }

  .field-label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
    color: var(--text-secondary);
  }

  .two-col {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 9px;
  }

  .switch-group {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 4px 0;
  }

  .providers-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(175px, 1fr));
    gap: 7px;
  }

  .sep {
    border: none;
    border-top: 1px solid var(--border-subtle);
    margin: 4px 0;
  }

  .mini-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 9px;
    border-radius: var(--radius-sm);
    background: var(--bg-panel-elevated);
    border: 1px solid var(--border-subtle);
    font-size: 11.5px;
  }

  .mini-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .preset-row,
  .btn-row {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .preset-label {
    font-size: 10px;
    letter-spacing: 0.05em;
    color: var(--text-muted);
    margin-right: 2px;
  }

  .test-status {
    font-size: 11px;
    line-height: 1.35;
    padding: 4px 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
  }

  .test-status.ok {
    color: var(--accent-emerald);
  }

  .test-status.err {
    color: var(--accent-crimson);
  }

  .transparency-list {
    padding-left: 16px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12px;
    color: var(--text-secondary);
    line-height: 1.45;
  }

  .mcp-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }

  .mcp-title-wrap {
    display: flex;
    align-items: center;
    gap: 7px;
  }

  .mcp-mode-tabs {
    display: inline-flex;
    align-items: center;
    padding: 2px;
    border-radius: var(--radius-md);
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    gap: 2px;
  }

  .mcp-mode-tab {
    padding: 4px 9px;
    border-radius: var(--radius-sm);
    font-size: 11px;
    font-weight: 560;
    color: var(--text-secondary);
    transition: background 120ms ease, color 120ms ease;
  }

  .mcp-mode-tab:hover {
    color: var(--text-primary);
  }

  .mcp-mode-tab.active {
    background: var(--bg-panel);
    color: var(--accent-cyan);
    box-shadow: var(--shadow-sm);
  }

  .mcp-snippet-wrap {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--bg-panel-elevated);
    overflow: hidden;
  }

  .mcp-snippet-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 7px 10px;
    border-bottom: 1px solid var(--border-subtle);
    font-size: 10.5px;
    color: var(--text-muted);
  }

  .mcp-snippet-bar > span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .mcp-code {
    margin: 0;
    padding: 10px 12px;
    font-size: 11px;
    line-height: 1.45;
    color: var(--text-primary);
    overflow-x: auto;
    user-select: text;
  }

  .mcp-tools-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(175px, 1fr));
    gap: 6px;
  }

  .mcp-tool-chip {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 6px 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    font-size: 11px;
    color: var(--text-secondary);
  }

  .mcp-tool-chip code {
    font-size: 11px;
    font-weight: 640;
    color: var(--accent-cyan);
  }
</style>
