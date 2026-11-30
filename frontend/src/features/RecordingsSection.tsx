import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { t } from "../i18n";
import { askConfirmation } from "../lib/confirm";
import { errorMessage, formatDateTime, formatFileSize } from "../lib/format";
import { clock } from "./MeetingRecorder";
import type { Recording } from "./MeetingRecorder";

/** Stato della nota collegata (`meeting_commands::RecordingNoteState`). */
export type RecordingNoteState = "none" | "active" | "archived" | "trash" | "missing";

export interface RecordingEntry extends Recording {
  note_title: string | null;
  note_state: RecordingNoteState;
}

interface RecordingsSectionProps {
  onOpenNote: (noteId: string) => void;
  /** Crea una nota, vi collega la registrazione e la trascrive. */
  onTranscribeInNewNote: (recording: RecordingEntry) => void;
}

const orphan = (entry: RecordingEntry) => entry.note_state === "missing" || entry.note_state === "trash";
/** Audio completo qui: si può trascrivere ed esportare. Una registrazione
 * non conclusa è quella in corso, che non va toccata. */
const ready = (entry: RecordingEntry) => entry.finished && entry.audio_available;

/**
 * Registrazioni delle riunioni salvate su questo dispositivo (ADR 0035):
 * l'audio non entra nella sincronizzazione né nei backup, quindi resta qui
 * anche quando la nota viene eliminata altrove. Da questa pagina si ritrova,
 * si trascrive in una nuova nota, si esporta o si elimina.
 */
export default function RecordingsSection({ onOpenNote, onTranscribeInNewNote }: RecordingsSectionProps) {
  const [entries, setEntries] = useState<RecordingEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  const load = useCallback(async () => {
    try {
      setEntries(await invoke<RecordingEntry[]>("recordings_overview"));
      setError(null);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const remove = async (targets: RecordingEntry[], title: string, message: string) => {
    if (targets.length === 0) return;
    const confirmed = await askConfirmation({ title, message, confirmLabel: t.recorderDelete });
    if (!confirmed) return;
    setBusy(true);
    setNotice(null);
    let deleted = 0;
    try {
      for (const target of targets) {
        await invoke("delete_recording", { id: target.id });
        deleted += 1;
      }
      setNotice(t.recordingsDeleted(deleted));
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
      await load();
      // Il pulsante premuto non c'è più: il focus resta nella pagina, così
      // Esc e la tastiera continuano a funzionare.
      rootRef.current?.focus();
    }
  };

  const exportAudio = async (target: RecordingEntry) => {
    setNotice(null);
    try {
      const name = await invoke<string | null>("export_recording", {
        id: target.id,
        title: t.recorderExportTitle,
        fileName: t.recorderFileName(formatDateTime(target.started_at)),
      });
      if (name) setNotice(t.recorderExported(name));
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const noteLine = (entry: RecordingEntry) => {
    const title = entry.note_title || t.untitled;
    switch (entry.note_state) {
      case "active":
        return t.recordingsNote(title);
      case "archived":
        return t.recordingsNoteArchived(title);
      case "trash":
        return t.recordingsNoteTrash(title);
      case "missing":
        return t.recordingsNoteMissing;
      default:
        return t.recordingsNoNote;
    }
  };

  if (entries === null) {
    return error ? (
      <p className="dialog-error" role="alert">
        {error}
      </p>
    ) : (
      <p className="data-hint" role="status">
        {t.recordingsLoading}
      </p>
    );
  }

  const total = entries.reduce((sum, entry) => sum + entry.size_bytes, 0);
  const transcribed = entries.filter((entry) => entry.finished && entry.transcribed);
  const orphans = entries.filter((entry) => entry.finished && orphan(entry));

  return (
    <div className="recordings-settings" ref={rootRef} tabIndex={-1}>
      <p className="data-hint">{t.recordingsIntro}</p>
      {entries.length === 0 ? (
        <p className="recordings-empty">{t.recordingsEmpty}</p>
      ) : (
        <>
          <p className="recordings-summary" role="status">
            {t.recordingsSummary(entries.length, formatFileSize(total))}
          </p>
          {(orphans.length > 0 || transcribed.length > 0) && (
            <div className="ai-inline-actions">
              {orphans.length > 0 && (
                <button
                  className="data-action"
                  disabled={busy}
                  onClick={() =>
                    void remove(
                      orphans,
                      t.recordingsDeleteOrphansTitle,
                      t.recordingsDeleteOrphansMessage(orphans.length),
                    )
                  }
                  type="button"
                >
                  {t.recordingsDeleteOrphans(orphans.length)}
                </button>
              )}
              {transcribed.length > 0 && (
                <button
                  className="data-action"
                  disabled={busy}
                  onClick={() =>
                    void remove(
                      transcribed,
                      t.recordingsDeleteTranscribedTitle,
                      t.recordingsDeleteTranscribedMessage(transcribed.length),
                    )
                  }
                  type="button"
                >
                  {t.recordingsDeleteTranscribed(transcribed.length)}
                </button>
              )}
            </div>
          )}
          <ul className="recordings-list">
            {entries.map((entry) => (
              <li className={orphan(entry) ? "orphan" : undefined} key={entry.id}>
                <div className="recordings-item-head">
                  <strong>{formatDateTime(entry.started_at)}</strong>
                  <span>
                    {clock(entry.duration_seconds)} · {formatFileSize(entry.size_bytes)}
                    {entry.transcribed ? ` · ${t.recorderTranscribedBadge}` : ""}
                  </span>
                </div>
                <p className="recordings-note">{noteLine(entry)}</p>
                {!entry.finished ? (
                  <p className="recordings-pending">{t.recordingsInProgress}</p>
                ) : (
                  !entry.audio_available && <p className="recordings-pending">{t.recordingsAudioPending}</p>
                )}
                <div className="ai-inline-actions">
                  {entry.note_id && (entry.note_state === "active" || entry.note_state === "archived") && (
                    <button
                      className="data-action"
                      disabled={busy}
                      onClick={() => onOpenNote(entry.note_id as string)}
                      type="button"
                    >
                      {t.recordingsOpenNote}
                    </button>
                  )}
                  <button
                    className={`data-action${orphan(entry) && !entry.transcribed ? " primary" : ""}`}
                    disabled={busy || !ready(entry)}
                    onClick={() => onTranscribeInNewNote(entry)}
                    type="button"
                  >
                    {t.recordingsTranscribeNew}
                  </button>
                  <button
                    className="data-action"
                    disabled={busy || !ready(entry)}
                    onClick={() => void exportAudio(entry)}
                    type="button"
                  >
                    {t.recorderExport}
                  </button>
                  <button
                    className="data-action destructive"
                    disabled={busy || !entry.finished}
                    onClick={() => void remove([entry], t.recorderDeleteTitle, t.recorderDeleteMessage)}
                    type="button"
                  >
                    {t.recorderDelete}
                  </button>
                </div>
              </li>
            ))}
          </ul>
        </>
      )}
      {notice && <p className="data-hint">{notice}</p>}
      {error && (
        <p className="dialog-error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
