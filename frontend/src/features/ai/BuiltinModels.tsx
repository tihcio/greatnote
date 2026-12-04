import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { t } from "../../i18n";
import { askConfirmation } from "../../lib/confirm";
import { errorMessage, formatDateTime, formatFileSize } from "../../lib/format";
import HubSearch, { FitBadge } from "./HubSearch";
import {
  MODEL_DOWNLOAD_FINISHED_EVENT,
  MODEL_DOWNLOAD_PROGRESS_EVENT,
  MODEL_UPDATES_EVENT,
  aiApi,
} from "./aiApi";
import type {
  AiSettings,
  BuiltinCatalog,
  BuiltinModel,
  BuiltinRole,
  ModelDownloadFinished,
  ModelDownloadProgress,
  ModelUpdate,
  ModelUpdateStatus,
} from "./aiApi";

interface BuiltinModelsProps {
  draft: AiSettings;
  patch: (value: Partial<AiSettings>) => void;
}

type ModelField = "chat_model" | "embedding_model" | "vision_model" | "audio_model";

const ROLES: { role: BuiltinRole; field: ModelField; optional: boolean }[] = [
  { role: "chat", field: "chat_model", optional: false },
  { role: "embedding", field: "embedding_model", optional: true },
  { role: "vision", field: "vision_model", optional: true },
  { role: "audio", field: "audio_model", optional: true },
];

function roleLabel(role: BuiltinRole): string {
  if (role === "chat") return t.aiBuiltinRoleChat;
  if (role === "embedding") return t.aiBuiltinRoleEmbedding;
  if (role === "audio") return t.aiBuiltinRoleAudio;
  return t.aiBuiltinRoleVision;
}

function roleHint(role: BuiltinRole): string {
  if (role === "chat") return t.aiBuiltinRoleChatHint;
  if (role === "embedding") return t.aiBuiltinRoleEmbeddingHint;
  if (role === "audio") return t.aiBuiltinRoleAudioHint;
  return t.aiBuiltinRoleVisionHint;
}

/** Modello da proporre per un ruolo: il consigliato se scaricato, altrimenti
 *  il primo scaricato. */
function proposal(models: BuiltinModel[], role: BuiltinRole): BuiltinModel | undefined {
  const installed = models.filter((model) => model.role === role && model.installed);
  return installed.find((model) => model.recommended) ?? installed[0];
}

/**
 * Motore AI integrato (ADR 0020): per chat, contesto (embedding) e visione
 * mostra i modelli del catalogo con dimensione, memoria e licenza; si
 * scaricano con conferma, avanzamento e interruzione, e si scelgono con i
 * pulsanti di opzione (salvati con le altre impostazioni).
 */
