/** A level's height on a meter: −48 dBFS at the bottom to 0 dBFS at the top. */
export function meterFill(level: number): number {
  if (level <= 0) return 0;
  const db = 20 * Math.log10(level);
  return Math.max(0, Math.min(1, (db + 48) / 48));
}
