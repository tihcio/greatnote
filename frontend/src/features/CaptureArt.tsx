/**
 * Illustrazioni originali dei pulsanti «Cattura» della Home mobile: piccole
 * scene a due toni, colorate dal CSS (`--art-main`, `--art-soft`). Sono
 * decorative: il nome dell'azione è nel testo del pulsante.
 */
export type CaptureArtKind = "task" | "record" | "event" | "web" | "idea";

export default function CaptureArt({ kind }: { kind: CaptureArtKind }) {
  return (
    <svg aria-hidden="true" className={`capture-art capture-art-${kind}`} focusable="false" viewBox="0 0 48 48">
      {kind === "task" && (
        <>
          <rect className="soft" height="34" rx="7" width="30" x="11" y="8" />
          <rect className="paper" height="30" rx="6" width="26" x="7" y="11" />
          <rect className="main" height="7" rx="2" width="7" x="11" y="16" />
          <path className="tick" d="M12.6 19.4l1.7 1.7 3.2-3.4" />
          <path className="line" d="M21.5 19.5h8" />
          <rect className="outline" height="7" rx="2" width="7" x="11" y="28" />
          <path className="line faint" d="M21.5 31.5h6" />
        </>
      )}
      {kind === "record" && (
        <>
          <circle className="soft" cx="24" cy="24" r="18" />
          <path className="wave" d="M6 24h3M11 20v8M15 17v14M33 17v14M37 20v8M42 24h-3" />
          <rect className="main" height="19" rx="6" width="12" x="18" y="10" />
          <path className="stand" d="M14.5 23.5a9.5 9.5 0 0 0 19 0M24 33v5M19.5 38h9" />
          <circle className="dot" cx="24" cy="17" r="2" />
        </>
      )}
      {kind === "event" && (
        <>
          <rect className="soft" height="30" rx="7" width="32" x="12" y="12" transform="rotate(8 28 27)" />
          <rect className="paper" height="30" rx="6" width="32" x="6" y="10" />
          <path className="main-fill" d="M6 16a6 6 0 0 1 6-6h20a6 6 0 0 1 6 6v3H6Z" />
          <path className="ring" d="M14 7v6M30 7v6" />
          <circle className="main" cx="27" cy="30" r="5" />
          <path className="line faint" d="M11 25h8M11 31h6" />
        </>
      )}
      {kind === "web" && (
        <>
          <circle className="soft" cx="31" cy="29" r="13" />
          <rect className="paper" height="28" rx="5" width="34" x="5" y="9" />
          <path className="main-fill" d="M5 14a5 5 0 0 1 5-5h24a5 5 0 0 1 5 5v2H5Z" />
          <circle className="dot light" cx="9.5" cy="12.5" r="1.3" />
          <circle className="dot light" cx="13.5" cy="12.5" r="1.3" />
          <path className="line" d="M10 22h14M10 27h10" />
          <circle className="outline" cx="32" cy="30" r="7" />
          <path className="outline" d="M25 30h14M32 23c-3 4-3 10 0 14M32 23c3 4 3 10 0 14" />
        </>
      )}
      {kind === "idea" && (
        <>
          <circle className="soft" cx="22" cy="22" r="14" />
          <path className="main" d="M22 9a10 10 0 0 0-6 18v4h12v-4a10 10 0 0 0-6-18Z" />
          <path className="line light" d="M19 35h6M20 38.5h4" />
          <path className="spark" d="M22 2.5v3M36.5 8.5l-2.2 2.2M7.5 8.5l2.2 2.2M41 22h-3M3 22h3" />
        </>
      )}
    </svg>
  );
}
