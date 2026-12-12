<script lang="ts">
  import {
    Search,
    X,
    Radar,
    Zap,
    SlidersHorizontal,
    Layers,
    Film,
    Music,
    Cpu,
    Gamepad2,
    Sparkles,
    BookOpen,
    Play,
    Pause,
    ArrowDownToLine,
    ShieldAlert,
    Check,
    ArrowUpRight,
    Eye,
    Flame,
  } from 'lucide-svelte';
  import type {
    AppSettings,
    ProviderSearchStat,
    SearchCategory,
    SearchResultItem,
    TelemetrySnapshot,
    TorrentSummary,
  } from '../lib/types';
  import {
    extractCardigannMeta,
    formatBytes,
    formatRelativeAge,
    formatSpeed,
    preferredSearchSource,
    searchResultKey,
  } from '../lib/format';

  const SEARCH_CATEGORIES: { id: SearchCategory; label: string }[] = [
    { id: 'all', label: 'All' },
    { id: 'video', label: 'Video' },
    { id: 'audio', label: 'Audio' },
    { id: 'software', label: 'Apps & OS' },
    { id: 'games', label: 'Games' },
    { id: 'anime', label: 'Anime' },
    { id: 'books', label: 'Books' },
  ];

  const QUALITY_FILTERS = ['All', '4K', '1080p', '720p', 'HDR', 'x265', 'FLAC', 'ARM64'] as const;
  const STARTER_QUERIES = ['Ubuntu 26.04', 'Big Buck Bunny 1080p', 'Debian ARM64', 'Open Movie FLAC'];

  interface Props {
    telemetry: TelemetrySnapshot;
    settings: AppSettings | null;
    searchQuery: string;
    searchCategory: SearchCategory;
    searchSortBy: 'relevance' | 'seeders' | 'health' | 'size_desc' | 'size_asc' | 'newest';
    searchMinSeeders: number;
    searchQualityFilter: string;
    searchRefineText: string;
    searchSourceFilter: string | null;
    autoGrabBest: boolean;
    deepSearch: boolean;
    searchLoading: boolean;
    searchResults: SearchResultItem[];
    displayedSearchResults: SearchResultItem[];
    searchProviderStats: ProviderSearchStat[];
    searchMeta: {
      total_raw_hits: number;
      elapsed_ms: number;
      cached: boolean;
      deep?: boolean;
      query_variants?: string[];
    } | null;
    searchHasRun: boolean;
    recentSearches: string[];
    grabbingKeys: Record<string, boolean>;
    grabbedHashesByKey: Record<string, string>;
    enabledSearchEngineCount: number;
    torrentsByHash: Map<string, TorrentSummary>;
    searchInputEl: HTMLInputElement | null;
    onRunSearch: (overrideQuery?: string, overrideCategory?: SearchCategory) => void;
    onBrowseTrending: () => void;
    onToggleDeepSearch: () => void;
    onToggleAutoGrab: () => void;
    onOpenSettings: () => void;
    onClearRecent: () => void;
    onSelectProviderChip: (providerId: string, providerName: string, forceToggle: boolean) => void;
    onQuickGrab: (item: SearchResultItem, streamImmediately: boolean) => void;
    onOpenIntake: (url: string) => void;
    onLaunchStream: (hash: string) => void;
    onTogglePause: (torrent: TorrentSummary) => void;
    onJumpToQueue: (hash: string) => void;
  }

  let {
    telemetry,
    settings,
    searchQuery = $bindable(),
    searchCategory = $bindable(),
    searchSortBy = $bindable(),
    searchMinSeeders = $bindable(),
    searchQualityFilter = $bindable(),
    searchRefineText = $bindable(),
    searchSourceFilter = $bindable(),
    autoGrabBest,
    deepSearch,
    searchLoading,
    searchResults,
    displayedSearchResults,
    searchProviderStats,
    searchMeta,
    searchHasRun,
    recentSearches,
    grabbingKeys,
    grabbedHashesByKey,
    enabledSearchEngineCount,
    torrentsByHash,
    searchInputEl = $bindable(),
    onRunSearch,
    onBrowseTrending,
    onToggleDeepSearch,
    onToggleAutoGrab,
    onOpenSettings,
    onClearRecent,
    onSelectProviderChip,
    onQuickGrab,
    onOpenIntake,
    onLaunchStream,
    onTogglePause,
    onJumpToQueue,
  }: Props = $props();

  const ROW_HEIGHT = 64;
  let resultsScrollTop = $state(0);
  let resultsViewportHeight = $state(600);

  let virtualSlice = $derived.by(() => {
    const total = displayedSearchResults.length;
    const startIdx = Math.max(0, Math.floor(resultsScrollTop / ROW_HEIGHT) - 5);
    const visibleCount = Math.ceil(resultsViewportHeight / ROW_HEIGHT) + 12;
    const endIdx = Math.min(total, startIdx + visibleCount);
    return {
      totalHeight: total * ROW_HEIGHT,
      offsetY: startIdx * ROW_HEIGHT,
      rows: displayedSearchResults.slice(startIdx, endIdx),
    };
  });

  function signalBars(score: number, suspicious: boolean): number {
    if (suspicious || score <= 0) return 0;
    if (score >= 72) return 4;
    if (score >= 48) return 3;
    if (score >= 22) return 2;
    return 1;
  }
