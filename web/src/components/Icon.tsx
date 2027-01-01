// Jeu d'icônes unique de l'interface : tracé 24×24, trait 1.75, extrémités arrondies.
// Elles prennent la couleur du texte (`currentColor`) ; aucune dépendance.

const P = {
  chat: <path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12Z" />,
  folder: <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z" />,
  folderOpen: (
    <>
      <path d="M3 18V7a2 2 0 0 1 2-2h4l2 2h6a2 2 0 0 1 2 2v2" />
      <path d="M3.4 18.4 6 11.5A2 2 0 0 1 7.9 10H21a1 1 0 0 1 .95 1.3l-2.1 6.4a2 2 0 0 1-1.9 1.3H5.3a2 2 0 0 1-1.9-.6Z" />
    </>
  ),
  rooms: (
    <>
      <circle cx="9" cy="8" r="3" />
      <path d="M3 19a6 6 0 0 1 12 0" />
      <circle cx="17" cy="9" r="2.4" />
      <path d="M16 14.2a5 5 0 0 1 5 4.8" />
    </>
  ),
  terminal: (
    <>
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <path d="m7 9 3 3-3 3M13 15h4" />
    </>
  ),
  moon: <path d="M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5Z" />,
  sun: (
    <>
      <circle cx="12" cy="12" r="4" />
      <path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" />
    </>
  ),
  auto: (
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M12 3v18a9 9 0 0 0 0-18Z" fill="currentColor" />
    </>
  ),
  kanban: (
    <>
      <rect x="3" y="4" width="5" height="16" rx="1" />
      <rect x="10" y="4" width="5" height="10" rx="1" />
      <rect x="17" y="4" width="4" height="13" rx="1" />
    </>
  ),
  clock: (
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M12 7v5l3 2" />
    </>
  ),
  brain: (
    <>
      <path d="M9 4a3 3 0 0 0-3 3 3 3 0 0 0-2 5 3 3 0 0 0 2 5 3 3 0 0 0 6 1V4a3 3 0 0 0-3 0Z" />
      <path d="M15 4a3 3 0 0 1 3 3 3 3 0 0 1 2 5 3 3 0 0 1-2 5 3 3 0 0 1-6 1" />
    </>
  ),
  file: (
    <>
      <path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8l-5-5Z" />
      <path d="M14 3v5h5" />
    </>
  ),
  gear: (
    <>
      <circle cx="12" cy="12" r="3" />
      <path d="M19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.9.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.9 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.9.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.9-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.9V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z" />
    </>
  ),
  panel: (
    <>
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <path d="M9 4v16" />
    </>
  ),
  columns: <path d="M4 5h7v14H4zM13 5h7v14h-7zM6.5 9h2M15.5 9h2" />,
  plus: <path d="M12 5v14M5 12h14" />,
  calendar: <path d="M4 6.5h16v13H4zM4 10.5h16M8.5 4v4M15.5 4v4" />,
  mail: <path d="M3.5 6h17v12.5h-17zM4 6.5l8 6.5 8-6.5" />,
  minus: <path d="M5 12h14" />,
  search: (
    <>
      <circle cx="11" cy="11" r="6.5" />
      <path d="m20 20-4.2-4.2" />
    </>
  ),
  pin: (
    <>
      <path d="M9 4h6l-1 6 3 3H7l3-3-1-6Z" />
      <path d="M12 13v7" />
    </>
  ),
  archive: (
    <>
      <rect x="3" y="4" width="18" height="4" rx="1" />
      <path d="M5 8v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8M10 12h4" />
    </>
  ),
  matrix: <path d="M5 4v7M5 15v1M12 4v1M12 9v11M19 4v4M19 12v8M9.5 9H12M5 11h2.5M19 16h-2.5" />,
  bolt: <path d="M13 2 4 14h7l-1 8 9-12h-7z" />,
  trash: (
    <>
      <path d="M4 7h16M10 11v6M14 11v6" />
      <path d="M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3" />
    </>
  ),
  pencil: <path d="M4 20h4L19 9a2.8 2.8 0 0 0-4-4L4 16v4ZM13.5 6.5l4 4" />,
  download: <path d="M12 4v11m0 0-4-4m4 4 4-4M5 20h14" />,
  layers: <path d="m12 3 9 5-9 5-9-5 9-5ZM3 13l9 5 9-5" />,
  upload: <path d="M12 16V5m0 0-4 4m4-4 4 4M5 20h14" />,
  more: (
    <>
      <circle cx="5" cy="12" r="1.2" fill="currentColor" />
      <circle cx="12" cy="12" r="1.2" fill="currentColor" />
      <circle cx="19" cy="12" r="1.2" fill="currentColor" />
    </>
  ),
  close: <path d="m6 6 12 12M18 6 6 18" />,
  help: (
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M9.6 9.6a2.4 2.4 0 1 1 3.4 2.2c-.7.4-1 .9-1 1.6M12 17h.01" />
    </>
  ),
  info: (
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M12 11v5M12 8h.01" />
    </>
  ),
  tag: <path d="M4 4h8l8 8-8 8-8-8V4ZM8.5 8.5h.01" />,
  refresh: <path d="M20 12a8 8 0 1 1-2.6-5.9M20 4v5h-5" />,
  chevronDown: <path d="m6 9 6 6 6-6" />,
  chevronRight: <path d="m9 6 6 6-6 6" />,
  chevronLeft: <path d="m15 6-6 6 6 6" />,
  chevronUp: <path d="m6 15 6-6 6 6" />,
  check: <path d="m5 12.5 4.5 4.5L19 7.5" />,
  thumbUp: <path d="M7 11v9H4v-9h3zm0 0 4-7c1.4 0 2.2 1 2 2.4L12.500 9H18a2 2 0 0 1 2 2.4l-1.2 7A2 2 0 0 1 16.800 20H7" />,
  thumbDown: <path d="M7 13V4H4v9h3zm0 0 4 7c1.4 0 2.2-1 2-2.400L12.500 15H18a2 2 0 0 0 2-2.400l-1.2-7A2 2 0 0 0 16.800 4H7" />,
  alert: (
    <>
      <path d="M12 3.5 2.8 19.5a1 1 0 0 0 .9 1.5h16.6a1 1 0 0 0 .9-1.5L12 3.5Z" />
      <path d="M12 10v4.5M12 17.6v.1" />
    </>
  ),
  rotateLeft: <path d="M4 12a8 8 0 1 0 2.6-5.9M4 4v5h5" />,
  rotateRight: <path d="M20 12a8 8 0 1 1-2.6-5.9M20 4v5h-5" />,
  undo: <path d="M9 14 4 9l5-5M4 9h10a6 6 0 0 1 0 12h-3" />,
  redo: <path d="m15 14 5-5-5-5M20 9H10a6 6 0 0 0 0 12h3" />,
  letter: <path d="M5 7V4h14v3M12 4v16M9 20h6" />,
  resize: <path d="M14 4h6v6M20 4l-7 7M10 20H4v-6M4 20l7-7" />,
  scissors: <path d="M6 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6Zm0 12a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM8.5 7.5 20 18M8.5 16.5 20 6" />,
  play: <path d="M7 4v16l13-8L7 4Z" />,
  volume: <path d="M4 9.5v5h4l5 4v-13l-5 4H4ZM16.5 9a4.2 4.2 0 0 1 0 6M19 6.5a8 8 0 0 1 0 11" />,
  gauge: <path d="M4.5 18a9 9 0 1 1 15 0M12 14l4-5" />,
  film: <path d="M4 5h16v14H4V5Zm4 0v14m8-14v14M4 9.5h4m8 0h4m-16 5h4m8 0h4" />,
  flipH: <path d="M12 3v18M9 7 3 17h6V7Zm6 0 6 10h-6V7Z" />,
  flipV: <path d="M3 12h18M7 9l10-6v6H7Zm0 6 10 6v-6H7Z" />,
  crop: <path d="M7 3v14h14M3 7h14v14" />,
  angle: <path d="M4 19h16M4 19 17 6M12 19a8 8 0 0 0-2.4-5.6" />,
  contrast: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M12 3.5a8.5 8.5 0 0 1 0 17v-17Z" fill="currentColor" />
    </>
  ),
  shape: <path d="M4 5h10v10H4zM17 12a4.5 4.5 0 1 1-6 6" />,
  sparkle: <path d="M12 3l1.9 5.6a2.5 2.5 0 0 0 1.5 1.5L21 12l-5.6 1.9a2.5 2.5 0 0 0-1.5 1.5L12 21l-1.9-5.6a2.5 2.5 0 0 0-1.5-1.5L3 12l5.6-1.9a2.5 2.5 0 0 0 1.5-1.5L12 3Z" />,
  link: <path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1" />,
  quote: <path d="M9 7H5v6h4V7Zm0 6c0 2.5-1 4-3 4.5M19 7h-4v6h4V7Zm0 6c0 2.5-1 4-3 4.5" />,
  arrowUp: <path d="M12 19V5m0 0-6 6m6-6 6 6" />,
  speaker: (
    <>
      <path d="M4 10v4h3.5L12 18V6L7.5 10H4Z" />
      <path d="M15.5 9.2a4 4 0 0 1 0 5.6M18 7a7.5 7.5 0 0 1 0 10" />
    </>
  ),
  stop: <rect x="6.5" y="6.5" width="11" height="11" rx="2" fill="currentColor" />,
  home: <path d="M4 11 12 4l8 7v8a1 1 0 0 1-1 1h-4v-6H9v6H5a1 1 0 0 1-1-1v-8Z" />,
  shield: <path d="M12 3 5 6v5.5c0 4.2 2.9 7.6 7 9 4.1-1.4 7-4.8 7-9V6l-7-3Z" />,
  git: (
    <>
      <circle cx="6" cy="6" r="2" />
      <circle cx="6" cy="18" r="2" />
      <circle cx="18" cy="9" r="2" />
      <path d="M6 8v8M18 11c0 3-4 3-8 5" />
    </>
  ),
  repo: (
    <>
      <path d="M6 20.5a2.5 2.5 0 0 1 0-5h13V3.5H7A3 3 0 0 0 4 6.5v12a2.5 2.5 0 0 0 2 2" />
      <path d="M8 20.5h11v-5" />
    </>
  ),
  branch: (
    <>
      <circle cx="7" cy="5.5" r="2" />
      <circle cx="7" cy="18.5" r="2" />
      <circle cx="17" cy="8" r="2" />
      <path d="M7 7.5v9M17 10c0 4.5-10 2-10 6" />
    </>
  ),
  copy: (
    <>
      <rect x="9" y="9" width="11" height="11" rx="2" />
      <path d="M5 15V6a2 2 0 0 1 2-2h8" />
    </>
  ),
  menu: <path d="M4 7h16M4 12h16M4 17h16" />,
  grip: (
    <>
      <circle cx="9" cy="6" r="1.2" fill="currentColor" />
      <circle cx="15" cy="6" r="1.2" fill="currentColor" />
      <circle cx="9" cy="12" r="1.2" fill="currentColor" />
      <circle cx="15" cy="12" r="1.2" fill="currentColor" />
      <circle cx="9" cy="18" r="1.2" fill="currentColor" />
      <circle cx="15" cy="18" r="1.2" fill="currentColor" />
    </>
  ),
  sliders: <path d="M4 7h9M17 7h3M4 17h3M11 17h9M13 5v4M7 15v4" />,
  mic: <path d="M12 3a3 3 0 0 0-3 3v6a3 3 0 0 0 6 0V6a3 3 0 0 0-3-3Zm-6 9a6 6 0 0 0 12 0m-6 6v3" />,
  wave: <path d="M4 10v4M8 6.5v11M12 3.5v17M16 6.5v11M20 10v4" />,
  screen: <path d="M3 5h18v11H3zM9 20h6M12 16v4" />,
  camera: <path d="M4 8h3l1.5-2h7L17 8h3v11H4zM12 17a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7z" />,
  paperclip: <path d="m21 11.5-8.6 8.6a5 5 0 0 1-7.1-7.1l8.6-8.6a3.3 3.3 0 0 1 4.7 4.7l-8.6 8.6a1.7 1.7 0 0 1-2.4-2.4l7.9-7.9" />,
  expand: <path d="M14 4h6v6M10 20H4v-6M20 4l-7 7M4 20l7-7" />,
  collapse: <path d="M20 10h-6V4M4 14h6v6M14 10l7-7M3 21l7-7" />,
  panelRight: (
    <>
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <path d="M15 4v16" />
    </>
  ),
  // Oracle : un arc-en-ciel (la messagère qui porte les nouvelles).
  // L'Oracle : un cookie entamé, celui qu'elle offre dans sa cuisine.
  oracle: (
    <>
      <path d="M13 3.1A9 9 0 1 0 20.9 11a3.4 3.4 0 0 1-4.3-3.6A3.6 3.6 0 0 1 13 3.1Z" />
      <path d="M8.5 9h.01M8 14.5h.01M13 12.5h.01M13.5 17h.01" strokeWidth="2.4" />
    </>
  ),
  tool: <path d="M14.7 6.3a4 4 0 0 0 5 5L11 20a2.1 2.1 0 0 1-3-3l8.7-8.7ZM14.7 6.3l3-3" />,
  // Artefact : deux feuilles décalées et un losange (un livrable, versionné).
  artifact: (
    <>
      <path d="M8 3h8l4 4v10a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Z" />
      <path d="M6 7H5a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2v-1" />
      <path d="m13 8.5 2.5 2.5-2.5 2.5-2.5-2.5 2.5-2.5Z" />
    </>
  ),
  globe: (
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18" />
    </>
  ),
  image: (
    <>
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <circle cx="9" cy="10" r="1.75" />
      <path d="m21 16-5-5-9 9" />
    </>
  ),
  video: (
    <>
      <rect x="3" y="5" width="18" height="14" rx="2" />
      <path d="m10 9.5 5 2.5-5 2.5z" />
    </>
  ),
  code: <path d="m8 7-5 5 5 5M16 7l5 5-5 5M14 4l-4 16" />,
  text: <path d="M5 6h14M5 10h14M5 14h10M5 18h7" />,
  user: (
    <>
      <circle cx="12" cy="8" r="3.5" />
      <path d="M5 20a7 7 0 0 1 14 0" />
    </>
  ),
};

