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

export function preferredSearchSource(item: {
  indexer_id: string;
  download_url: string;
  magnet_url: string | null;
}): string {
  if (
    item.indexer_id === 'archive_org' &&
    item.download_url &&
    !item.download_url.startsWith('magnet:')
  ) {
    return item.download_url;
  }
  return item.magnet_url ?? item.download_url;
}

export function fallbackSearchSource(
  item: { download_url: string; magnet_url: string | null },
  primary: string,
): string | null {
  const candidate = primary === item.download_url ? item.magnet_url : item.download_url;
  return candidate && candidate !== primary ? candidate : null;
}
