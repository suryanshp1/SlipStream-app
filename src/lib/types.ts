export type ShieldStatus =
  | 'unlocked'
  | 'locked_verified'
  | 'rebinding_or_warning'
  | 'halted_blocked';

export type VpnMode =
  | 'off'
  | 'auto_sentinel'
  | { manual: { interface: string } };

export type EncryptionMode = 'off' | 'prefer' | 'require';

export interface PowerAndDiskStatus {
  assertion_active: boolean;
  assertion_mode: string;
  on_ac_power: boolean;
  battery_percent: number | null;
  thermal_level: 'nominal' | 'fair' | 'serious' | 'critical';
  disk_total_bytes: number;
  disk_free_bytes: number;
  disk_free_percent: number;
  low_disk_paused: boolean;
  status_note: string;
}

export interface TorrentSummary {
  id: number;
  info_hash: string;
  name: string;
  state: 'downloading' | 'seeding' | 'paused' | 'checking' | 'error' | string;
  is_private: boolean;
  is_sequential: boolean;
  progress_bytes: number;
  total_bytes: number;
  uploaded_bytes: number;
  progress_pct: number;
  ratio: number;
  download_speed_bps: number;
  upload_speed_bps: number;
  eta_secs: number | null;
  peers_live: number;
  peers_connecting: number;
  peers_seen: number;
  output_folder: string;
  finished: boolean;
  error: string | null;
  category: string | null;
  watch_and_purge: boolean;
  added_at_unix: number;
}

export interface TelemetrySnapshot {
  total_torrents: number;
  active_downloads: number;
  seeding_count: number;
  completed_count: number;
  paused_count: number;
  global_download_bps: number;
  global_upload_bps: number;
  down_sparkline: number[];
  up_sparkline: number[];
  alt_speed_engaged: boolean;
  shield_status: ShieldStatus;
  bound_vpn_interface: string | null;
  dns_warning: string | null;
  power_disk: PowerAndDiskStatus;
  localhost_http_port: number;
  viewport_start?: number;
  torrents: TorrentSummary[];
}

export interface FileInspectionEntry {
  index: number;
  path: string;
  size_bytes: number;
  is_executable_or_installer: boolean;
  is_double_extension_spoof: boolean;
  is_media: boolean;
  recommended_selected: boolean;
  warning_reason: string | null;
}

export interface MalwareScanReport {
  severity: 'clean' | 'caution' | 'high_risk';
  banner_title: string | null;
  banner_detail: string | null;
  flagged_count: number;
  safe_file_indices: number[];
  files: FileInspectionEntry[];
}

export interface IntakePreview {
  info_hash: string;
  name: string;
  total_bytes: number;
  is_private: boolean;
  trackers: string[];
  destination_folder: string;
  destination_free_bytes: number;
  malware_report: MalwareScanReport;
  primary_media_file_index: number | null;
}

export interface TorrentFileSummary {
  index: number;
  path: string;
  length: number;
  downloaded_bytes: number;
  selected: boolean;
  is_streamable_media: boolean;
}

export interface PeerSummary {
  addr: string;
  state: string;
  downloaded_bytes: number;
  uploaded_bytes: number;
  errors: number;
}

export interface TorrentInspectorDetail {
  id: number;
  info_hash: string;
  name: string;
  is_private: boolean;
  is_sequential: boolean;
  piece_count: number;
  piece_have_bitmap: number[];
  trackers: string[];
  files: TorrentFileSummary[];
  peers: PeerSummary[];
  malware_report: MalwareScanReport;
}

export interface TorznabIndexerConfig {
  id: string;
  name: string;
  base_url: string;
  api_key: string;
  enabled: boolean;
  proxy_url: string | null;
  categories: number[];
}

export type SearchCategory =
  | 'all'
  | 'video'
  | 'audio'
  | 'software'
  | 'games'
  | 'anime'
  | 'books';

export interface BuiltinProviderConfig {
  id: string;
  name: string;
  enabled: boolean;
}

export interface SearchQueryRequest {
  query: string;
  category?: SearchCategory;
  sort_by?: string | null;
  min_seeders?: number | null;
  limit_per_provider?: number | null;
  deep?: boolean;
}

export interface ProviderSearchStat {
  provider_id: string;
  provider_name: string;
  ok: boolean;
  result_count: number;
  elapsed_ms: number;
  error: string | null;
}

