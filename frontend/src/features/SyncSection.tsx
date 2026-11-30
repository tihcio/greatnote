import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isMobile } from "../app/platform";
import { t } from "../i18n";
import { askConfirmation } from "../lib/confirm";
import { errorMessage, formatDateTime } from "../lib/format";

export type SyncTransport = "folder" | "dropbox";

export interface SyncSettings {
  enabled: boolean;
  transport: SyncTransport;
  folder: string;
  dropbox_account: string;
  device_name: string;
  /** Cifrare la libreria con una passphrase (nuova o da convertire). */
  encrypted: boolean;
}

export interface SyncConflict {
  id: string;
  entity: string;
  entity_key: string;
  title: string;
  from_device: string;
  created_at: string;
}

export interface SyncView {
  settings: SyncSettings;
  device_id: string | null;
  last_sync_at: string | null;
  last_error: string | null;
  pending_changes: number;
  missing_attachments: number;
  devices: {
    device_id: string;
    name: string;
    applied_seq: number;
    last_seen_at: string | null;
    this_device: boolean;
  }[];
  conflicts: SyncConflict[];
  /** Nome usato se `settings.device_name` è vuoto (nome host). */
  default_device_name: string;
  /** La libreria in uso è cifrata. */
  encrypted: boolean;
  /** L'ultima sincronizzazione aspetta la passphrase. */
  passphrase_required: boolean;
  running: boolean;
  /** Questa versione include il collegamento a Dropbox. */
  dropbox_available: boolean;
  connecting: boolean;
  /** Avanzamento della sincronizzazione in corso. */
  progress: SyncProgress | null;
}

export type SyncPhase = "reading" | "applying" | "sending" | "attachments" | "recordings";

/** Fase e conteggi; `total` 0 se non è noto (lettura). */
export interface SyncProgress {
  phase: SyncPhase;
  done: number;
  total: number;
}

export const SYNC_FINISHED_EVENT = "sync-finished";
export const SYNC_PROGRESS_EVENT = "sync-progress";

/** Testo dell'avanzamento, per l'indicatore e le impostazioni. */
export function syncProgressLabel(progress: SyncProgress): string {
  switch (progress.phase) {
    case "reading":
      return t.syncProgressReading(progress.done);
    case "applying":
      return t.syncProgressApplying(progress.done, progress.total);
    case "sending":
      return t.syncProgressSending(Math.min(progress.done + 1, progress.total), progress.total);
    case "attachments":
      return t.syncProgressAttachments(Math.min(progress.done + 1, progress.total), progress.total);
    case "recordings":
      return t.syncProgressRecordings(Math.min(progress.done + 1, progress.total), progress.total);
  }
}

/** Lunghezza minima della passphrase (come in `sync/crypto.rs`). */
const MIN_SYNC_PASSPHRASE = 12;

interface PassphraseFormProps {
  /** Passphrase nuova: chiesta due volte. */
  confirm: boolean;
  submitLabel: string;
  busy: boolean;
  onSubmit: (passphrase: string) => void;
  onCancel?: () => void;
}

