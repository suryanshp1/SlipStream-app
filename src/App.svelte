<script lang="ts">
  import { onMount } from 'svelte';
  import { invoke, Channel } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import { AlertTriangle, ShieldAlert } from 'lucide-svelte';
  import type {
    AppSettings,
    BuiltinProviderConfig,
    IntakePreview,
    NetworkInterfaceInfo,
    NetworkTransparencyReport,
    ProviderSearchStat,
    SearchCategory,
    SearchResponse,
    SearchResultItem,
    SearchStreamEvent,
    TelemetrySnapshot,
    TorrentInspectorDetail,
    TorrentSummary,
    VpnDiagnostics,
  } from './lib/types';

  import Sidebar, { type NavView } from './components/Sidebar.svelte';
  import Toolbar from './components/Toolbar.svelte';
  import TransferQueue from './components/TransferQueue.svelte';
  import InspectorDrawer, { type InspectorTab } from './components/InspectorDrawer.svelte';
  import SearchCockpit from './components/SearchCockpit.svelte';
  import VpnSentinelView from './components/VpnSentinelView.svelte';
  import SettingsView from './components/SettingsView.svelte';
  import IntakeModal from './components/IntakeModal.svelte';
  import CommandPalette from './components/CommandPalette.svelte';
  import OnboardingTour from './components/OnboardingTour.svelte';
  import {
    ONBOARDING_STEPS,
    hasCompletedOnboarding,
    markOnboardingCompleted,
  } from './lib/tour';
  import {
    fallbackSearchSource,
    matchesSearchRefineDsl,
    preferredSearchSource,
    searchResultKey,
  } from './lib/format';

  const TORRENT_OP_TIMEOUT_MS = 35_000;

  async function invokeWithTimeout<T>(
    cmd: string,
    args: Record<string, unknown>,
    timeoutMs = TORRENT_OP_TIMEOUT_MS,
  ): Promise<T> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      return await Promise.race([
        invoke<T>(cmd, args),
        new Promise<never>((_, reject) => {
          timer = setTimeout(
            () => reject(new Error(`Timed out after ${Math.round(timeoutMs / 1000)}s waiting for metadata/peers`)),
            timeoutMs,
          );
        }),
      ]);
    } finally {
      if (timer !== undefined) clearTimeout(timer);
    }
  }

  // ── Live 4 Hz Telemetry State (`tauri::ipc::Channel`) ──────────────────────
  let telemetry = $state<TelemetrySnapshot>({
    total_torrents: 0,
    active_downloads: 0,
    seeding_count: 0,
    completed_count: 0,
    paused_count: 0,
    global_download_bps: 0,
    global_upload_bps: 0,
    down_sparkline: Array(60).fill(0),
    up_sparkline: Array(60).fill(0),
    alt_speed_engaged: false,
    shield_status: 'unlocked',
    bound_vpn_interface: null,
    dns_warning: null,
    power_disk: {
      assertion_active: false,
      assertion_mode: 'none',
      on_ac_power: true,
      battery_percent: null,
      thermal_level: 'nominal',
      disk_total_bytes: 0,
      disk_free_bytes: 0,
      disk_free_percent: 100,
      low_disk_paused: false,
      status_note: 'Idle',
    },
    localhost_http_port: 51414,
    viewport_start: 0,
    torrents: [],
  });

  // ── Navigation & Inspector State ───────────────────────────────────────────
  let activeView = $state<NavView>('all');
  let filterText = $state('');
  let selectedHash = $state<string | null>(null);
  let inspectorOpen = $state(true);
  let inspectorTab = $state<InspectorTab>('files');
  let inspectorData = $state<TorrentInspectorDetail | null>(null);

  // ── Intake Popover State ───────────────────────────────────────────────────
  let intakeOpen = $state(false);
  let intakeInput = $state('');
  let intakeTorrentB64 = $state<string | null>(null);
  let intakeTorrentFilename = $state<string | null>(null);
  let intakeSavePath = $state('');
  let intakeWatchAndPurge = $state(false);
  let intakeSequential = $state(false);
  let intakeLoading = $state(false);
  let intakePreview = $state<IntakePreview | null>(null);
  let intakeSelectedFiles = $state<number[]>([]);
  let isDraggingOver = $state(false);

  // ── ⌘K Command Palette ─────────────────────────────────────────────────────
  let paletteOpen = $state(false);
  let paletteQuery = $state('');

  // ── Guided Onboarding Tour ─────────────────────────────────────────────────
  let tourOpen = $state(false);
  let tourStepIndex = $state(0);
  let tourPreviousView = $state<NavView>('all');

  function startTour() {
    paletteOpen = false;
    intakeOpen = false;
    tourPreviousView = activeView;
    tourStepIndex = 0;
    activeView = ONBOARDING_STEPS[0].view;
    tourOpen = true;
  }

  function goToTourStep(index: number) {
    const clamped = Math.max(0, Math.min(ONBOARDING_STEPS.length - 1, index));
    tourStepIndex = clamped;
    const nextView = ONBOARDING_STEPS[clamped].view;
    activeView = nextView;
    if (nextView === 'settings') {
      loadSettingsAndInterfaces();
    }
  }

  function closeTour() {
    markOnboardingCompleted();
    tourOpen = false;
    activeView = tourPreviousView;
  }

  // ── Multi-Engine Search State ──────────────────────────────────────────────
  const RECENT_SEARCHES_KEY = 'slipstream.recent_searches.v1';
  let searchQuery = $state('');
  let searchCategory = $state<SearchCategory>('all');
  let searchSortBy = $state<'relevance' | 'seeders' | 'health' | 'size_desc' | 'size_asc' | 'newest'>('relevance');
  let searchMinSeeders = $state<number>(0);
  let searchQualityFilter = $state<string>('All');
  let searchRefineText = $state('');
  let searchSourceFilter = $state<string | null>(null);
  let autoGrabBest = $state(false);
  let deepSearch = $state(false);
  let searchLoading = $state(false);
  let activeSearchSeq = 0;
  let searchResults = $state<SearchResultItem[]>([]);
  let searchProviderStats = $state<ProviderSearchStat[]>([]);
  let searchMeta = $state<{
    total_raw_hits: number;
    elapsed_ms: number;
    cached: boolean;
    deep?: boolean;
    query_variants?: string[];
  } | null>(null);
  let searchHasRun = $state(false);
  let recentSearches = $state<string[]>([]);
  let grabbingKeys = $state<Record<string, boolean>>({});
  let grabbedHashesByKey = $state<Record<string, string>>({});
  let searchInputEl = $state<HTMLInputElement | null>(null);

  // ── VPN Diagnostics & Settings State ───────────────────────────────────────
  let vpnDiag = $state<VpnDiagnostics | null>(null);
  let vpnTesting = $state(false);
  let interfaces = $state<NetworkInterfaceInfo[]>([]);
  let settings = $state<AppSettings | null>(null);
  let transparency = $state<NetworkTransparencyReport | null>(null);
  let toastMessage = $state<string | null>(null);

  function notify(msg: string) {
    toastMessage = msg;
    setTimeout(() => {
      if (toastMessage === msg) toastMessage = null;
    }, 4200);
  }

  let isQueueFiltered = $derived(activeView !== 'all' || filterText.trim().length > 0);
  let lastViewportKey = '';

  function handleViewportChange(start: number, end: number) {
    const key = isQueueFiltered ? 'none' : `${start}:${end}`;
    if (key === lastViewportKey) return;
    lastViewportKey = key;
    if (isQueueFiltered) {
      invoke('set_viewport_window', { start: null, end: null }).catch(() => {});
    } else {
      invoke('set_viewport_window', { start, end }).catch(() => {});
    }
  }

  $effect(() => {
    if (isQueueFiltered && lastViewportKey !== 'none') {
      lastViewportKey = 'none';
      invoke('set_viewport_window', { start: null, end: null }).catch(() => {});
    }
  });

  let filteredTorrents = $derived.by(() => {
    const q = filterText.trim().toLowerCase();
    return telemetry.torrents.filter((t) => {
      if (activeView === 'downloading' && t.state !== 'downloading' && t.state !== 'checking') return false;
      if (activeView === 'seeding' && t.state !== 'seeding') return false;
      if (activeView === 'completed' && !(t.state === 'paused' && t.finished)) return false;
      if (activeView === 'paused' && !(t.state === 'paused' && !t.finished)) return false;
      if (q && !t.name.toLowerCase().includes(q) && !t.info_hash.includes(q)) return false;
      return true;
    });
  });

  let selectedTorrent = $derived(
    telemetry.torrents.find((t) => t.info_hash === selectedHash) ?? null
  );

  let torrentsByHash = $derived.by(() => {
    const map = new Map<string, TorrentSummary>();
    for (const t of telemetry.torrents) {
      map.set(t.info_hash.toLowerCase(), t);
    }
    return map;
  });

  let enabledSearchEngineCount = $derived.by(() => {
    const builtinCount = settings?.builtin_providers
      ? settings.builtin_providers.filter((p) => p.enabled).length
      : 15;
    const customCount =
      (settings?.torznab_indexers?.filter((i) => i.enabled).length ?? 0) +
      (settings?.cardigann_yamls?.length ?? 0);
    return builtinCount + customCount;
  });

  let displayedSearchResults = $derived.by(() => {
    const qual = searchQualityFilter;
    const minS = searchMinSeeders;
    const srcFilter = searchSourceFilter?.toLowerCase() ?? null;
    const filtered = searchResults.filter((item) => {
      if (minS > 0 && item.seeders < minS) return false;
      if (qual !== 'All' && !(item.quality_tags ?? []).includes(qual)) return false;
      if (srcFilter) {
        const matchesSrc =
          item.indexer_id.toLowerCase() === srcFilter ||
          item.indexer_name.toLowerCase().includes(srcFilter) ||
          (item.sources ?? []).some((s) => s.toLowerCase().includes(srcFilter));
        if (!matchesSrc) return false;
      }
      if (!matchesSearchRefineDsl(item, searchRefineText)) return false;
      return true;
    });

    const copy = [...filtered];
    copy.sort((a, b) => {
      if (searchSortBy === 'relevance') {
        if (Boolean(a.suspicious) !== Boolean(b.suspicious)) {
          return a.suspicious ? 1 : -1;
        }
        const scoreA = (a.relevance ?? 0) * 0.65 + (a.health_score ?? 0) * 0.35;
        const scoreB = (b.relevance ?? 0) * 0.65 + (b.health_score ?? 0) * 0.35;
        return (
          scoreB - scoreA ||
          (b.relevance ?? 0) - (a.relevance ?? 0) ||
          b.seeders - a.seeders
        );
      }
      if (searchSortBy === 'health') {
        return (b.health_score ?? 0) - (a.health_score ?? 0) || b.seeders - a.seeders;
      }
      if (searchSortBy === 'size_desc') {
        return b.size_bytes - a.size_bytes || b.seeders - a.seeders;
      }
      if (searchSortBy === 'size_asc') {
        return a.size_bytes - b.size_bytes || b.seeders - a.seeders;
      }
      if (searchSortBy === 'newest') {
        return (b.created_unix ?? 0) - (a.created_unix ?? 0) || b.seeders - a.seeders;
      }
      if (Boolean(a.suspicious) !== Boolean(b.suspicious)) {
        return a.suspicious ? 1 : -1;
      }
      return b.seeders - a.seeders || (b.health_score ?? 0) - (a.health_score ?? 0);
    });
    return copy;
  });

  async function refreshInspector() {
    if (!selectedHash || !inspectorOpen) return;
    try {
      inspectorData = await invoke<TorrentInspectorDetail>('inspect_torrent', {
        idOrHash: selectedHash,
      });
    } catch {
      // Torrent may have been removed or session halted
    }
  }

  async function loadSettingsAndInterfaces() {
    try {
      settings = await invoke<AppSettings>('get_settings');
      if (settings && !intakeSavePath) intakeSavePath = settings.download_dir;
      interfaces = await invoke<NetworkInterfaceInfo[]>('list_network_interfaces');
      transparency = await invoke<NetworkTransparencyReport>('get_network_transparency');
    } catch (e) {
      notify(`Init note: ${e}`);
    }
  }

  onMount(() => {
    const channel = new Channel<TelemetrySnapshot>();
    channel.onmessage = (snap) => {
      telemetry = snap;
    };
    invoke('subscribe_telemetry', { onEvent: channel }).catch((e) =>
      console.warn('Telemetry channel unavailable outside Tauri runtime:', e)
    );

    const handleIncomingIntake = (target: string) => {
      if (!target) return;
      openIntakeModal(target);
      void runPreFlightPreview();
    };

    let unlistenOpenIntake: (() => void) | undefined;
    listen<string>('slipstream://open-intake', (event) => {
      // Drain queue too so we don't double-open the same target on cold boot
      invoke<string[]>('take_pending_opens').catch(() => []);
      handleIncomingIntake(event.payload);
    })
      .then((unlisten) => {
        unlistenOpenIntake = unlisten;
      })
      .catch(() => {});

    invoke<string[]>('take_pending_opens')
      .then((targets) => {
        if (targets.length > 0) {
          handleIncomingIntake(targets[targets.length - 1]);
        }
      })
      .catch(() => {});

    loadSettingsAndInterfaces();
    try {
      const rawRecent = localStorage.getItem(RECENT_SEARCHES_KEY);
      if (rawRecent) {
        const parsed = JSON.parse(rawRecent);
        if (Array.isArray(parsed)) recentSearches = parsed.slice(0, 8);
      }
    } catch {
      // Ignore localStorage unavailability
    }

    let tourAutoTimer: ReturnType<typeof setTimeout> | undefined;
    if (!hasCompletedOnboarding()) {
      tourAutoTimer = setTimeout(() => {
        if (!intakeOpen && !paletteOpen && !tourOpen) {
          startTour();
        }
      }, 240);
    }

    const inspectorTimer = setInterval(() => {
      if (inspectorOpen && selectedHash && ['all', 'downloading', 'seeding', 'completed', 'paused'].includes(activeView)) {
        refreshInspector();
      }
    }, 1500);

    const onKeyDown = (e: KeyboardEvent) => {
      if (tourOpen) return;
      const targetTag = (e.target as HTMLElement)?.tagName;
      const inInput = targetTag === 'INPUT' || targetTag === 'TEXTAREA' || targetTag === 'SELECT';

      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        paletteOpen = !paletteOpen;
        paletteQuery = '';
      } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'i') {
        e.preventDefault();
        inspectorOpen = !inspectorOpen;
        if (inspectorOpen) refreshInspector();
      } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'f') {
        e.preventDefault();
        focusSearchCockpit();
      } else if ((e.metaKey || e.ctrlKey) && (e.key.toLowerCase() === 'n' || e.key.toLowerCase() === 'o')) {
        e.preventDefault();
        openIntakeModal();
      } else if ((e.metaKey || e.ctrlKey) && e.key === ',') {
        e.preventDefault();
        activeView = 'settings';
      } else if (e.key === 'Escape') {
        paletteOpen = false;
        intakeOpen = false;
      } else if (e.key === ' ' && !inInput && selectedTorrent) {
        e.preventDefault();
        invoke('quicklook_preview', { path: selectedTorrent.output_folder }).catch(() => {});
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => {
      if (tourAutoTimer !== undefined) clearTimeout(tourAutoTimer);
      clearInterval(inspectorTimer);
      window.removeEventListener('keydown', onKeyDown);
      unlistenOpenIntake?.();
    };
  });

  function openIntakeModal(prefillUrl = '') {
    if (tourOpen) closeTour();
    intakeInput = prefillUrl;
    intakeTorrentB64 = null;
    intakeTorrentFilename = null;
    intakePreview = null;
    intakeSelectedFiles = [];
    intakeWatchAndPurge = false;
    intakeSequential = false;
    if (settings) intakeSavePath = settings.download_dir;
    intakeOpen = true;
  }

  async function handleTorrentFileSelected(file: File) {
    const buf = await file.arrayBuffer();
    const bytes = new Uint8Array(buf);
    let binary = '';
    for (let i = 0; i < bytes.byteLength; i++) {
      binary += String.fromCharCode(bytes[i]);
    }
    intakeTorrentB64 = btoa(binary);
    intakeTorrentFilename = file.name;
    intakeOpen = true;
    await runPreFlightPreview();
  }

  async function runPreFlightPreview() {
    if (!intakeTorrentB64 && !intakeInput.trim()) return;
    intakeLoading = true;
    try {
      const preview = await invokeWithTimeout<IntakePreview>('preview_intake', {
        req: {
          source_url_or_magnet: intakeTorrentB64 ? null : intakeInput.trim(),
          torrent_bytes_b64: intakeTorrentB64,
          save_path: intakeSavePath || null,
          selected_files: null,
          sequential: intakeSequential,
          paused: false,
          category: null,
          watch_and_purge: intakeWatchAndPurge,
        },
      });
      intakePreview = preview;
      intakeSelectedFiles = [...preview.malware_report.safe_file_indices];
    } catch (e) {
      notify(`Pre-flight note: ${e}`);
    } finally {
      intakeLoading = false;
    }
  }

  async function submitIntake(streamImmediately: boolean) {
    intakeLoading = true;
    try {
      const summary = await invokeWithTimeout<TorrentSummary>('add_torrent', {
        req: {
          source_url_or_magnet: intakeTorrentB64 ? null : intakeInput.trim(),
          torrent_bytes_b64: intakeTorrentB64,
          save_path: intakeSavePath || null,
          selected_files: intakePreview ? intakeSelectedFiles : null,
          sequential: streamImmediately || intakeSequential,
          paused: false,
          category: null,
          watch_and_purge: intakeWatchAndPurge,
        },
      });
      intakeOpen = false;
      selectedHash = summary.info_hash;
      activeView = 'all';
      notify(`Added "${summary.name}"`);
      if (streamImmediately) {
        await launchStream(summary.info_hash, intakePreview?.primary_media_file_index ?? undefined, intakeWatchAndPurge);
      }
    } catch (e) {
      notify(`Add failed: ${e}`);
    } finally {
      intakeLoading = false;
    }
  }

  async function launchStream(hash: string, fileIndex?: number, watchAndPurge = false) {
    try {
      const res = await invoke<{ stream_url: string; launched_player: string }>('stream_torrent', {
        idOrHash: hash,
        fileIndex: fileIndex ?? null,
        player: settings?.preferred_player ?? 'iina',
        watchAndPurge,
      });
      notify(`Streaming HTTP 206 -> ${res.launched_player}`);
    } catch (e) {
      notify(`Stream error: ${e}`);
    }
  }

  async function toggleTorrentPause(t: TorrentSummary) {
    try {
      if (t.state === 'paused') {
        await invoke('resume_torrent', { idOrHash: t.info_hash });
      } else {
        await invoke('pause_torrent', { idOrHash: t.info_hash });
      }
    } catch (e) {
      notify(`${e}`);
    }
  }

  async function removeTorrent(hash: string, deleteFiles: boolean) {
    try {
      await invoke('delete_torrent', { idOrHash: hash, deleteFiles });
      if (selectedHash === hash) {
        selectedHash = null;
        inspectorData = null;
      }
      notify(deleteFiles ? 'Removed torrent and local data' : 'Removed torrent from list');
    } catch (e) {
      notify(`Delete failed: ${e}`);
    }
  }

  async function runVpnTest() {
    vpnTesting = true;
    try {
      vpnDiag = await invoke<VpnDiagnostics>('run_vpn_leak_test');
      interfaces = await invoke<NetworkInterfaceInfo[]>('list_network_interfaces');
    } catch (e) {
      notify(`VPN test failed: ${e}`);
    } finally {
      vpnTesting = false;
    }
  }

  async function setVpnModeQuick(mode: AppSettings['vpn_mode']) {
    if (!settings) return;
    settings.vpn_mode = mode;
    try {
      settings = await invoke<AppSettings>('save_settings', { settings });
      notify('Updated kernel VPN IP_BOUND_IF policy');
      await runVpnTest();
    } catch (e) {
      notify(`VPN bind update error: ${e}`);
    }
  }

  async function persistSettings() {
    if (!settings) return;
    try {
      settings = await invoke<AppSettings>('save_settings', { settings });
      notify('Saved Slipstream preferences');
    } catch (e) {
      notify(`Save failed: ${e}`);
    }
  }

  function focusSearchCockpit() {
    activeView = 'search';
    setTimeout(() => {
      searchInputEl?.focus();
      searchInputEl?.select();
    }, 20);
  }

  function rememberSearchQuery(q: string) {
    const clean = q.trim();
    if (!clean) return;
    recentSearches = [clean, ...recentSearches.filter((x) => x.toLowerCase() !== clean.toLowerCase())].slice(0, 8);
    try {
      localStorage.setItem(RECENT_SEARCHES_KEY, JSON.stringify(recentSearches));
    } catch {
      // Ignore storage quota errors
    }
  }

  function clearRecentSearches() {
    recentSearches = [];
    try {
      localStorage.removeItem(RECENT_SEARCHES_KEY);
    } catch {
      // Ignore
    }
  }

  async function toggleBuiltinProvider(providerId: string) {
    if (!settings) return;
    settings.builtin_providers = settings.builtin_providers.map((p: BuiltinProviderConfig) =>
      p.id === providerId ? { ...p, enabled: !p.enabled } : p
    );
    try {
      settings = await invoke<AppSettings>('save_settings', { settings });
    } catch (e) {
      notify(`Engine toggle error: ${e}`);
    }
  }

  async function toggleTorznabIndexer(indexerId: string) {
    if (!settings) return;
    settings.torznab_indexers = settings.torznab_indexers.map((idx) =>
      idx.id === indexerId ? { ...idx, enabled: !idx.enabled } : idx
    );
    try {
      settings = await invoke<AppSettings>('save_settings', { settings });
    } catch (e) {
      notify(`Torznab toggle error: ${e}`);
    }
  }

  function handleEngineChipClick(providerId: string, providerName: string, forceToggle: boolean) {
    const isBuiltin = settings?.builtin_providers?.some((p) => p.id === providerId) ?? false;
    const isTorznab = settings?.torznab_indexers?.some((i) => i.id === providerId) ?? false;
    if (forceToggle || searchResults.length === 0) {
      if (isBuiltin) {
        if (searchSourceFilter === providerId) searchSourceFilter = null;
        void toggleBuiltinProvider(providerId);
        return;
      }
      if (isTorznab) {
        if (searchSourceFilter === providerId) searchSourceFilter = null;
        void toggleTorznabIndexer(providerId);
        return;
      }
    }
    const shortName = providerName.replace(' Meta-Index', '').toLowerCase();
    const nextFilter =
      searchSourceFilter === providerId || searchSourceFilter === shortName
        ? null
        : providerId;
    searchSourceFilter = nextFilter;
  }

  async function quickGrabResult(item: SearchResultItem, streamImmediately = false) {
    const primarySource = preferredSearchSource(item);
    if (!primarySource) {
      notify('No magnet or .torrent link available for this result');
      return;
    }
    if (item.suspicious) {
      openIntakeModal(primarySource);
      return;
    }
    const key = searchResultKey(item);
    if (grabbingKeys[key]) return;
    const knownHash = item.info_hash?.trim().toLowerCase() || grabbedHashesByKey[key] || '';
    if (knownHash && torrentsByHash.has(knownHash)) {
      if (streamImmediately) {
        await launchStream(knownHash);
      } else {
        selectedHash = knownHash;
        activeView = 'all';
      }
      return;
    }

    grabbingKeys = { ...grabbingKeys, [key]: true };
    notify(
      streamImmediately
        ? `Resolving "${item.title}" to stream…`
        : `Queuing "${item.title}"…`
    );
    const addFromSource = (source: string) =>
      invokeWithTimeout<TorrentSummary>('add_torrent', {
        req: {
          source_url_or_magnet: source,
          torrent_bytes_b64: null,
          save_path: settings?.download_dir?.trim() || null,
          selected_files: null,
          sequential: streamImmediately,
          paused: false,
          category: item.category ?? null,
          watch_and_purge: false,
        },
      });
    try {
      let summary: TorrentSummary;
      try {
        summary = await addFromSource(primarySource);
      } catch (primaryErr) {
        const fallbackSource = fallbackSearchSource(item, primarySource);
        if (!fallbackSource) throw primaryErr;
        notify(`Primary source failed — trying fallback for "${item.title}"…`);
        summary = await addFromSource(fallbackSource);
      }
      const lowerHash = summary.info_hash.toLowerCase();
      grabbedHashesByKey = { ...grabbedHashesByKey, [key]: lowerHash };
      selectedHash = summary.info_hash;
      notify(
        streamImmediately
          ? `Streaming "${summary.name}"…`
          : `Downloading "${summary.name}"`
      );
      if (streamImmediately) {
        await launchStream(summary.info_hash);
      }
    } catch (e) {
      notify(`Grab failed: ${e}`);
    } finally {
      const next = { ...grabbingKeys };
      delete next[key];
      grabbingKeys = next;
    }
  }

  async function runBrowseTrending() {
    const seq = ++activeSearchSeq;
    searchLoading = true;
    searchHasRun = true;
    searchSourceFilter = null;
    try {
      const resp = await invoke<SearchResponse>('browse_trending', {
        category: searchCategory,
        limit: 80,
      });
      if (seq !== activeSearchSeq) return;
      searchResults = resp.items;
      searchProviderStats = resp.provider_stats;
      searchMeta = {
        total_raw_hits: resp.total_raw_hits,
        elapsed_ms: resp.elapsed_ms,
        cached: resp.cached,
        deep: false,
        query_variants: [],
      };
    } catch (e) {
      if (seq === activeSearchSeq) notify(`Trending browse failed: ${e}`);
    } finally {
      if (seq === activeSearchSeq) searchLoading = false;
    }
  }

  async function runNativeSearch(overrideQuery?: string, overrideCategory?: SearchCategory) {
    if (overrideQuery !== undefined) searchQuery = overrideQuery;
    if (overrideCategory !== undefined) searchCategory = overrideCategory;
    const q = searchQuery.trim();
    if (!q) return;

    const seq = ++activeSearchSeq;
    searchLoading = true;
    searchHasRun = true;
    searchSourceFilter = null;
    searchResults = [];
    searchProviderStats = [];
    searchMeta = null;
    rememberSearchQuery(q);

    try {
      let finalResp: SearchResponse | null = null;
      const onEvent = new Channel<SearchStreamEvent>();
      onEvent.onmessage = (ev) => {
        if (seq !== activeSearchSeq) return;
        if (ev.kind === 'batch') {
          searchResults = ev.items;
          searchProviderStats = ev.provider_stats;
          searchMeta = {
            total_raw_hits: ev.total_raw_hits,
            elapsed_ms: ev.elapsed_ms,
            cached: false,
            deep: deepSearch,
          };
        } else if (ev.kind === 'swarm_enriched') {
          searchResults = ev.items;
          if (searchMeta) {
            searchMeta = { ...searchMeta, elapsed_ms: ev.elapsed_ms };
          }
        } else if (ev.kind === 'done') {
          finalResp = ev.response;
          searchResults = ev.response.items;
          searchProviderStats = ev.response.provider_stats;
          searchMeta = {
            total_raw_hits: ev.response.total_raw_hits,
            elapsed_ms: ev.response.elapsed_ms,
            cached: ev.response.cached,
            deep: ev.response.deep,
            query_variants: ev.response.query_variants,
          };
        }
      };

      await invoke('search_torrents_stream', {
        req: {
          query: q,
          category: searchCategory,
          sort_by: searchSortBy,
          min_seeders: 0,
          limit_per_provider: deepSearch ? 250 : 80,
          deep: deepSearch,
        },
        onEvent,
      });

      if (seq !== activeSearchSeq) return;
      const doneItems = finalResp ? (finalResp as SearchResponse).items : searchResults;

      if (doneItems.length === 0) {
        notify('0 matches found — try broadening category or enabling Deep Search');
      } else if (autoGrabBest) {
        const bestCandidate = doneItems.find(
          (i) =>
            !i.suspicious &&
            i.seeders >= Math.max(1, searchMinSeeders) &&
            !(i.info_hash && torrentsByHash.has(i.info_hash.toLowerCase()))
        );
        if (bestCandidate) {
          notify(`Auto-grabbed top match (${bestCandidate.seeders} seeders): "${bestCandidate.title}"`);
          await quickGrabResult(bestCandidate, false);
        }
      }
    } catch (e) {
      if (seq === activeSearchSeq) notify(`Search failed: ${e}`);
    } finally {
      if (seq === activeSearchSeq) searchLoading = false;
    }
  }

  let paletteCommands = $derived.by(() => {
    const cmds = [
      {
        label: 'Add Magnet Link or .torrent File…',
        hint: '⌘N',
        run: () => openIntakeModal(),
      },
      {
        label: 'Run Kernel VPN & DNS Leak Verification',
        hint: 'VPN Sentinel',
        run: () => {
          activeView = 'vpn';
          runVpnTest();
        },
      },
      {
        label: 'Enable Smart Auto-VPN Sentinel (Fail-Closed utun Lock)',
        hint: 'IP_BOUND_IF',
        run: () => setVpnModeQuick('auto_sentinel'),
      },
      {
        label: 'Pause All Active Transfers',
        hint: 'Queue',
        run: () => invoke('pause_all'),
      },
      {
        label: 'Resume All Transfers',
        hint: 'Queue',
        run: () => invoke('resume_all'),
      },
      {
        label: telemetry.alt_speed_engaged
          ? 'Disable Alt-Speed Bandwidth Limit'
          : 'Enable Alt-Speed Bandwidth Limit',
        hint: 'Speed',
        run: () => invoke('toggle_alt_speed'),
      },
      {
        label: inspectorOpen ? 'Hide Inspector Drawer' : 'Show Inspector Drawer',
        hint: '⌘I',
        run: () => {
          inspectorOpen = !inspectorOpen;
        },
      },
      {
        label: 'Search & Instant-Download Torrents',
        hint: '⌘F',
        run: () => focusSearchCockpit(),
      },
      {
        label: 'Open Preferences & Network Transparency Audit',
        hint: '⌘,',
        run: () => {
          activeView = 'settings';
        },
      },
      {
        label: 'Setup MCP Server for AI Agents (Preferences)',
        hint: 'MCP',
        run: () => {
          activeView = 'settings';
          loadSettingsAndInterfaces();
          requestAnimationFrame(() => {
            document.querySelector('[data-tour="mcp-integration"]')?.scrollIntoView({ block: 'nearest' });
          });
        },
      },
      {
        label: 'Guided Tour: How to Use MCP with AI Agents',
        hint: 'Tour',
        run: () => {
          const mcpIdx = ONBOARDING_STEPS.findIndex((s) => s.id === 'mcp-agents');
          tourPreviousView = activeView;
          goToTourStep(mcpIdx >= 0 ? mcpIdx : 0);
          tourOpen = true;
        },
      },
      {
        label: 'Start Guided Onboarding Tour',
        hint: 'Tour',
        run: () => startTour(),
      },
    ];
    if (selectedTorrent) {
      cmds.unshift({
        label: `Stream "${selectedTorrent.name}" in IINA / VLC`,
        hint: 'HTTP 206',
        run: () => launchStream(selectedTorrent!.info_hash),
      });
    }
    const q = paletteQuery.trim().toLowerCase();
    return q ? cmds.filter((c) => c.label.toLowerCase().includes(q) || c.hint.toLowerCase().includes(q)) : cmds;
  });

  function handleSelectView(view: NavView) {
    if (view === 'search') {
      focusSearchCockpit();
      return;
    }
    activeView = view;
    if (view === 'vpn' && !vpnDiag) {
      runVpnTest();
    } else if (view === 'settings') {
      loadSettingsAndInterfaces();
    }
  }