export default function BuiltinModels({ draft, patch }: BuiltinModelsProps) {
  const [catalog, setCatalog] = useState<BuiltinCatalog | null>(null);
  const [progress, setProgress] = useState<Record<string, ModelDownloadProgress>>({});
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** Modelli scaricati dall'ultimo aggiornamento del catalogo. */
  const justDownloaded = useRef<Set<string>>(new Set());
  /** Ruolo per cui è aperta la ricerca su Hugging Face. */
  const [hubRole, setHubRole] = useState<BuiltinRole | null>(null);
  /** Nuove versioni dei modelli installati (ADR 0039). */
  const [updates, setUpdates] = useState<ModelUpdateStatus | null>(null);

  const forget = useCallback((modelId: string) => {
    setProgress((current) => {
      const next = { ...current };
      delete next[modelId];
      return next;
    });
  }, []);

  const load = useCallback(async () => {
    try {
      setCatalog(await aiApi.builtinCatalog());
    } catch (cause) {
      setError(errorMessage(cause));
    }
  }, []);

  useEffect(() => {
    void load();
    void aiApi
      .modelUpdates()
      .then(setUpdates)
      .catch(() => setUpdates(null));
    const stops: (() => void)[] = [];
    let cancelled = false;
    const keep = (registration: Promise<() => void>) =>
      void registration.then((stop) => (cancelled ? stop() : stops.push(stop)));
    keep(
      listen<ModelDownloadProgress>(MODEL_DOWNLOAD_PROGRESS_EVENT, (event) =>
        setProgress((current) => ({ ...current, [event.payload.model_id]: event.payload })),
      ),
    );
    keep(
      listen<ModelDownloadFinished>(MODEL_DOWNLOAD_FINISHED_EVENT, (event) => {
        const result = event.payload;
        forget(result.model_id);
        if (result.error) setError(result.error);
        else if (!result.cancelled) justDownloaded.current.add(result.model_id);
        void load();
      }),
    );
    keep(listen<ModelUpdateStatus>(MODEL_UPDATES_EVENT, (event) => setUpdates(event.payload)));
    return () => {
      cancelled = true;
      stops.forEach((stop) => stop());
    };
  }, [forget, load]);

  // Propone un modello scaricato per la chat se manca, per contesto e
  // visione appena ne viene scaricato uno (lasciandoli vuoti se l'utente ha
  // scelto "Nessuno"), e sostituisce i nomi rimasti da un altro provider.
  useEffect(() => {
    if (!catalog) return;
    const known = new Set(catalog.models.map((model) => model.id));
    const fresh = justDownloaded.current;
    justDownloaded.current = new Set();
    const proposed: Partial<AiSettings> = {};
    for (const { role, field, optional } of ROLES) {
      const current = draft[field];
      if (current && known.has(current)) continue;
      const model = proposal(catalog.models, role);
      const wanted = current !== "" || !optional || (model !== undefined && fresh.has(model.id));
      if (wanted && (model?.id ?? "") !== current) proposed[field] = model?.id ?? "";
    }
    if (Object.keys(proposed).length > 0) patch(proposed);
    // Solo quando cambia il catalogo (modello scaricato o eliminato).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [catalog]);

  const run = async (action: () => Promise<void>) => {
    setError(null);
    setMessage(null);
    try {
      await action();
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const startDownloads = async (models: BuiltinModel[]) => {
    for (const model of models) {
      setProgress((current) => ({
        ...current,
        [model.id]: { model_id: model.id, done: model.size_bytes - model.missing_bytes, total: model.size_bytes },
      }));
      try {
        await aiApi.downloadBuiltinModel(model.id);
      } catch (cause) {
        forget(model.id);
        throw cause;
      }
    }
  };

  const download = (model: BuiltinModel) =>
    run(async () => {
      const confirmed = await askConfirmation({
        title: t.aiBuiltinDownloadConfirmTitle,
        message: t.aiBuiltinDownloadConfirm(model.name, formatFileSize(model.missing_bytes)),
        confirmLabel: t.aiBuiltinDownload,
      });
      if (confirmed) await startDownloads([model]);
    });

  const downloadRecommended = (models: BuiltinModel[]) =>
    run(async () => {
      const total = models.reduce((sum, model) => sum + model.missing_bytes, 0);
      const confirmed = await askConfirmation({
        title: t.aiBuiltinDownloadConfirmTitle,
        message: t.aiBuiltinDownloadAllConfirm(
          models.map((model) => model.name).join(", "),
          formatFileSize(total),
        ),
        confirmLabel: t.aiBuiltinDownload,
      });
      if (confirmed) await startDownloads(models);
    });

  const installUpdate = (model: BuiltinModel, update: ModelUpdate) =>
    run(async () => {
      const confirmed = await askConfirmation({
        title: t.modelUpdatePromptTitle(1),
        message: t.modelUpdatePrompt(update.name, formatFileSize(update.download_bytes), update.curated),
        confirmLabel: t.modelUpdatePromptInstall,
        cancelLabel: t.cancel,
      });
      if (!confirmed) return;
      setProgress((current) => ({
        ...current,
        [model.id]: {
          model_id: model.id,
          done: Math.max(0, model.size_bytes - update.download_bytes),
          total: model.size_bytes,
        },
      }));
      try {
        await aiApi.installModelUpdate(model.id);
      } catch (cause) {
        forget(model.id);
        throw cause;
      }
    });

  const checkUpdates = () =>
    run(async () => {
      setUpdates((current) => (current ? { ...current, checking: true } : current));
      const status = await aiApi.checkModelUpdates();
      setUpdates(status);
      if (status && status.updates.length === 0) setMessage(t.modelUpdatesNone);
    });

  const setAutomaticCheck = (enabled: boolean) =>
    run(async () => setUpdates(await aiApi.setModelUpdateCheck(enabled)));

  const remove = (model: BuiltinModel) =>
    run(async () => {
      const confirmed = await askConfirmation({
        title: t.aiBuiltinDelete,
        message: t.aiBuiltinDeleteConfirm(model.name),
        confirmLabel: t.aiBuiltinDelete,
        destructive: true,
      });
      if (!confirmed) return;
      setCatalog(await aiApi.deleteBuiltinModel(model.id));
      setMessage(t.aiBuiltinDeleted(model.name));
    });

  if (!catalog) {
    return (
      <fieldset>
        <legend>{t.aiBuiltinTitle}</legend>
        {error ? (
          <p className="dialog-error" role="alert">
            {error}
          </p>
        ) : (
          <p className="data-hint">{t.aiLoading}</p>
        )}
      </fieldset>
    );
  }

  const missingRecommended = catalog.models.filter(
    (model) => model.recommended && !model.installed && !model.downloading && !progress[model.id],
  );
  const nothingInstalled = !catalog.models.some((model) => model.installed);

  return (
    <fieldset>
      <legend>{t.aiBuiltinTitle}</legend>
      <p className="data-hint">{t.aiBuiltinIntro}</p>
      <p className="data-hint">
        {t.aiBuiltinHardware(
          catalog.hardware.ram_bytes ? formatFileSize(catalog.hardware.ram_bytes) : null,
          catalog.hardware.gpus.map((gpu) =>
            t.aiBuiltinGpu(gpu.name, formatFileSize(gpu.memory_bytes), gpu.dedicated),
          ),
        )}
      </p>
      {!catalog.engine_available && (
        <p className="dialog-error" role="alert">
          {t.aiBuiltinEngineMissing}
        </p>
      )}
      {catalog.engine_available && nothingInstalled && missingRecommended.length > 0 && (
        <div className="ai-builtin-suggest">
          <span>
            {t.aiBuiltinSuggest(
              formatFileSize(missingRecommended.reduce((sum, model) => sum + model.missing_bytes, 0)),
            )}
          </span>
          <button className="data-action primary" onClick={() => void downloadRecommended(missingRecommended)} type="button">
            {t.aiBuiltinDownloadRecommended}
          </button>
        </div>
      )}
      {ROLES.map(({ role, field, optional }) => (
        <div aria-label={roleLabel(role)} className="ai-builtin-group" key={role} role="radiogroup">
          <h4>{roleLabel(role)}</h4>
          <p className="data-hint">{roleHint(role)}</p>
          {role === "audio" && !catalog.whisper_available && (
            <p className="data-hint" role="status">
              {t.aiBuiltinWhisperMissing}
            </p>
          )}
          {catalog.models
            .filter((model) => model.role === role)
            .map((model) => {
              const current = progress[model.id];
              const downloading = Boolean(current) || model.downloading;
              const percent = current && current.total > 0 ? Math.floor((current.done / current.total) * 100) : 0;
              const update = model.installed
                ? updates?.updates.find((candidate) => candidate.model_id === model.id)
                : undefined;
              return (
                <div className="ai-builtin-model" key={model.id}>
                  <label className="checkbox-field">
                    <input
                      checked={draft[field] === model.id}
                      disabled={!model.installed}
                      name={`builtin-${role}`}
                      onChange={() => patch({ [field]: model.id } as Partial<AiSettings>)}
                      type="radio"
                    />
                    <span>
                      <strong>{model.name}</strong>
                      {model.recommended && <span className="ai-badge">{t.aiBuiltinRecommended}</span>}
                      {!model.curated && <span className="ai-badge">{t.aiBuiltinFromHub}</span>}
                      {update && !downloading && <span className="ai-badge">{t.modelUpdateBadge}</span>}
                      <small className="data-hint ai-builtin-meta">
                        {t.aiBuiltinMeta(formatFileSize(model.size_bytes), model.memory_gb, model.license)}
                      </small>
                      <small className="data-hint ai-builtin-meta">
                        <FitBadge fit={model.fit} />
                      </small>
                      <small className="data-hint ai-builtin-meta">
                        {model.curated ? t.aiBuiltinDescription(model.id) : t.aiBuiltinHubDescription(model.repo ?? "")}
                      </small>
                    </span>
                  </label>
                  <div className="ai-inline-actions">
                    {downloading ? (
                      <>
                        <progress aria-label={model.name} max={100} value={percent} />
                        <span className="data-hint" role="status">
                          {t.aiBuiltinDownloading(percent)}
                        </span>
                        <button
                          className="data-action"
                          onClick={() => void run(() => aiApi.cancelBuiltinDownload(model.id))}
                          type="button"
                        >
                          {t.aiBuiltinCancel}
                        </button>
                      </>
                    ) : model.installed ? (
                      <>
                        {update && (
                          <button
                            className="data-action primary"
                            disabled={!catalog.engine_available}
                            onClick={() => void installUpdate(model, update)}
                            type="button"
                          >
                            {t.modelUpdateInstall(formatFileSize(update.download_bytes))}
                          </button>
                        )}
                        <button className="data-action destructive" onClick={() => void remove(model)} type="button">
                          {t.aiBuiltinDelete}
                        </button>
                      </>
                    ) : (
                      <>
                        <button
                          className="data-action"
                          disabled={!catalog.engine_available}
                          onClick={() => void download(model)}
                          type="button"
                        >
                          {t.aiBuiltinDownloadSize(formatFileSize(model.missing_bytes))}
                        </button>
                        {/* Un modello di Hugging Face non finito si può togliere dall'elenco. */}
                        {!model.curated && (
                          <button className="data-action destructive" onClick={() => void remove(model)} type="button">
                            {t.aiBuiltinDelete}
                          </button>
                        )}
                      </>
                    )}
                  </div>
                </div>
              );
            })}
          {optional && (
            <label className="checkbox-field">
              <input
                checked={!draft[field]}
                name={`builtin-${role}`}
                onChange={() => patch({ [field]: "" } as Partial<AiSettings>)}
                type="radio"
              />
              <span>{t.aiBuiltinNone}</span>
            </label>
          )}
          {hubRole === role ? (
            <HubSearch
              engineAvailable={catalog.engine_available}
              knownIds={new Set(catalog.models.map((model) => model.id))}
              onClose={() => setHubRole(null)}
              onDownloadStarted={(modelId, total) => {
                setProgress((current) => ({ ...current, [modelId]: { model_id: modelId, done: 0, total } }));
                void load();
              }}
              role={role}
              roleLabel={roleLabel(role)}
            />
          ) : (
            <button className="data-action ai-hub-open" onClick={() => setHubRole(role)} type="button">
              {t.aiBuiltinHubOpen}
            </button>
          )}
        </div>
      ))}
      <p className="data-hint">{t.aiBuiltinStorage(formatFileSize(catalog.used_bytes), catalog.models_directory)}</p>
      {updates && (
        <div className="ai-builtin-group" aria-label={t.modelUpdatesTitle} role="group">
          <h4>{t.modelUpdatesTitle}</h4>
          <label className="checkbox-field">
            <input
              checked={updates.check_automatically}
              onChange={(event) => void setAutomaticCheck(event.target.checked)}
              type="checkbox"
            />
            <span>{t.modelUpdatesAuto}</span>
          </label>
          <p className="data-hint">{t.modelUpdatesAutoHint}</p>
          <div className="ai-inline-actions">
            <button
              className="data-action"
              disabled={updates.checking || !catalog.models.some((model) => model.installed)}
              onClick={() => void checkUpdates()}
              type="button"
            >
              {t.modelUpdatesCheck}
            </button>
            <span className="data-hint" role="status">
              {updates.checking
                ? t.modelUpdatesChecking
                : updates.last_check_at
                  ? t.modelUpdatesLastCheck(formatDateTime(updates.last_check_at))
                  : ""}
            </span>
          </div>
        </div>
      )}
      {message && (
        <p className="data-hint" role="status">
          {message}
        </p>
      )}
      {error && (
        <p className="dialog-error" role="alert">
          {error}
        </p>
      )}
    </fieldset>
  );
}