/** Passphrase della sincronizzazione: mai salvata, passa solo al backend. */
function PassphraseForm({ confirm, submitLabel, busy, onSubmit, onCancel }: PassphraseFormProps) {
  const [passphrase, setPassphrase] = useState("");
  const [repeat, setRepeat] = useState("");
  const problem =
    confirm && passphrase.trim().length < MIN_SYNC_PASSPHRASE
      ? t.syncPassphraseTooShort(MIN_SYNC_PASSPHRASE)
      : confirm && repeat !== passphrase
        ? t.syncPassphraseMismatch
        : null;
  return (
    <form
      className="sync-passphrase-form"
      onSubmit={(event) => {
        event.preventDefault();
        if (!problem && passphrase) onSubmit(passphrase);
      }}
    >
      <div className="settings-row">
        <label className="dialog-field">
          <span>{t.syncPassphrase}</span>
          <input
            autoComplete={confirm ? "new-password" : "current-password"}
            onChange={(event) => setPassphrase(event.target.value)}
            type="password"
            value={passphrase}
          />
        </label>
        {confirm && (
          <label className="dialog-field">
            <span>{t.syncPassphraseRepeat}</span>
            <input
              autoComplete="new-password"
              onChange={(event) => setRepeat(event.target.value)}
              type="password"
              value={repeat}
            />
          </label>
        )}
      </div>
      {passphrase !== "" && problem && (
        <p className="data-hint" role="status">
          {problem}
        </p>
      )}
      <div className="ai-inline-actions">
        <button className="data-action primary" disabled={busy || !passphrase || problem !== null} type="submit">
          {submitLabel}
        </button>
        {onCancel && (
          <button className="data-action" disabled={busy} onClick={onCancel} type="button">
            {t.cancel}
          </button>
        )}
      </div>
    </form>
  );
}

interface SyncSectionProps {
  onOpenNote: (noteId: string) => void;
}

/**
 * Sincronizzazione tra dispositivi tramite una cartella già sincronizzata
 * (Nextcloud, Syncthing, Dropbox…): attivazione, stato, dispositivi e
 * conflitti conservati.
 */
