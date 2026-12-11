import { useEffect, useState } from "react";
import { linkExport, type LinkExportStatus, type LinkPlayer } from "../api";

/** "Player 2 · CDJ-3000": how a device on the network is listed. */
export function playerLabel(p: LinkPlayer): string {
  const role = p.kind === "mixer" ? "Mixer" : p.kind === "computer" ? "Computer" : "Player";
  return `${role} ${p.number} · ${p.name || p.ip}`;
}

/**
 * LINK EXPORT (PRO DJ LINK): players on the same wired network browse and
 * load this library. Shows the devices seen while it's on.
 */
export function LinkExport() {
  const [status, setStatus] = useState<LinkExportStatus | null>(null);
  const [iface, setIface] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    linkExport.status().then(setStatus, () => {});
  }, []);
  const running = status?.running ?? false;
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => linkExport.status().then(setStatus, () => {}), 2000);
    return () => clearInterval(timer);
  }, [running]);

  const toggle = async () => {
    setBusy(true);
    setError(null);
    try {
      setStatus(await (running ? linkExport.stop() : linkExport.start(iface)));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const others = status?.players.filter((p) => p.kind !== "computer" || p.number !== status.device_number) ?? [];
  return (
    <div className="link-export">
      <div className="device-row">
        <label className="tree-item" title="Let Pioneer DJ players on this wired network browse and load your collection, as with rekordbox's LINK EXPORT">
          <input type="checkbox" checked={running} disabled={busy} onChange={toggle} />
          <span className="tree-name">LINK EXPORT</span>
        </label>
        {!running && (status?.interfaces.length ?? 0) > 1 && (
          <select
            value={iface ?? ""}
            onChange={(e) => setIface(e.target.value || null)}
            title="Network the players are on"
          >
            <option value="">Auto</option>
            {status?.interfaces.map((i) => (
              <option key={i.name} value={i.name}>
                {i.name} ({i.ip})
              </option>
            ))}
          </select>
        )}
      </div>
      {running && (
        <ul className="tree link-players">
          <li className="sidebar-empty">
            {status?.interface} {status?.ip}
            {status?.device_number ? ` · as device ${status.device_number}` : " · joining…"}
          </li>
          {others.length === 0 ? (
            <li className="sidebar-empty">No players seen yet.</li>
          ) : (
            others.map((p) => (
              <li key={p.number} className="sidebar-empty">
                {playerLabel(p)}
              </li>
            ))
          )}
        </ul>
      )}
      {[...(status?.warnings ?? []), ...(error ? [error] : [])].map((w) => (
        <p key={w} className="sidebar-empty link-warning">
          {w}
        </p>
      ))}
    </div>
  );
}