export interface RssRule {
  id: string;
  name: string;
  feed_url: string;
  must_match_regex: string;
  must_not_match_regex: string | null;
  save_path: string | null;
  category: string | null;
  enabled: boolean;
  poll_interval_mins: number;
}

export interface AppSettings {
  download_dir: string;
  listen_port: number;
  localhost_http_port: number;
  vpn_mode: VpnMode;
  encryption_mode: EncryptionMode;
  enable_dht: boolean;
  enable_lsd: boolean;
  enable_upnp: boolean;
  ipv4_only: boolean;
  socks5_proxy_url: string | null;
  blocklist_url: string | null;
  peer_limit: number;
  download_limit_kbps: number;
  upload_limit_kbps: number;
  alt_speed_manual_active: boolean;
  alt_speed_schedule: {
    enabled: boolean;
    alt_download_kbps: number;
    alt_upload_kbps: number;
    start_hour: number;
    end_hour: number;
    days_mask: number;
  };
  power_disk: {
    prevent_idle_sleep: boolean;
    closed_lid_ac_sleep_override: boolean;
    battery_floor_percent: number;
    pause_on_thermal_serious: boolean;
    low_disk_guard_enabled: boolean;
    low_disk_min_percent: number;
    low_disk_min_bytes: number;
  };
  qbit_api_enabled: boolean;
  watch_folder: string | null;
  post_download_hook: string | null;
  preferred_player: string;
  stop_seeding_on_complete: boolean;
  max_seed_ratio_enabled: boolean;
  max_seed_ratio: number;
  builtin_providers: BuiltinProviderConfig[];
  torznab_indexers: TorznabIndexerConfig[];
  cardigann_yamls: string[];
  rss_rules: RssRule[];
}

export interface NetworkInterfaceInfo {
  name: string;
  index: number;
  ipv4: string[];
  ipv6: string[];
  is_up: boolean;
  is_running: boolean;
  is_loopback: boolean;
  is_point_to_point: boolean;
  is_vpn_candidate: boolean;
}

export interface VpnDiagnostics {
  shield_status: ShieldStatus;
  mode: VpnMode;
  bound_interface: string | null;
  bound_if_index: number | null;
  bound_ips: string[];
  default_route_interface: string | null;
  external_ip: string | null;
  dns_report: {
    primary_resolver_interface: string | null;
    primary_resolver_nameservers: string[];
    tahoe_ranking_leak_detected: boolean;
    warning: string | null;
  };
  leak_verified: boolean;
  detail: string;
}

export interface SearchResultItem {
  indexer_id: string;
  indexer_name: string;
  title: string;
  download_url: string;
  magnet_url: string | null;
  info_hash: string | null;
  size_bytes: number;
  seeders: number;
  leechers: number;
  publish_date: string | null;
  category: string | null;
  details_url: string | null;
  sources: string[];
  verified: boolean;
  suspicious: boolean;
  health_score: number;
  quality_tags: string[];
  created_unix: number | null;
  relevance?: number;
  swarm_stats_unknown?: boolean;
  uploader?: string | null;
}

export interface SearchResponse {
  query: string;
  category: SearchCategory;
  total_raw_hits: number;
  elapsed_ms: number;
  cached: boolean;
  items: SearchResultItem[];
  provider_stats: ProviderSearchStat[];
  deep?: boolean;
  query_variants?: string[];
}

export type SearchStreamEvent =
  | {
      kind: 'batch';
      provider_stat: ProviderSearchStat;
      provider_stats: ProviderSearchStat[];
      items: SearchResultItem[];
      total_raw_hits: number;
      elapsed_ms: number;
    }
  | {
      kind: 'swarm_enriched';
      items: SearchResultItem[];
      elapsed_ms: number;
    }
  | {
      kind: 'done';
      response: SearchResponse;
    };

export interface CardigannSummary {
  id: string;
  name: string;
  description: string | null;
  links: string[];
}

export interface NetworkTransparencyReport {
  analytics_or_telemetry_endpoints: string[];
  ad_networks_or_paywalls: string[];
  outbound_non_bittorrent_summary: string[];
}

export type NavView =
  | 'all'
  | 'downloading'
  | 'seeding'
  | 'completed'
  | 'paused'
  | 'search'
  | 'vpn'
  | 'settings';