export default function SyncSection({ onOpenNote }: SyncSectionProps) {
  const [view, setView] = useState<SyncView | null>(null);
  // Ultimo stato, per gli ascoltatori degli eventi (che non vanno ricreati).
  const viewRef = useRef<SyncView | null>(null);
  viewRef.current = view;
  const [folder, setFolder] = useState("");
  const [deviceName, setDeviceName] = useState("");
  const [transport, setTransport] = useState<SyncTransport>("dropbox");
  const [connecting, setConnecting] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  /** Modulo aperto: cifratura di una libreria in chiaro o nuova passphrase. */
  const [passphraseForm, setPassphraseForm] = useState<"encrypt" | "change" | null>(null);

  const load = useCallback(async () => {
    try {
      const next = await invoke<SyncView>("get_sync_status");
      setView(next);
      return next;
    } catch (cause) {
      setError(errorMessage(cause));
      return null;
    }
  }, []);

  useEffect(() => {
    void load().then((next) => {
      if (next) {
        setFolder(next.settings.folder);
        setDeviceName(next.settings.device_name);
        // Prima configurazione: Dropbox se disponibile, altrimenti cartella.
        setTransport(
          isMobile
            ? "dropbox"
            : next.settings.enabled || next.settings.dropbox_account || next.settings.folder
            ? next.settings.transport
            : next.dropbox_available
              ? "dropbox"
              : "folder",
        );
      }
    });
    let stop: (() => void) | null = null;
    let stopProgress: (() => void) | null = null;
    let cancelled = false;
    void listen(SYNC_FINISHED_EVENT, () => void load()).then((unlisten) =>
      cancelled ? unlisten() : (stop = unlisten),
    );
    void listen<SyncProgress>(SYNC_PROGRESS_EVENT, (event) => {
      // Il primo avanzamento arriva a libreria aperta: se la finestra mostra
      // ancora «serve la passphrase» o la cifratura in attesa, si rilegge
      // subito lo stato invece di aspettare la fine (che può durare minuti).
      const current = viewRef.current;
      if (current && (current.passphrase_required || (current.settings.encrypted && !current.encrypted))) {
        void load();
      }
      setView((previous) => (previous ? { ...previous, running: true, progress: event.payload } : previous));
    }).then((unlisten) => (cancelled ? unlisten() : (stopProgress = unlisten)));
    return () => {
      cancelled = true;
      stop?.();
      stopProgress?.();
    };
  }, [load]);

  /** `unlocking`: tentativo con la passphrase, il cui errore va mostrato
   *  anche se la libreria resta da sbloccare. */
  const run = async (action: () => Promise<SyncView>, done?: string, unlocking = false) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      setView(await action());
      if (done) setNotice(done);
    } catch (cause) {
      const next = await load();
      // Serve la passphrase: lo dice già il riquadro della cifratura.
      setError(next?.passphrase_required && !unlocking ? null : errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  /** Cifra la libreria in uso (o la prossima): con la sincronizzazione
   *  attiva parte subito, altrimenti la passphrase verrà chiesta
   *  all'attivazione. */
  const encrypt = async (passphrase: string | null) => {
    if (!view) return;
    await run(
      () =>
        invoke<SyncView>("set_sync_settings", {
          settings: { ...view.settings, encrypted: true },
          passphrase,
        }),
      view.settings.enabled ? t.syncEncryptedDone : t.syncEncryptLater,
      passphrase !== null,
    );
    setPassphraseForm(null);
  };

  const pickFolder = async () => {
    try {
      const picked = await invoke<string | null>("pick_sync_folder", {
        title: t.syncPickFolder,
      });
      if (picked) setFolder(picked);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const folderSettings = (): SyncSettings => ({
    enabled: true,
    transport: "folder",
    folder,
    dropbox_account: view?.settings.dropbox_account ?? "",
    device_name: deviceName,
    encrypted: view?.settings.encrypted ?? false,
  });

  const enable = async () => {
    if (!view) return;
    if (view.settings.enabled && view.settings.transport === "folder" && folder === view.settings.folder) {
      await run(() => invoke<SyncView>("set_sync_settings", { settings: folderSettings() }), t.syncSaved);
      return;
    }
    const confirmed = await askConfirmation({
      title: t.syncEnableTitle,
      message: t.syncEnableMessage(folder),
      confirmLabel: t.syncEnable,
    });
    if (confirmed) {
      await run(() => invoke<SyncView>("set_sync_settings", { settings: folderSettings() }), t.syncEnabled);
    }
  };

  const connectDropbox = async () => {
    const confirmed = await askConfirmation({
      title: t.dropboxConnectTitle,
      message: t.dropboxConnectMessage,
      confirmLabel: t.dropboxConnect,
    });
    if (!confirmed) return;
    setConnecting(true);
    await run(() => invoke<SyncView>("connect_dropbox", { deviceName }), t.dropboxConnected);
    setConnecting(false);
  };

  const disconnectDropbox = async () => {
    const confirmed = await askConfirmation({
      title: t.dropboxDisconnectTitle,
      message: t.dropboxDisconnectMessage,
      confirmLabel: t.dropboxDisconnect,
    });
    if (confirmed) await run(() => invoke<SyncView>("disconnect_dropbox"));
  };

  const disable = async () => {
    if (!view) return;
    const confirmed = await askConfirmation({
      title: t.syncDisableTitle,
      message: t.syncDisableMessage,
      confirmLabel: t.syncDisable,
    });
    if (confirmed) {
      await run(() =>
        invoke<SyncView>("set_sync_settings", {
          settings: { ...view.settings, enabled: false },
        }),
      );
    }
  };

  /** Salva solo il nome, con qualunque trasporto e anche dopo il collegamento. */
  const saveName = async () => {
    if (!view) return;
    await run(
      () =>
        invoke<SyncView>("set_sync_settings", {
          settings: { ...view.settings, device_name: deviceName.trim() },
        }),
      t.syncNameSaved,
    );
  };

  const removeDevice = async (device: SyncView["devices"][number]) => {
    const name = device.name || t.syncUnnamedDevice;
    const confirmed = await askConfirmation({
      title: t.syncRemoveDeviceTitle,
      message: t.syncRemoveDeviceMessage(name),
      confirmLabel: t.syncRemoveDevice,
    });
    if (confirmed) {
      await run(() => invoke<SyncView>("retire_sync_device", { deviceId: device.device_id }), t.syncDeviceRemoved(name));
    }
  };

  const dismiss = async (conflict: SyncConflict) => {
    try {
      await invoke("dismiss_sync_conflict", { id: conflict.id });
      void load();
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  if (!view) {
    return error ? (
      <p className="dialog-error" role="alert">
        {error}
      </p>
    ) : (
      <p className="data-hint">{t.loading}</p>
    );
  }

  const enabled = view.settings.enabled;
  const dropboxActive = enabled && view.settings.transport === "dropbox";
  const folderActive = enabled && view.settings.transport === "folder";
  const otherDevices = view.devices.filter((device) => !device.this_device);
  const thisDevice = view.devices.find((device) => device.this_device);
  const nameChanged = deviceName.trim() !== view.settings.device_name;
  // Libreria da creare o convertire (passphrase nuova, due volte) oppure
  // già cifrata altrove (passphrase esistente).
  const choosingPassphrase = view.settings.encrypted && !view.encrypted;

  return (
    <div className="ai-settings sync-settings">
      <fieldset>
        <legend>{t.syncTitle}</legend>
        <p className="data-hint">{t.syncIntro}</p>
        <div className="segmented sync-transport" role="radiogroup" aria-label={t.syncWhere}>
          {/* Android non offre un selettore di cartelle: lì resta Dropbox. */}
          {(isMobile ? (["dropbox"] as const) : (["dropbox", "folder"] as const)).map((value) => (
            <button
              aria-checked={transport === value}
              className={`segment${transport === value ? " selected" : ""}`}
              key={value}
              onClick={() => setTransport(value)}
              role="radio"
              type="button"
            >
              {value === "dropbox" ? t.syncTransportDropbox : t.syncTransportFolder}
            </button>
          ))}
        </div>
        <label className="dialog-field">
          <span>{t.syncDeviceName}</span>
          <div className="sync-folder-row sync-name-row">
            <input
              maxLength={100}
              onChange={(event) => setDeviceName(event.target.value)}
              placeholder={view.default_device_name || t.syncDeviceNamePlaceholder}
              value={deviceName}
            />
            <button
              className="data-action"
              disabled={busy || !nameChanged}
              onClick={() => void saveName()}
              type="button"
            >
              {t.syncSaveName}
            </button>
          </div>
        </label>
        {!deviceName.trim() && view.default_device_name && (
          <p className="data-hint">{t.syncDeviceNameAuto(view.default_device_name)}</p>
        )}
        {transport === "dropbox" ? (
          <>
            <p className="data-hint">{t.dropboxIntro}</p>
            {dropboxActive ? (
              <p className="sync-account">{t.dropboxConnectedAs(view.settings.dropbox_account)}</p>
            ) : !view.dropbox_available ? (
              <p className="data-hint">{t.dropboxUnavailable}</p>
            ) : null}
            {connecting || view.connecting ? (
              <div className="ai-remote-warning" role="status">
                <strong>{t.calendarConnectingTitle}</strong>
                <p>{t.dropboxConnectingHint}</p>
                <button className="data-action" onClick={() => void invoke("cancel_dropbox_connect")} type="button">
                  {t.cancel}
                </button>
              </div>
            ) : (
              <div className="ai-inline-actions">
                {dropboxActive ? (
                  <>
                    <button
                      className="data-action"
                      disabled={busy || view.running}
                      onClick={() => void run(() => invoke<SyncView>("sync_now"), t.syncDone)}
                      type="button"
                    >
                      {view.running || busy ? t.syncRunning : t.syncNow}
                    </button>
                    <button
                      className="data-action destructive"
                      disabled={busy}
                      onClick={() => void disconnectDropbox()}
                      type="button"
                    >
                      {t.dropboxDisconnect}
                    </button>
                  </>
                ) : (
                  <button
                    className="data-action primary"
                    disabled={busy || !view.dropbox_available}
                    onClick={() => void connectDropbox()}
                    type="button"
                  >
                    {t.dropboxConnect}
                  </button>
                )}
              </div>
            )}
          </>
        ) : (
          <>
            <div className="dialog-field">
              <span>{t.syncFolder}</span>
              <div className="sync-folder-row">
                <input
                  aria-label={t.syncFolder}
                  onChange={(event) => setFolder(event.target.value)}
                  placeholder={t.syncFolderPlaceholder}
                  spellCheck={false}
                  value={folder}
                />
                <button className="data-action" disabled={busy} onClick={() => void pickFolder()} type="button">
                  {t.syncChoose}
                </button>
              </div>
            </div>
            <div className="ai-inline-actions">
              <button
                className="data-action primary"
                disabled={busy || !folder.trim()}
                onClick={() => void enable()}
                type="button"
              >
                {folderActive ? t.syncSave : t.syncEnable}
              </button>
              {folderActive && (
                <>
                  <button
                    className="data-action"
                    disabled={busy || view.running}
                    onClick={() => void run(() => invoke<SyncView>("sync_now"), t.syncDone)}
                    type="button"
                  >
                    {view.running || busy ? t.syncRunning : t.syncNow}
                  </button>
                  <button
                    className="data-action destructive"
                    disabled={busy}
                    onClick={() => void disable()}
                    type="button"
                  >
                    {t.syncDisable}
                  </button>
                </>
              )}
            </div>
          </>
        )}
        {enabled && view.running && view.progress && (
          <div aria-live="polite" className="sync-progress" role="status">
            <span>{syncProgressLabel(view.progress)}</span>
            {view.progress.total > 0 ? (
              <progress max={view.progress.total} value={view.progress.done} />
            ) : (
              <progress />
            )}
          </div>
        )}
        {enabled && (
          <dl className="sync-facts">
            <div>
              <dt>{t.syncLastSync}</dt>
              <dd>{view.last_sync_at ? formatDateTime(view.last_sync_at) : t.syncNever}</dd>
            </div>
            <div>
              <dt>{t.syncPending}</dt>
              <dd>{view.pending_changes}</dd>
            </div>
            {view.missing_attachments > 0 && (
              <div>
                <dt>{t.syncMissingAttachments}</dt>
                <dd>{view.missing_attachments}</dd>
              </div>
            )}
          </dl>
        )}
        {enabled && view.last_error && !view.passphrase_required && (
          <p className="dialog-error" role="alert">
            {t.syncErrorPrefix} {view.last_error}
          </p>
        )}
        {notice && <p className="data-hint">{notice}</p>}
        {error && (
          <p className="dialog-error" role="alert">
            {error}
          </p>
        )}
      </fieldset>
      <fieldset>
        <legend>{t.syncEncryption}</legend>
        <p className="data-hint">{t.syncEncryptionIntro}</p>
        {enabled && view.passphrase_required ? (
          <div className="ai-remote-warning" role="alert">
            <strong>{choosingPassphrase ? t.syncChooseTitle : t.syncUnlockTitle}</strong>
            <p>{choosingPassphrase ? t.syncEncryptWarning : t.syncUnlockIntro}</p>
            <PassphraseForm
              busy={busy}
              confirm={choosingPassphrase}
              onSubmit={(passphrase) =>
                void run(() => invoke<SyncView>("unlock_sync", { passphrase }), t.syncUnlocked, true)
              }
              submitLabel={choosingPassphrase ? t.syncEncryptNow : t.syncUnlock}
            />
          </div>
        ) : view.encrypted ? (
          <>
            <p className="sync-account">{t.syncEncryptedOn}</p>
            {passphraseForm === "change" ? (
              <PassphraseForm
                busy={busy}
                confirm
                onCancel={() => setPassphraseForm(null)}
                onSubmit={(passphrase) =>
                  void run(
                    () => invoke<SyncView>("change_sync_passphrase", { current: null, passphrase }),
                    t.syncPassphraseChanged,
                  ).then(() => setPassphraseForm(null))
                }
                submitLabel={t.syncChangePassphrase}
              />
            ) : (
              <div className="ai-inline-actions">
                <button className="data-action" disabled={busy} onClick={() => setPassphraseForm("change")} type="button">
                  {t.syncChangePassphraseStart}
                </button>
              </div>
            )}
          </>
        ) : view.settings.encrypted ? (
          <p className="data-hint">{t.syncEncryptPending}</p>
        ) : passphraseForm === "encrypt" ? (
          <div className="ai-remote-warning">
            <p>{t.syncEncryptWarning}</p>
            {enabled && <p>{t.syncConvertHint}</p>}
            {enabled ? (
              <PassphraseForm
                busy={busy}
                confirm
                onCancel={() => setPassphraseForm(null)}
                onSubmit={(passphrase) => void encrypt(passphrase)}
                submitLabel={t.syncEncryptNow}
              />
            ) : (
              <div className="ai-inline-actions">
                <button className="data-action primary" disabled={busy} onClick={() => void encrypt(null)} type="button">
                  {t.syncEncryptNow}
                </button>
                <button className="data-action" disabled={busy} onClick={() => setPassphraseForm(null)} type="button">
                  {t.cancel}
                </button>
              </div>
            )}
          </div>
        ) : (
          <div className="ai-inline-actions">
            <button className="data-action" disabled={busy} onClick={() => setPassphraseForm("encrypt")} type="button">
              {t.syncEncryptStart}
            </button>
          </div>
        )}
      </fieldset>
      {enabled && (
        <fieldset>
          <legend>{t.syncDevices}</legend>
          <ul className="integration-audit sync-devices">
            <li className="sync-device-current">
              <strong>{thisDevice?.name || view.settings.device_name || view.default_device_name}</strong>
              <span>{t.syncThisDeviceBadge}</span>
            </li>
            {otherDevices.map((device) => (
              <li key={device.device_id}>
                <strong>{device.name || t.syncUnnamedDevice}</strong>
                <span>{device.last_seen_at ? t.syncDeviceSeen(formatDateTime(device.last_seen_at)) : ""}</span>
                <button
                  className="text-button"
                  disabled={busy}
                  onClick={() => void removeDevice(device)}
                  type="button"
                >
                  {t.syncRemoveDevice}
                </button>
              </li>
            ))}
          </ul>
          <p className="data-hint">{otherDevices.length === 0 ? t.syncNoDevices : t.syncDevicesHint}</p>
        </fieldset>
      )}
      {view.conflicts.length > 0 && (
        <fieldset>
          <legend>{t.syncConflicts}</legend>
          <p className="data-hint">{t.syncConflictsIntro}</p>
          <ul className="sync-conflicts">
            {view.conflicts.map((conflict) => (
              <li key={conflict.id}>
                <div>
                  <strong>{conflict.title || t.untitled}</strong>
                  <small>
                    {t.syncConflictFrom(conflict.from_device || t.syncThisDevice, formatDateTime(conflict.created_at))}
                  </small>
                </div>
                {conflict.entity === "notes" && (
                  <button className="text-button" onClick={() => onOpenNote(conflict.entity_key)} type="button">
                    {t.syncOpenNote}
                  </button>
                )}
                <button className="text-button" onClick={() => void dismiss(conflict)} type="button">
                  {t.syncDismiss}
                </button>
              </li>
            ))}
          </ul>
        </fieldset>
      )}
      <details className="ics-help">
        <summary>{t.syncHowTitle}</summary>
        <p className="data-hint">{t.syncHowFolder}</p>
        <p className="data-hint">{t.syncHowConflicts}</p>
        <p className="data-hint">{t.syncHowPrivacy}</p>
        <p className="data-hint">{t.syncHowCopy}</p>
      </details>
    </div>
  );
}