</script>

<div
  class="workspace"
  role="application"
  ondragover={(e) => {
    e.preventDefault();
    isDraggingOver = true;
  }}
  ondragleave={() => (isDraggingOver = false)}
  ondrop={(e) => {
    e.preventDefault();
    isDraggingOver = false;
    const f = e.dataTransfer?.files?.[0];
    if (f) handleTorrentFileSelected(f);
  }}
>
  <Sidebar
    {activeView}
    {telemetry}
    {enabledSearchEngineCount}
    onSelectView={handleSelectView}
  />

  <main class="main-surface">
    <Toolbar
      {telemetry}
      bind:filterText
      {inspectorOpen}
      onOpenIntake={() => openIntakeModal()}
      onResumeAll={() => invoke('resume_all')}
      onPauseAll={() => invoke('pause_all')}
      onToggleAltSpeed={() => invoke('toggle_alt_speed')}
      onOpenVpn={() => handleSelectView('vpn')}
      onOpenPalette={() => {
        paletteOpen = true;
        paletteQuery = '';
      }}
      onToggleInspector={() => {
        inspectorOpen = !inspectorOpen;
        if (inspectorOpen) refreshInspector();
      }}
      onStartTour={startTour}
    />

    {#if telemetry.dns_warning}
      <div class="alert-strip alert-amber">
        <AlertTriangle size={14} />
        <span><strong>macOS DNS Leak Alert:</strong> {telemetry.dns_warning}</span>
      </div>
    {/if}
    {#if telemetry.shield_status === 'halted_blocked'}
      <div class="alert-strip alert-red">
        <ShieldAlert size={14} />
        <span><strong>Fail-Closed VPN Sentinel:</strong> Bound VPN tunnel disconnected. All peer, DHT, and tracker sockets are halted at 0 B/s until reconnect.</span>
      </div>
    {/if}

    {#if ['all', 'downloading', 'seeding', 'completed', 'paused'].includes(activeView)}
      <div class="content-split">
        <TransferQueue
          torrents={filteredTorrents}
          totalTorrents={telemetry.total_torrents}
          viewportStart={isQueueFiltered ? 0 : (telemetry.viewport_start ?? 0)}
          isFiltered={isQueueFiltered}
          {filterText}
          {selectedHash}
          onViewportChange={handleViewportChange}
          onSelect={(hash) => {
            selectedHash = hash;
            refreshInspector();
          }}
          onStream={(hash, fileIndex, watchAndPurge) => launchStream(hash, fileIndex, watchAndPurge)}
          onTogglePause={toggleTorrentPause}
          onRevealInFinder={(path) => invoke('reveal_in_finder', { path })}
          onRemove={removeTorrent}
          onClearFilter={() => (filterText = '')}
          onOpenSearch={() => focusSearchCockpit()}
          onOpenIntake={() => openIntakeModal()}
          onOpenVpn={() => handleSelectView('vpn')}
          onStartTour={startTour}
        />

        {#if inspectorOpen && selectedTorrent}
          <InspectorDrawer
            torrent={selectedTorrent}
            {inspectorData}
            {inspectorTab}
            onSelectTab={(tab) => (inspectorTab = tab)}
            onSetSequential={(hash, sequential) =>
              invoke('set_sequential', { idOrHash: hash, sequential }).then(refreshInspector)}
            onUpdateSelectedFiles={(hash, files) =>
              invoke('update_selected_files', { idOrHash: hash, files }).then(refreshInspector)}
            onStreamFile={(hash, fileIndex) => launchStream(hash, fileIndex)}
          />
        {/if}
      </div>
    {:else if activeView === 'search'}
      <SearchCockpit
        {telemetry}
        {settings}
        bind:searchQuery
        bind:searchCategory
        bind:searchSortBy
        bind:searchMinSeeders
        bind:searchQualityFilter
        bind:searchRefineText
        bind:searchSourceFilter
        {autoGrabBest}
        {deepSearch}
        {searchLoading}
        {searchResults}
        {displayedSearchResults}
        {searchProviderStats}
        {searchMeta}
        {searchHasRun}
        {recentSearches}
        {grabbingKeys}
        {grabbedHashesByKey}
        {enabledSearchEngineCount}
        {torrentsByHash}
        bind:searchInputEl
        onRunSearch={runNativeSearch}
        onBrowseTrending={runBrowseTrending}
        onToggleDeepSearch={() => {
          deepSearch = !deepSearch;
          if (searchQuery.trim()) runNativeSearch();
        }}
        onToggleAutoGrab={() => (autoGrabBest = !autoGrabBest)}
        onOpenSettings={() => (activeView = 'settings')}
        onClearRecent={clearRecentSearches}
        onSelectProviderChip={handleEngineChipClick}
        onQuickGrab={quickGrabResult}
        onOpenIntake={(url) => openIntakeModal(url)}
        onLaunchStream={(hash) => launchStream(hash)}
        onTogglePause={toggleTorrentPause}
        onJumpToQueue={(hash) => {
          selectedHash = hash;
          activeView = 'all';
          refreshInspector();
        }}
      />
    {:else if activeView === 'vpn'}
      <VpnSentinelView
        {settings}
        {interfaces}
        {vpnDiag}
        {vpnTesting}
        onRunVpnTest={runVpnTest}
        onSetVpnMode={setVpnModeQuick}
      />
    {:else if activeView === 'settings' && settings}
      <SettingsView
        bind:settings
        {telemetry}
        {transparency}
        onSave={persistSettings}
        onStartTour={startTour}
        onNotify={notify}
      />
    {/if}
  </main>

  {#if intakeOpen}
    <IntakeModal
      bind:intakeInput
      {intakeTorrentB64}
      {intakeTorrentFilename}
      bind:intakeSavePath
      bind:intakeWatchAndPurge
      bind:intakeSequential
      {intakeLoading}
      {intakePreview}
      bind:intakeSelectedFiles
      onClose={() => (intakeOpen = false)}
      onPreview={runPreFlightPreview}
      onFileSelected={handleTorrentFileSelected}
      onSubmit={submitIntake}
    />
  {/if}

  {#if paletteOpen}
    <CommandPalette
      bind:paletteQuery
      commands={paletteCommands}
      onClose={() => (paletteOpen = false)}
    />
  {/if}

  {#if tourOpen}
    <OnboardingTour
      steps={ONBOARDING_STEPS}
      currentStepIndex={tourStepIndex}
      onGoToStep={goToTourStep}
      onFinish={closeTour}
      onSkip={closeTour}
    />
  {/if}

  {#if isDraggingOver}
    <div class="drop-overlay">Drop .torrent file to inspect with Malware Shield</div>
  {/if}

  {#if toastMessage}
    <div class="toast">{toastMessage}</div>
  {/if}
</div>

<style>
  .workspace {
    display: grid;
    grid-template-columns: 228px 1fr;
    width: 100vw;
    height: 100vh;
    overflow: hidden;
  }

  .main-surface {
    display: flex;
    flex-direction: column;
    height: 100vh;
    min-width: 0;
    overflow: hidden;
    background: var(--bg-app);
  }

  .content-split {
    flex: 1;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .drop-overlay {
    position: fixed;
    inset: 16px;
    border-radius: 14px;
    border: 2px dashed var(--accent-cyan);
    background: rgba(11, 15, 23, 0.78);
    backdrop-filter: blur(8px);
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 16px;
    font-weight: 660;
    color: var(--accent-cyan);
    z-index: 60;
    pointer-events: none;
  }

  .toast {
    position: fixed;
    right: 16px;
    bottom: 16px;
    padding: 9px 14px;
    border-radius: var(--radius-md);
    background: var(--bg-panel-elevated);
    border: 1px solid var(--border-strong);
    box-shadow: var(--shadow-modal);
    font-size: 12.5px;
    font-weight: 550;
    z-index: 50;
    animation: modalPop 140ms cubic-bezier(0.16, 1, 0.3, 1);
  }
</style>