export type IconName = keyof typeof P;

export function Icon({ name, size = 18, className = "" }: { name: IconName; size?: number; className?: string }) {
  return (
    <svg
      className={`ico ${className}`.trim()}
      viewBox="0 0 24 24"
      width={size}
      height={size}
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      {P[name]}
    </svg>
  );
}

/** Le signe de neo (public/mark.svg, dessiné par scripts/brand/build.mjs) : un « n » en LED dont le jambage tombe. */
export function Mark({ size = 18 }: { size?: number }) {
  // eslint-disable-next-line @next/next/no-img-element
  return <img className="mark" src="/mark.svg" width={size} height={size} alt="" aria-hidden="true" />;
}

/** La mascotte, un petit écran de LED (public/mascot/*.svg) : ses états suivent ceux de l'agent. Les animations respectent prefers-reduced-motion. */
export type MascotState = "idle" | "thinking" | "working" | "error" | "success" | "waiting" | "tired" | "sleeping";
export function Mascot({ state = "idle", width = 160, className = "" }: { state?: MascotState; width?: number; className?: string }) {
  // eslint-disable-next-line @next/next/no-img-element
  return <img className={`mascot ${className}`.trim()} src={`/mascot/${state}.svg`} width={width} height={Math.round((width * 240) / 300)} alt="" aria-hidden="true" />;
}
