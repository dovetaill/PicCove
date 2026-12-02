// This module is also embedded in the standalone album share. Keep it valid JavaScript.
export function formatDuration(ms = NaN) {
  if (!Number.isFinite(ms) || ms < 0) return '';
  const seconds = Math.floor(ms / 1000);
  const hours = Math.floor(seconds / 3600);
  const clock = [Math.floor(seconds / 60) % 60, seconds % 60]
    .map(part => String(part).padStart(2, '0')).join(':');
  return hours ? `${hours}:${clock}` : clock;
}
