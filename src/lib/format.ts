export function formatBytes(bytes: number): string {
  if (!bytes || bytes <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let idx = 0;
  let val = bytes;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx++;
  }
  return `${val.toFixed(idx >= 2 ? 2 : 0)} ${units[idx]}`;
}

export function formatSpeed(bps: number): string {
  if (!bps || bps <= 0) return '0 B/s';
  return `${formatBytes(bps)}/s`;
}

export function formatEta(secs: number | null): string {
  if (secs === null || secs === undefined) return '—';
  if (secs === 0) return 'Done';
  if (secs > 86400 * 30) return '∞';
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = Math.floor(secs % 60);
  if (h > 0) return `${h}h ${m}m`;
  if (m > 0) return `${m}m ${s}s`;
  return `${s}s`;
}

export function sparklinePath(points: number[], width: number, height: number): string {
  if (!points || points.length < 2) return '';
  const max = Math.max(...points, 1024);
  const stepX = width / (points.length - 1);
  return points
    .map((v, i) => {
      const x = (i * stepX).toFixed(1);
      const y = (height - (v / max) * (height - 4) - 2).toFixed(1);
      return `${i === 0 ? 'M' : 'L'}${x},${y}`;
    })
    .join(' ');
}

export function sparklineAreaPath(points: number[], width: number, height: number): string {
  const line = sparklinePath(points, width, height);
  if (!line) return '';
  return `${line} L${width.toFixed(1)},${height} L0,${height} Z`;
}

export function formatRelativeAge(createdUnix: number | null, fallbackDate: string | null): string {
  let tsSec: number | null = createdUnix && createdUnix > 0 ? createdUnix : null;
  if (!tsSec && fallbackDate) {
    const parsed = Date.parse(fallbackDate);
    if (!Number.isNaN(parsed)) {
      tsSec = Math.floor(parsed / 1000);
    }
  }
  if (!tsSec) return '';
  const nowSec = Math.floor(Date.now() / 1000);
  const diff = Math.max(0, nowSec - tsSec);
  if (diff < 3600) return `${Math.max(1, Math.floor(diff / 60))}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  if (diff < 86400 * 30) return `${Math.floor(diff / 86400)}d ago`;
  if (diff < 86400 * 365) return `${Math.floor(diff / (86400 * 30))}mo ago`;
  return `${Math.floor(diff / (86400 * 365))}y ago`;
}

export function searchResultKey(item: {
  indexer_id: string;
  info_hash: string | null;
  download_url: string;
  title?: string;
}): string {
  const identity = item.info_hash?.trim() || item.download_url?.trim() || item.title?.trim() || '';
  return `${item.indexer_id}:${identity.toLowerCase()}`;
}

export function preferredSearchSource(item: {
  indexer_id: string;
  download_url: string;
  magnet_url: string | null;
}): string {
  const dl = item.download_url?.trim() ?? '';
  const mag = item.magnet_url?.trim() ?? '';
  if (item.indexer_id === 'archive_org' && dl && !dl.startsWith('magnet:')) {
    return dl;
  }
  return mag || dl;
}

export function fallbackSearchSource(
  item: { download_url: string; magnet_url: string | null },
  primary: string,
): string | null {
  const dl = item.download_url?.trim() ?? '';
  const mag = item.magnet_url?.trim() ?? '';
  const candidate = primary === dl ? mag : dl;
  return candidate && candidate !== primary ? candidate : null;
}

function parseSizeTokenToBytes(raw: string): number | null {
  const m = raw.trim().match(/^(\d+(?:\.\d+)?)\s*(b|kb|kib|mb|mib|gb|gib|tb|tib)?$/i);
  if (!m) return null;
  const val = parseFloat(m[1]);
  if (Number.isNaN(val)) return null;
  const unit = (m[2] ?? 'b').toLowerCase();
  const mult =
    unit === 'tb' || unit === 'tib'
      ? 1024 ** 4
      : unit === 'gb' || unit === 'gib'
        ? 1024 ** 3
        : unit === 'mb' || unit === 'mib'
          ? 1024 ** 2
          : unit === 'kb' || unit === 'kib'
            ? 1024
            : 1;
  return Math.floor(val * mult);
}

/**
 * Matches a search result against an inline Query DSL string supporting:
 * - `"exact phrase"`
 * - `-exclude`
 * - `size:>1.5GB` / `size:<500MB` / `min_size:1GB` / `max_size:10GB`
 * - `source:<provider>`
 * - `verified:true`
 */
export function matchesSearchRefineDsl(
  item: {
    title: string;
    indexer_id: string;
    indexer_name: string;
    sources?: string[];
    category: string | null;
    size_bytes: number;
    verified: boolean;
    uploader?: string | null;
  },
  rawQuery: string,
): boolean {
  const trimmed = rawQuery.trim();
  if (!trimmed) return true;

  const haystack = [
    item.title,
    item.indexer_name,
    item.category ?? '',
    item.uploader ?? '',
    ...(item.sources ?? []),
  ]
    .join(' ')
    .toLowerCase();

  // Extract quoted phrases first
  const tokens: string[] = [];
  const regex = /"([^"]+)"|(\S+)/g;
  let match: RegExpExecArray | null;
  while ((match = regex.exec(trimmed)) !== null) {
    if (match[1]) {
      if (!haystack.includes(match[1].toLowerCase())) return false;
    } else if (match[2]) {
      tokens.push(match[2]);
    }
  }

  for (const tok of tokens) {
    const low = tok.toLowerCase();
    if (low.startsWith('-') && low.length > 1) {
      if (haystack.includes(low.slice(1))) return false;
      continue;
    }
    if (low.startsWith('source:') && low.length > 7) {
      const target = low.slice(7);
      const srcHay = [item.indexer_id, item.indexer_name, ...(item.sources ?? [])]
        .join(' ')
        .toLowerCase();
      if (!srcHay.includes(target)) return false;
      continue;
    }
    if (low === 'verified:true' || low === 'is:verified') {
      if (!item.verified) return false;
      continue;
    }
    if (low.startsWith('size:>') || low.startsWith('min_size:')) {
      const arg = low.startsWith('size:>') ? low.slice(6) : low.slice(9);
      const minB = parseSizeTokenToBytes(arg);
      if (minB !== null && item.size_bytes < minB) return false;
      continue;
    }
    if (low.startsWith('size:<') || low.startsWith('max_size:')) {
      const arg = low.startsWith('size:<') ? low.slice(6) : low.slice(9);
      const maxB = parseSizeTokenToBytes(arg);
      if (maxB !== null && item.size_bytes > maxB) return false;
      continue;
    }
    if (!haystack.includes(low)) return false;
  }

  return true;
}

/**
 * Extracts `id` and `name` metadata from a Cardigann YAML string for display in UI lists and chips.
 */
export function extractCardigannMeta(yaml: string, index: number): { id: string; name: string } {
  const idMatch = yaml.match(/^\s*id:\s*["']?([^"'\r\n#]+)["']?/m);
  const nameMatch = yaml.match(/^\s*name:\s*["']?([^"'\r\n#]+)["']?/m);
  return {
    id: idMatch?.[1]?.trim() || `cardigann_${index + 1}`,
    name: nameMatch?.[1]?.trim() || `Cardigann #${index + 1}`,
  };
}
