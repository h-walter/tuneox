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

export const ImportIcon = () => (
  <svg {...props}>
    <path d="M12 4v11M7 10l5 5 5-5M5 15v4h14v-4" />
  </svg>
);
