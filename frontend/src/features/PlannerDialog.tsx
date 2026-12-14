import { useEffect, useRef } from "react";
import type { ReactNode } from "react";
import { t } from "../i18n";

interface PlannerDialogProps {
  title: string;
  mark: string;
  busy?: boolean;
  /** Senza intestazione: il contenuto disegna la propria (titolo e chiusura). */
  headless?: boolean;
  /** Il focus iniziale va al primo pulsante anche se c'è un campo (su mobile
   * un campo con il focus apre la tastiera). */
  focusButton?: boolean;
  /** Dialog breve (una domanda, un campo): su mobile resta un riquadro
   * sopra la pagina invece di occupare tutto lo schermo. */
  compact?: boolean;
  /** Esc (e il tasto Indietro di Android) fa questo invece di chiudere. */
  onEscape?: () => void;
  onClose: () => void;
  children: ReactNode;
}

/** Dialog modale accessibile: Esc e clic sullo sfondo chiudono, il focus va
 * al primo campo e torna all'elemento precedente alla chiusura. */
export default function PlannerDialog({
  title,
  mark,
  busy,
  headless,
  focusButton,
  compact,
  onEscape,
  onClose,
  children,
}: PlannerDialogProps) {
  const dialog = useRef<HTMLElement>(null);
  const titleId = useRef(`planner-dialog-${Math.random().toString(36).slice(2)}`);

  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const first = focusButton
      ? dialog.current?.querySelector<HTMLElement>("button")
      : (dialog.current?.querySelector<HTMLElement>("input, textarea, select") ??
        dialog.current?.querySelector<HTMLElement>("button"));
    first?.focus();
    return () => previous?.focus();
    // Solo all'apertura.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const close = () => {
    if (!busy) onClose();
  };

  return (
    <div
      className={`dialog-backdrop${compact ? " compact-backdrop" : ""}`}
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <section
        aria-busy={busy}
        aria-label={headless ? title : undefined}
        aria-labelledby={headless ? undefined : titleId.current}
        aria-modal="true"
        className="organization-dialog planner-dialog"
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            if (onEscape) {
              if (!busy) onEscape();
            } else close();
          }
        }}
        ref={dialog}
        role="dialog"
      >
        {!headless && (
          <header className="organization-dialog-header">
            <div className="dialog-mark" aria-hidden="true">
              {mark}
            </div>
            <div>
              <h2 id={titleId.current}>{title}</h2>
            </div>
            <button
              aria-label={t.close}
              className="dialog-close-button"
              disabled={busy}
              onClick={close}
              type="button"
            >
              ×
            </button>
          </header>
        )}
        {children}
      </section>
    </div>
  );
}