</script>

<section class="search-cockpit">
  <div class="search-deck" data-tour="search-deck">
    <div class="deck-top">
      <div>
        <h2 class="deck-title">Search & Instant Grab</h2>
        <p class="deck-subtitle">Query {enabledSearchEngineCount} public and custom Torznab indexes concurrently.</p>
      </div>
      <div class="deck-top-actions">
        <button
          type="button"
          class="mode-pill"
          class:armed={deepSearch}
          onclick={onToggleDeepSearch}
          title="Scans multiple pages per index and punctuation-folded query variants"
        >
          <Radar size={13} strokeWidth={2} />
          <span>Deep Search {deepSearch ? 'ON' : 'OFF'}</span>
        </button>
        <button
          type="button"
          class="mode-pill"
          class:armed-amber={autoGrabBest}
          onclick={onToggleAutoGrab}
          title="Automatically starts downloading the top verified, highest-seeded match"
        >
          <Zap size={13} strokeWidth={2} />
          <span>Auto-Grab {autoGrabBest ? 'ON' : 'OFF'}</span>
        </button>
        <button
          type="button"
          class="mode-pill"
          onclick={onBrowseTrending}
          disabled={searchLoading}
          title="Load Top 100 trending swarms in the selected category"
        >
          <Flame size={13} strokeWidth={2} />
          <span>Top 100</span>
        </button>
        <button class="btn btn-sm" onclick={onOpenSettings}>
          <SlidersHorizontal size={13} strokeWidth={1.9} />
          <span>Indexers</span>
        </button>
      </div>
    </div>

    <form
      class="hero-search-form"
      onsubmit={(e) => {
        e.preventDefault();
        onRunSearch();
      }}
    >
      <div class="hero-input-wrap">
        <Search size={15} strokeWidth={2} class="hero-search-icon" />
        <input
          bind:this={searchInputEl}
          class="hero-search-input"
          placeholder="Search releases, or paste a magnet:? URI or BTIH info-hash…"
          bind:value={searchQuery}
        />
        {#if searchQuery}
          <button
            type="button"
            class="hero-clear-btn"
            title="Clear search"
            onclick={() => {
              searchQuery = '';
              searchInputEl?.focus();
            }}
          >
            <X size={13} />
          </button>
        {/if}
      </div>
      <button class="btn btn-primary hero-submit-btn" type="submit" disabled={searchLoading}>
        {#if searchLoading}
          <span class="pulse-dot"></span>
          <span>Scanning {enabledSearchEngineCount} Engines…</span>
        {:else}
          <span>{autoGrabBest ? 'Search & Auto-Grab' : 'Search'}</span>
        {/if}
      </button>
    </form>

    <div class="category-strip">
      {#each SEARCH_CATEGORIES as cat}
        <button
          type="button"
          class="cat-pill"
          class:active={searchCategory === cat.id}
          onclick={() => {
            searchCategory = cat.id;
            if (searchQuery.trim()) onRunSearch(undefined, cat.id);
          }}
        >
          {#if cat.id === 'all'}<Layers size={12} />
          {:else if cat.id === 'video'}<Film size={12} />
          {:else if cat.id === 'audio'}<Music size={12} />
          {:else if cat.id === 'software'}<Cpu size={12} />
          {:else if cat.id === 'games'}<Gamepad2 size={12} />
          {:else if cat.id === 'anime'}<Sparkles size={12} />
          {:else}<BookOpen size={12} />{/if}
          <span>{cat.label}</span>
        </button>
      {/each}

      {#if recentSearches.length > 0}
        <div class="recent-divider"></div>
        <div class="recent-strip">
          <span class="recent-label mono">RECENT</span>
          {#each recentSearches.slice(0, 5) as rq}
            <button type="button" class="recent-chip" onclick={() => onRunSearch(rq)}>
              {rq}
            </button>
          {/each}
          <button type="button" class="recent-clear" onclick={onClearRecent}>Clear</button>
        </div>
      {/if}
    </div>

    <div class="radar-and-filters">
      <div class="engine-radar">
        <span class="radar-label mono">ENGINES</span>
        {#if settings?.builtin_providers}
          {#each settings.builtin_providers as prov}
            {@const stat = searchProviderStats.find((s) => s.provider_id === prov.id)}
            {@const isFiltered = searchSourceFilter === prov.id}
            <button
              type="button"
              class="engine-chip mono"
              class:enabled={prov.enabled}
              class:filtered={isFiltered}
              class:errored={prov.enabled && stat && !stat.ok}
              title={stat?.error
                ? `${prov.name}: ${stat.error} (Click to filter · Alt-Click to ${prov.enabled ? 'disable' : 'enable'})`
                : searchResults.length > 0
                  ? `${prov.name} (Click to filter results · Alt-Click to ${prov.enabled ? 'disable' : 'enable'})`
                  : `Click to ${prov.enabled ? 'disable' : 'enable'} ${prov.name}`}
              onclick={(e) => onSelectProviderChip(prov.id, prov.name, e.altKey || e.shiftKey)}
            >
              <span
                class="engine-dot"
                class:ok={prov.enabled && (!stat || stat.ok)}
                class:err={prov.enabled && Boolean(stat && !stat.ok)}
              ></span>
              <span>{prov.name.replace(' Meta-Index', '')}</span>
              {#if prov.enabled && stat}
                <span class="engine-stat">
                  {stat.ok ? `${stat.result_count} · ${stat.elapsed_ms}ms` : 'ERR'}
                </span>
              {/if}
            </button>
          {/each}
        {/if}
        {#if settings?.torznab_indexers}
          {#each settings.torznab_indexers as idx}
            {@const stat = searchProviderStats.find((s) => s.provider_id === idx.id)}
            {@const isFiltered = searchSourceFilter === idx.id}
            <button
              type="button"
              class="engine-chip mono"
              class:enabled={idx.enabled}
              class:filtered={isFiltered}
              class:errored={idx.enabled && stat && !stat.ok}
              title={stat?.error
                ? `${idx.name}: ${stat.error}`
                : searchResults.length > 0
                  ? `${idx.name} (Click to filter · Alt-Click to ${idx.enabled ? 'disable' : 'enable'})`
                  : `Click to ${idx.enabled ? 'disable' : 'enable'} ${idx.name}`}
              onclick={(e) => onSelectProviderChip(idx.id, idx.name, e.altKey || e.shiftKey)}
            >
              <span
                class="engine-dot"
                class:ok={idx.enabled && (!stat || stat.ok)}
                class:err={idx.enabled && Boolean(stat && !stat.ok)}
              ></span>
              <span>{idx.name}</span>
              {#if idx.enabled && stat}
                <span class="engine-stat">
                  {stat.ok ? `${stat.result_count} · ${stat.elapsed_ms}ms` : 'ERR'}
                </span>
              {/if}
            </button>
          {/each}
        {/if}
        {#if settings?.cardigann_yamls}
          {#each settings.cardigann_yamls as yaml, i}
            {@const meta = extractCardigannMeta(yaml, i)}
            {@const pid = `cardigann_${i + 1}`}
            {@const stat = searchProviderStats.find((s) => s.provider_id === pid)}
            {@const isFiltered = searchSourceFilter === meta.id || searchSourceFilter === pid}
            <button
              type="button"
              class="engine-chip mono"
              class:enabled={true}
              class:filtered={isFiltered}
              class:errored={Boolean(stat && !stat.ok)}
              title={stat?.error ? `${meta.name}: ${stat.error}` : `${meta.name} (Click to filter)`}
              onclick={() => onSelectProviderChip(meta.id, meta.name, false)}
            >
              <span
                class="engine-dot"
                class:ok={!stat || stat.ok}
                class:err={Boolean(stat && !stat.ok)}
              ></span>
              <span>{meta.name}</span>
              {#if stat}
                <span class="engine-stat">
                  {stat.ok ? `${stat.result_count} · ${stat.elapsed_ms}ms` : 'ERR'}
                </span>
              {/if}
            </button>
          {/each}
        {/if}
        {#if searchSourceFilter}
          <button
            type="button"
            class="recent-clear mono"
            onclick={() => (searchSourceFilter = null)}
          >
            All Sources ×
          </button>
        {/if}
      </div>

      <div class="filter-controls">
        <input
          class="refine-input"
          type="text"
          placeholder='Filter: text, -excl, size:>1GB, source:nyaa…'
          bind:value={searchRefineText}
        />

        <div class="quality-pills">
          {#each QUALITY_FILTERS as qf}
            <button
              type="button"
              class="q-chip mono"
              class:active={searchQualityFilter === qf}
              onclick={() => (searchQualityFilter = qf)}
            >
              {qf}
            </button>
          {/each}
        </div>

        <select class="compact-select mono" bind:value={searchMinSeeders} title="Minimum Seeders">
          <option value={0}>Seeds: Any</option>
          <option value={1}>Seeds: 1+</option>
          <option value={5}>Seeds: 5+</option>
          <option value={25}>Seeds: 25+</option>
        </select>

        <select class="compact-select" bind:value={searchSortBy} title="Sort Order">
          <option value="relevance">Sort: Best Match</option>
          <option value="seeders">Sort: Most Seeders</option>
          <option value="health">Sort: Swarm Health</option>
          <option value="size_desc">Sort: Largest Size</option>
          <option value="size_asc">Sort: Smallest Size</option>
          <option value="newest">Sort: Newest</option>
        </select>
      </div>
    </div>
  </div>

  {#if searchMeta}
    <div class="search-summary-bar mono">
      <span>
        <strong>{displayedSearchResults.length}</strong> unique swarms from {searchMeta.total_raw_hits} hits in {searchMeta.elapsed_ms} ms{searchMeta.deep ? ' · Deep' : ''}{(searchMeta.query_variants?.length ?? 0) > 1 ? ` · ${searchMeta.query_variants?.length} variants` : ''}{searchMeta.cached ? ' · Cached' : ''}{searchLoading ? ' · Streaming…' : ''}
      </span>
      <span class="route-indicator">
        <span class="route-dot" class:vpn={telemetry.shield_status === 'locked_verified'}></span>
        {#if telemetry.shield_status === 'locked_verified'}
          Routed via VPN ({telemetry.bound_vpn_interface})
        {:else}
          Direct Routing
        {/if}
      </span>
    </div>
  {/if}

  <div
    class="search-results-scroll"
    bind:clientHeight={resultsViewportHeight}
    onscroll={(e) => {
      resultsScrollTop = (e.currentTarget as HTMLElement).scrollTop;
    }}
  >
    {#if searchLoading && searchResults.length === 0}
      <div class="search-empty-state">
        <div class="radar-spinner"></div>
        <h3>Querying {enabledSearchEngineCount} indexes concurrently…</h3>
        <p class="muted-note">Streaming results as fast engines respond and verifying swarm health.</p>
      </div>
    {:else if displayedSearchResults.length > 0}
      <div class="search-virtual-spacer" style="height: {virtualSlice.totalHeight}px;">
        <div class="search-virtual-window" style="transform: translateY({virtualSlice.offsetY}px);">
          {#each virtualSlice.rows as item (searchResultKey(item))}
            {@const itemKey = searchResultKey(item)}
            {@const lowerHash = item.info_hash?.trim().toLowerCase() || grabbedHashesByKey[itemKey] || ''}
            {@const liveTorrent = lowerHash ? torrentsByHash.get(lowerHash) : undefined}
            {@const isGrabbing = Boolean(grabbingKeys[itemKey])}
            {@const bars = signalBars(item.health_score ?? 0, item.suspicious)}
            {@const ageLabel = formatRelativeAge(item.created_unix, item.publish_date)}
            <div class="search-result-row" class:in-queue={Boolean(liveTorrent)} class:is-suspicious={item.suspicious}>
              <div
                class="signal-meter"
                class:high={bars === 4}
                class:mid={bars === 3 || bars === 2}
                class:low={bars <= 1}
                title={item.suspicious
                  ? 'Flagged Suspicious Payload — inspect file tree before downloading'
                  : `Swarm Health ${item.health_score}/100 (${item.seeders} seeders / ${item.leechers} leechers)`}
              >
                <span class:lit={bars >= 1}></span>
                <span class:lit={bars >= 2}></span>
                <span class:lit={bars >= 3}></span>
                <span class:lit={bars >= 4}></span>
              </div>

              <div class="row-main">
                <div class="row-title-line">
                  <span class="row-title" title={item.title}>{item.title}</span>
                  {#if item.suspicious}
                    <span class="pill pill-red" title="High malware risk or spoofed double extension">
                      <ShieldAlert size={11} /> Suspicious
                    </span>
                  {:else if item.verified}
                    <span class="pill pill-green" title="Verified / Trusted uploader or multi-engine corroborated">
                      <Check size={11} /> Verified
                    </span>
                  {/if}
                  {#each item.quality_tags ?? [] as qt}
                    <span class="q-badge mono">{qt}</span>
                  {/each}
                </div>

                <div class="row-sub mono">
                  <span class="size-val">{formatBytes(item.size_bytes)}</span>
                  <span class="seed-val">
                    {item.swarm_stats_unknown && item.seeders === 0 ? '▲ ?' : `▲ ${item.seeders}`}
                  </span>
                  <span class="leech-val">
                    {item.swarm_stats_unknown && item.leechers === 0 ? '▼ ?' : `▼ ${item.leechers}`}
                  </span>
                  {#if ageLabel}
                    <span>{ageLabel}</span>
                  {/if}
                  {#if item.category}
                    <span class="cat-tag">{item.category}</span>
                  {/if}
                  {#if item.uploader}
                    <span class="cat-tag">@{item.uploader}</span>
                  {/if}
                  <span
                    class="source-tag"
                    title={`Found on: ${(item.sources?.length ? item.sources : [item.indexer_name]).join(', ')}`}
                  >
                    {item.sources?.[0] ?? item.indexer_name}
                    {#if (item.sources?.length ?? 0) > 1}
                      <strong>+{item.sources.length - 1}</strong>
                    {/if}
                  </span>
                </div>
              </div>

              <div class="row-actions">
                {#if liveTorrent}
                  <div class="inline-live-capsule mono">
                    <div class="capsule-top">
                      <span class="capsule-state">
                        {liveTorrent.state === 'paused' && liveTorrent.finished ? 'COMPLETED' : liveTorrent.state.toUpperCase()}
                      </span>
                      <span>{liveTorrent.progress_pct.toFixed(1)}%</span>
                      {#if liveTorrent.download_speed_bps > 0}
                        <span class="capsule-speed">↓ {formatSpeed(liveTorrent.download_speed_bps)}</span>
                      {/if}
                    </div>
                    <div class="capsule-bar">
                      <div
                        class="capsule-fill"
                        class:seeding={liveTorrent.state === 'seeding'}
                        style="width: {Math.min(100, liveTorrent.progress_pct)}%;"
                      ></div>
                    </div>
                  </div>
                  <button
                    type="button"
                    class="btn btn-emerald btn-sm"
                    title="Stream in IINA / VLC"
                    onclick={() => onLaunchStream(liveTorrent.info_hash)}
                  >
                    <Play size={12} strokeWidth={2.3} />
                    <span>Play</span>
                  </button>
                  <button
                    type="button"
                    class="btn btn-icon btn-sm"
                    title={liveTorrent.state === 'paused' ? 'Resume transfer' : 'Pause transfer'}
                    onclick={() => onTogglePause(liveTorrent)}
                  >
                    {#if liveTorrent.state === 'paused'}
                      <Play size={12} />
                    {:else}
                      <Pause size={12} />
                    {/if}
                  </button>
                  <button
                    type="button"
                    class="btn btn-sm"
                    title="Jump to torrent in Transfers queue"
                    onclick={() => onJumpToQueue(liveTorrent.info_hash)}
                  >
                    <span>Queue</span>
                    <ArrowUpRight size={12} />
                  </button>
                {:else if item.suspicious}
                  <button
                    type="button"
                    class="btn btn-danger btn-sm"
                    onclick={() => onOpenIntake(preferredSearchSource(item))}
                  >
                    <ShieldAlert size={13} />
                    <span>Inspect Payload</span>
                  </button>
                {:else}
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    disabled={isGrabbing}
                    title="Instant Download (stays in Search)"
                    onclick={() => onQuickGrab(item, false)}
                  >
                    <ArrowDownToLine size={12} strokeWidth={2.2} />
                    <span>{isGrabbing ? 'Queuing…' : 'Download'}</span>
                  </button>
                  <button
                    type="button"
                    class="btn btn-emerald btn-sm"
                    disabled={isGrabbing}
                    title="Sequential HTTP 206 Stream in IINA / VLC"
                    onclick={() => onQuickGrab(item, true)}
                  >
                    <Play size={12} strokeWidth={2.3} />
                    <span>Stream</span>
                  </button>
                  <button
                    type="button"
                    class="btn btn-icon btn-sm btn-ghost"
                    title="Preview file tree & Malware Shield before downloading"
                    onclick={() => onOpenIntake(preferredSearchSource(item))}
                  >
                    <Eye size={13} />
                  </button>
                {/if}
              </div>
            </div>
          {/each}
        </div>
      </div>
    {:else if searchHasRun}
      <div class="search-empty-state">
        <div class="empty-icon-well">
          <Search size={20} strokeWidth={1.8} />
        </div>
        <h3>No swarms match current filters</h3>
        <p class="muted-note">
          {#if searchResults.length > 0}
            {searchResults.length} results are hidden by your Quality, Text, or Minimum Seeder filters.
          {:else}
            Try a broader keyword, switch Category to <strong>All</strong>, or enable <strong>Deep Search</strong>.
          {/if}
        </p>
        {#if searchResults.length > 0}
          <button
            class="btn btn-primary"
            style="margin-top: 12px;"
            onclick={() => {
              searchQualityFilter = 'All';
              searchMinSeeders = 0;
              searchRefineText = '';
            }}
          >
            Reset Filters
          </button>
        {:else if !deepSearch}
          <button
            class="btn btn-primary"
            style="margin-top: 12px;"
            onclick={() => {
              onToggleDeepSearch();
            }}
          >
            <Radar size={13} />
            <span>Retry with Deep Search</span>
          </button>
        {/if}
      </div>
    {:else}
      <div class="search-empty-state">
        <div class="empty-icon-well">
          <Search size={20} strokeWidth={1.8} />
        </div>
        <h3>Multi-engine torrent search</h3>
        <p class="muted-note">
          Queries {enabledSearchEngineCount} public and custom Torznab/Cardigann indexes concurrently, or paste a <code class="mono">magnet:</code> URI directly.
        </p>
        <div class="starter-chips">
          <button class="btn btn-sm btn-primary" onclick={onBrowseTrending}>
            <Flame size={12} />
            <span>Top 100 Trending</span>
          </button>
          {#each STARTER_QUERIES as sq}
            <button class="btn btn-sm" onclick={() => onRunSearch(sq)}>{sq}</button>
          {/each}
        </div>
      </div>
    {/if}
  </div>
</section>

<style>
  .search-cockpit {
    flex: 1;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .search-deck {
    padding: 14px 18px 12px;
    background: var(--bg-panel);
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .deck-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  .deck-title {
    font-size: 16px;
    font-weight: 680;
    letter-spacing: -0.02em;
    line-height: 1.25;
  }

  .deck-subtitle {
    font-size: 12px;
    color: var(--text-muted);
    margin-top: 2px;
  }

  .deck-top-actions {
    display: flex;
    align-items: center;
    gap: 7px;
  }

  .mode-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 26px;
    padding: 0 10px;
    border-radius: 999px;
    font-size: 11.5px;
    font-weight: 600;
    border: 1px solid var(--border-subtle);
    background: var(--bg-panel-elevated);
    color: var(--text-secondary);
    transition: border-color 120ms ease, background 120ms ease, color 120ms ease;
  }

  .mode-pill.armed {
    border-color: rgba(56, 189, 248, 0.4);
    background: var(--accent-cyan-soft);
    color: var(--accent-cyan);
  }

  .mode-pill.armed-amber {
    border-color: rgba(245, 158, 11, 0.4);
    background: var(--accent-amber-soft);
    color: var(--accent-amber);
  }

  .hero-search-form {
    display: flex;
    gap: 8px;
    align-items: center;
  }

  .hero-input-wrap {
    flex: 1;
    position: relative;
    display: flex;
    align-items: center;
  }

  :global(.hero-search-icon) {
    position: absolute;
    left: 12px;
    color: var(--text-muted);
    pointer-events: none;
  }

  .hero-search-input {
    width: 100%;
    height: 38px;
    padding: 0 34px 0 36px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-strong);
    background: var(--bg-panel-elevated);
    color: var(--text-primary);
    font-size: 13.5px;
    font-weight: 480;
    outline: none;
    transition: border-color 120ms ease, box-shadow 120ms ease;
  }

  .hero-search-input:focus {
    border-color: var(--accent-cyan);
    box-shadow: 0 0 0 3px var(--accent-cyan-soft);
  }

  .hero-clear-btn {
    position: absolute;
    right: 8px;
    width: 22px;
    height: 22px;
    border-radius: 50%;
    background: var(--bg-hover);
    color: var(--text-secondary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  .hero-submit-btn {
    height: 38px;
    padding: 0 16px;
    font-size: 13px;
  }

  .pulse-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: currentColor;
    animation: pulseAnim 1s ease-in-out infinite;
  }

  @keyframes pulseAnim {
    0%, 100% { opacity: 1; transform: scale(1); }
    50% { opacity: 0.4; transform: scale(0.75); }
  }

  .category-strip {
    display: flex;
    align-items: center;
    gap: 5px;
    flex-wrap: wrap;
  }

  .cat-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 26px;
    padding: 0 10px;
    border-radius: 999px;
    font-size: 11.5px;
    font-weight: 550;
    color: var(--text-secondary);
    background: var(--bg-subtle);
    border: 1px solid transparent;
    transition: background 110ms ease, color 110ms ease, border-color 110ms ease;
  }

  .cat-pill:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .cat-pill.active {
    background: var(--bg-selected);
    color: var(--accent-cyan);
    border-color: rgba(56, 189, 248, 0.28);
    font-weight: 620;
  }

  .recent-divider {
    width: 1px;
    height: 16px;
    background: var(--border-subtle);
    margin: 0 4px;
  }

  .recent-strip {
    display: flex;
    align-items: center;
    gap: 5px;
    flex-wrap: wrap;
  }

  .recent-label {
    font-size: 10px;
    color: var(--text-muted);
    letter-spacing: 0.06em;
  }

  .recent-chip {
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 999px;
    background: var(--bg-panel-elevated);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .recent-chip:hover {
    color: var(--text-primary);
    border-color: var(--border-strong);
  }

  .recent-clear {
    font-size: 11px;
    color: var(--text-muted);
    padding: 2px 5px;
  }

  .recent-clear:hover {
    color: var(--accent-crimson);
  }

  .radar-and-filters {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .engine-radar {
    display: flex;
    align-items: center;
    gap: 5px;
    flex-wrap: wrap;
  }

  .radar-label {
    font-size: 10px;
    color: var(--text-muted);
    letter-spacing: 0.06em;
    margin-right: 2px;
  }

  .engine-chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 2px 7px;
    border-radius: 5px;
    font-size: 10.5px;
    background: var(--bg-panel-elevated);
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
    opacity: 0.6;
    transition: opacity 110ms ease, border-color 110ms ease;
  }

  .engine-chip.enabled {
    opacity: 1;
    color: var(--text-secondary);
  }

  .engine-chip.filtered {
    border-color: var(--accent-cyan);
    background: var(--accent-cyan-soft);
    color: var(--accent-cyan);
    opacity: 1;
  }

  .engine-chip.errored {
    border-color: rgba(239, 68, 68, 0.32);
    color: var(--accent-crimson);
  }

  .engine-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--text-muted);
  }

  .engine-dot.ok {
    background: var(--accent-emerald);
  }

  .engine-dot.err {
    background: var(--accent-crimson);
  }

  .engine-stat {
    color: var(--text-muted);
    font-size: 10px;
  }

  .filter-controls {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .refine-input {
    width: 240px;
    height: 26px;
    padding: 0 9px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-panel-elevated);
    color: var(--text-primary);
    font-size: 11.5px;
    outline: none;
  }

  .refine-input:focus {
    border-color: var(--accent-cyan);
  }

  .quality-pills {
    display: flex;
    align-items: center;
    gap: 3px;
    flex-wrap: wrap;
  }

  .q-chip {
    padding: 2px 7px;
    border-radius: 5px;
    font-size: 10.5px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-panel-elevated);
    color: var(--text-secondary);
  }

  .q-chip.active {
    background: var(--accent-cyan-soft);
    border-color: rgba(56, 189, 248, 0.35);
    color: var(--accent-cyan);
    font-weight: 650;
  }

  .compact-select {
    height: 26px;
    padding: 0 7px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-panel-elevated);
    color: var(--text-primary);
    font-size: 11.5px;
    outline: none;
  }

  .search-summary-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 6px 18px;
    font-size: 11px;
    color: var(--text-secondary);
    background: var(--bg-panel-elevated);
    border-bottom: 1px solid var(--border-subtle);
  }

  .route-indicator {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .route-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--text-muted);
  }

  .route-dot.vpn {
    background: var(--accent-emerald);
  }

  .search-results-scroll {
    flex: 1;
    overflow-y: auto;
    padding: 10px 14px 18px;
    position: relative;
  }

  .search-virtual-spacer {
    position: relative;
    width: 100%;
  }

  .search-virtual-window {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
  }

  .search-result-row {
    display: flex;
    align-items: center;
    gap: 12px;
    height: 58px;
    margin-bottom: 6px;
    box-sizing: border-box;
    padding: 8px 12px;
    border-radius: var(--radius-md);
    background: var(--bg-panel);
    border: 1px solid var(--border-subtle);
    transition: border-color 110ms ease, background 110ms ease;
  }

  .search-result-row:hover {
    border-color: var(--border-strong);
    background: var(--bg-panel-elevated);
  }

  .search-result-row.in-queue {
    border-color: rgba(16, 185, 129, 0.32);
    background: rgba(16, 185, 129, 0.045);
  }

  .search-result-row.is-suspicious {
    border-color: rgba(239, 68, 68, 0.3);
  }

  .signal-meter {
    display: flex;
    align-items: flex-end;
    gap: 2px;
    height: 16px;
    width: 18px;
    flex-shrink: 0;
  }

  .signal-meter span {
    width: 3px;
    border-radius: 1.5px;
    background: var(--border-strong);
  }
  .signal-meter span:nth-child(1) { height: 4px; }
  .signal-meter span:nth-child(2) { height: 8px; }
  .signal-meter span:nth-child(3) { height: 12px; }
  .signal-meter span:nth-child(4) { height: 16px; }
  .signal-meter.high span.lit { background: var(--accent-emerald); }
  .signal-meter.mid span.lit { background: var(--accent-cyan); }
  .signal-meter.low span.lit { background: var(--accent-amber); }

  .row-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .row-title-line {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    flex-wrap: nowrap;
    overflow: hidden;
  }

  .row-title {
    font-weight: 600;
    font-size: 13px;
    color: var(--text-primary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }

  .q-badge {
    font-size: 10px;
    font-weight: 650;
    padding: 1px 5px;
    border-radius: 4px;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .row-sub {
    display: flex;
    align-items: center;
    gap: 11px;
    font-size: 11px;
    color: var(--text-secondary);
    flex-wrap: wrap;
  }

  .size-val {
    color: var(--text-primary);
    font-weight: 600;
  }

  .seed-val {
    color: var(--accent-emerald);
    font-weight: 650;
  }

  .leech-val {
    color: var(--text-muted);
  }

  .cat-tag,
  .source-tag {
    padding: 1px 6px;
    border-radius: 4px;
    background: var(--bg-subtle);
    font-size: 10.5px;
    color: var(--text-secondary);
  }

  .row-actions {
    display: flex;
    align-items: center;
    gap: 5px;
    flex-shrink: 0;
  }

  .inline-live-capsule {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 138px;
    padding: 4px 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-panel-elevated);
    border: 1px solid var(--border-subtle);
  }

  .capsule-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    font-size: 10px;
  }

  .capsule-state {
    color: var(--accent-emerald);
    font-weight: 700;
  }

  .capsule-speed {
    color: var(--accent-cyan);
  }

  .capsule-bar {
    height: 3px;
    border-radius: 2px;
    background: var(--border-subtle);
    overflow: hidden;
  }

  .capsule-fill {
    height: 100%;
    background: var(--accent-cyan);
    transition: width 220ms linear;
  }

  .capsule-fill.seeding {
    background: var(--accent-emerald);
  }

  .search-empty-state {
    max-width: 520px;
    margin: 56px auto;
    text-align: center;
    padding: 20px;
    display: flex;
    flex-direction: column;
    align-items: center;
  }

  .empty-icon-well {
    width: 44px;
    height: 44px;
    border-radius: 11px;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--accent-cyan-soft);
    color: var(--accent-cyan);
    margin-bottom: 12px;
  }

  .search-empty-state h3 {
    font-size: 15.5px;
    font-weight: 660;
    margin-bottom: 6px;
  }

  .muted-note {
    font-size: 12.5px;
    color: var(--text-secondary);
    line-height: 1.5;
  }

  .starter-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 7px;
    justify-content: center;
    margin-top: 14px;
  }

  .radar-spinner {
    width: 30px;
    height: 30px;
    border-radius: 50%;
    border: 2.5px solid var(--border-strong);
    border-top-color: var(--accent-cyan);
    margin-bottom: 12px;
    animation: spin 0.8s linear infinite;
  }

  @keyframes spin {
    to { transform: rotate(360deg); }
  }
</style>
