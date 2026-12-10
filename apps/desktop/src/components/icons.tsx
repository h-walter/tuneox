// Small line icons for buttons that have no room for words. They take the
// button's text colour.

const props = {
  width: 16,
  height: 16,
  viewBox: "0 0 24 24",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.8,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  "aria-hidden": true,
};

export const PlusIcon = () => (
  <svg {...props}>
    <path d="M12 5v14M5 12h14" />
  </svg>
);

/** Something leaving the Mac (export to a stick). */
export const ExportIcon = () => (
  <svg {...props}>
    <path d="M12 15V4M7 9l5-5 5 5M5 15v4h14v-4" />
  </svg>
);

/** Something coming in (import from rekordbox). */
/** A clock with an arrow round it: library backups. */
export const BackupIcon = () => (
  <svg {...props}>
    <path d="M4 12a8 8 0 1 0 2.3-5.6M4 4v4h4M12 8v4l3 2" />
  </svg>
);

export const SpeakerIcon = () => (
  <svg {...props}>
    <path d="M4 9v6h4l5 4V5L8 9H4zM16 9a4 4 0 0 1 0 6M18.5 6.5a7.5 7.5 0 0 1 0 11" />
  </svg>
);

export const KeyboardIcon = () => (
  <svg {...props}>
    <path d="M3 7h18v10H3zM7 10h.01M11 10h.01M15 10h.01M8 14h8" />
  </svg>
);

export const ImportIcon = () => (
  <svg {...props}>
    <path d="M12 4v11M7 10l5 5 5-5M5 15v4h14v-4" />
  </svg>
);
