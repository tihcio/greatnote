import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { t } from "../../i18n";
import { askConfirmation } from "../../lib/confirm";
import { errorMessage, formatFileSize } from "../../lib/format";
import { MODEL_DOWNLOAD_FINISHED_EVENT, MODEL_UPDATES_EVENT, aiApi } from "./aiApi";
import type { ModelDownloadFinished, ModelUpdate, ModelUpdateStatus } from "./aiApi";

interface ModelUpdatePromptProps {
  onNotice: (message: string) => void;
  onError: (message: string) => void;
}

/**
 * Quando il controllo in background trova nuove versioni dei modelli
 * installati (ADR 0039) chiede se installarle. «Non ora» non la ripropone
 * più: resta installabile da Impostazioni › AI. Niente viene scaricato senza
 * conferma.
 */
export default function ModelUpdatePrompt({ onNotice, onError }: ModelUpdatePromptProps) {
  /** Versioni già chieste in questa sessione (`id@revisione`). */
  const asked = useRef<Set<string>>(new Set());
  /** Aggiornamenti avviati da qui, per segnalarne l'esito. */
  const started = useRef<Map<string, string>>(new Map());
  const callbacks = useRef({ onNotice, onError });
  callbacks.current = { onNotice, onError };

  useEffect(() => {
    let cancelled = false;
    const stops: (() => void)[] = [];
    const keep = (registration: Promise<() => void>) =>
      void registration.then((stop) => (cancelled ? stop() : stops.push(stop)));

    const ask = async (status: ModelUpdateStatus) => {
      if (status.checking) return;
      const fresh = status.updates.filter(
        (update) => !update.dismissed && !asked.current.has(`${update.model_id}@${update.revision}`),
      );
      if (fresh.length === 0) return;
      fresh.forEach((update) => asked.current.add(`${update.model_id}@${update.revision}`));
      const confirmed = await askConfirmation({
        title: t.modelUpdatePromptTitle(fresh.length),
        message: t.modelUpdatePrompt(
          fresh.map((update) => update.name).join(", "),
          formatFileSize(fresh.reduce((sum, update) => sum + update.download_bytes, 0)),
          fresh.some((update) => update.curated),
        ),
        confirmLabel: t.modelUpdatePromptInstall,
        cancelLabel: t.modelUpdatePromptLater,
      });
      for (const update of fresh) await (confirmed ? install(update) : dismiss(update));
    };

    const install = async (update: ModelUpdate) => {
      try {
        started.current.set(update.model_id, update.name);
        await aiApi.installModelUpdate(update.model_id);
        callbacks.current.onNotice(t.modelUpdateStarted(update.name));
      } catch (cause) {
        started.current.delete(update.model_id);
        callbacks.current.onError(errorMessage(cause));
      }
    };

    const dismiss = async (update: ModelUpdate) => {
      try {
        await aiApi.dismissModelUpdate(update.model_id);
      } catch (cause) {
        callbacks.current.onError(errorMessage(cause));
      }
    };

    keep(listen<ModelUpdateStatus>(MODEL_UPDATES_EVENT, (event) => void ask(event.payload)));
    keep(
      listen<ModelDownloadFinished>(MODEL_DOWNLOAD_FINISHED_EVENT, (event) => {
        const name = started.current.get(event.payload.model_id);
        if (!name) return;
        started.current.delete(event.payload.model_id);
        if (event.payload.error) callbacks.current.onError(t.modelUpdateFailed(name, event.payload.error));
        else if (!event.payload.cancelled) callbacks.current.onNotice(t.modelUpdateDone(name));
      }),
    );
    return () => {
      cancelled = true;
      stops.forEach((stop) => stop());
    };
  }, []);

  return null;
}
