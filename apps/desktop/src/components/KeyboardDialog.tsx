// Preferences > Keyboard: move any deck function to another key. ⇧ still
// picks deck B; the assignments are saved with the library's settings.

import { useEffect, useState } from "react";
import { assignKey, KEY_FUNCTIONS, keyLabel } from "../decks/keymap";
import { useSettings } from "../decks/hooks";
import { setHotCueGate } from "../decks/actions";
import { settings } from "../decks/settings";

export function KeyboardDialog({ onClose }: { onClose: () => void }) {
  const { keys, hotCueGate } = useSettings();
  const [listening, setListening] = useState<string | null>(null);

  useEffect(() => {
    if (!listening) return;
    // Capture phase, ahead of the deck keys and the dialog's own Escape.
    const down = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopImmediatePropagation();
      if (["Shift", "Meta", "Control", "Alt"].includes(e.key)) return;
      if (e.code !== "Escape" && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey) {
        settings.update((s) => ({ keys: assignKey(s.keys, listening, e.code) }));
      }
      setListening(null);
    };
    window.addEventListener("keydown", down, true);
    return () => window.removeEventListener("keydown", down, true);
  }, [listening]);

  return (
    <div className="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog export-dialog keyboard-dialog" role="dialog" aria-label="Keyboard">
        <h2>Keyboard</h2>
        <p className="muted">Plain keys play deck A, the same key with ⇧ deck B. Click a key, then press the new one.</p>
        <label className="dialog-check">
          <input type="checkbox" checked={hotCueGate} onChange={(e) => setHotCueGate(e.target.checked)} />
          Hot cues play only while held, when the deck is paused
        </label>
        <div className="keyboard-list">
          {KEY_FUNCTIONS.map(([fn, name]) => {
            const key = fn in keys ? keys[fn] : fn;
            return (
              <div key={fn} className="keyboard-row">
                <span>{name}</span>
                <button className={listening === fn ? "primary" : undefined} onClick={() => setListening(fn)}>
                  {listening === fn ? "Press a key…" : keyLabel(key)}
                </button>
                {fn in keys && (
                  <button className="link-button" data-tip={`Back to ${keyLabel(fn)}`} onClick={() => settings.update((s) => ({ keys: assignKey(s.keys, fn, fn) }))}>
                    Reset
                  </button>
                )}
              </div>
            );
          })}
        </div>
        <div className="dialog-buttons">
          <button onClick={() => settings.update({ keys: {} })} disabled={Object.keys(keys).length === 0}>
            Restore EXPORT keys
          </button>
          <button className="primary" onClick={onClose}>
            Done
          </button>
        </div>
      </div>
    </div>
  );
}
