import { useEffect, useRef, useState } from "react";
import DataPanel from "./DataPanel";
import type { DataTab } from "./DataPanel";
import UpdatesSection from "./updates/UpdatesSection";
import type { UpdateStatus } from "./updates/updatesApi";
import CalendarIntegrations from "./calendar/CalendarIntegrations";
import { isMobile } from "../app/platform";
import { t } from "../i18n";
import type { NoteWidth, StartView, ThemePreference, UiPreferences } from "../app/preferences";
import { ZOOM_STEPS } from "../app/preferences";
import type { Notebook } from "../types";
import AiSettingsSection from "./ai/AiSettingsSection";
import BackgroundSection from "./BackgroundSection";
import IntegrationsSection from "./IntegrationsSection";
import SyncSection from "./SyncSection";
import RecordingsSection from "./RecordingsSection";
import type { RecordingEntry } from "./RecordingsSection";
import type { AiStatus, IndexProgress } from "./ai/aiApi";
import PlannerDialog from "./PlannerDialog";
import Icon from "../components/Icon";
import type { IconName } from "../components/Icon";

export type SettingsSection =
  "general" | "sidebar" | "notes" | "ai" | "integrations" | "sync" | "data" | "recordings" | "updates";

interface SettingsDialogProps {
  preferences: UiPreferences;
  /** Sezione aperta all'ingresso; senza, su mobile compare l'elenco delle
   * sezioni e sul desktop la sezione "Generali". */
  initialSection?: SettingsSection | null;
  /** Scheda aperta all'ingresso nella sezione "Dati". */
  initialDataTab?: DataTab;
  aiStatus: AiStatus | null;
  aiProgress: IndexProgress | null;
  notebooks: Notebook[];
  onAiStatus: (status: AiStatus) => void;
  onStartIndexing: () => void;
  onCancelIndexing: () => void;
  onChange: (patch: Partial<UiPreferences>) => void;
  /** Chiamato dopo un'importazione riuscita, con l'eventuale taccuino creato. */
  onImported: (notebookId: string | null) => void;
  onShowShortcuts: () => void;
  /** Apre una nota (per esempio da un conflitto di sincronizzazione). */
  onOpenNote: (noteId: string) => void;
  /** Trascrive una registrazione salvata in una nuova nota. */
  onTranscribeRecording: (recording: RecordingEntry) => void;
  /** La modalità in background è cambiata (chiudere la finestra la nasconde). */
  onBackgroundChange?: (enabled: boolean) => void;
  updateStatus: UpdateStatus | null;
  onUpdateStatus: (status: UpdateStatus) => void;
  onInstallUpdate: () => Promise<void>;
  onClose: () => void;
}

/** Impostazioni (Ctrl+,): ogni opzione è applicata e salvata subito. */
export default function SettingsDialog({
  preferences,
  initialSection = null,
  initialDataTab = "import",
  aiStatus,
  aiProgress,
  notebooks,
  onAiStatus,
  onStartIndexing,
  onCancelIndexing,
  onChange,
  onImported,
  onShowShortcuts,
  onOpenNote,
  onTranscribeRecording,
  onBackgroundChange,
  updateStatus,
  onUpdateStatus,
  onInstallUpdate,
  onClose,
}: SettingsDialogProps) {
  // Su Android e iOS gli aggiornamenti arrivano dallo store o da un nuovo
  // pacchetto, non dall'app (docs/ANDROID_PORTING.md).
  const hidden: SettingsSection[] = [];
  const start = initialSection && !hidden.includes(initialSection) ? initialSection : null;
  const [section, setSection] = useState<SettingsSection>(start ?? "general");
  // Su mobile le sezioni sono un elenco: si entra in una e si torna indietro.
  const [mobileOpen, setMobileOpen] = useState(start !== null);
  const [query, setQuery] = useState("");
  const pageRef = useRef<HTMLDivElement>(null);
  const lastSection = useRef<SettingsSection | null>(null);
  // Durante import, backup o ripristino le impostazioni restano aperte.
  const [dataBusy, setDataBusy] = useState(false);
  const allSections: {
    id: SettingsSection;
    label: string;
    icon: IconName;
    hint: string;
  }[] = [
    {
      id: "general",
      label: t.settingsGeneral,
      icon: "settings",
      hint: t.settingsGeneralHint,
    },
    {
      id: "sidebar",
      label: t.settingsSidebar,
      icon: "sidebar",
      hint: t.settingsSidebarHint,
    },
    {
      id: "notes",
      label: t.settingsNotes,
      icon: "notes",
      hint: t.settingsNotesHint,
    },
    { id: "ai", label: t.settingsAi, icon: "sparkle", hint: t.settingsAiHint },
    {
      id: "integrations",
      label: t.settingsIntegrations,
      icon: "plug",
      hint: t.settingsIntegrationsHint,
    },
    {
      id: "sync",
      label: t.settingsSync,
      icon: "sync",
      hint: t.settingsSyncHint,
    },
    {
      id: "data",
      label: t.settingsData,
      icon: "database",
      hint: t.settingsDataHint,
    },
    { id: "recordings", label: t.settingsRecordings, icon: "mic", hint: t.settingsRecordingsHint },
    {
      id: "updates",
      label: t.updatesTitle,
      icon: "download",
      hint: t.settingsUpdatesHint,
    },
  ];
  const sections = allSections.filter((item) => !hidden.includes(item.id));
  const current = sections.find((item) => item.id === section) ?? sections[0];
  const toggle = (key: keyof UiPreferences, label: string) => (
    <label className="checkbox-field">
      <input
        checked={Boolean(preferences[key])}
        onChange={(event) => onChange({ [key]: event.target.checked } as Partial<UiPreferences>)}
        type="checkbox"
      />
      <span>{label}</span>
    </label>
  );
  const radios = <T extends string>(
    name: string,
    value: T,
    options: { value: T; label: string }[],
    update: (value: T) => void,
  ) => (
    <div className="settings-radios" role="radiogroup">
      {options.map((option) => (
        <label className="checkbox-field" key={option.value}>
          <input
            checked={value === option.value}
            name={name}
            onChange={() => update(option.value)}
            type="radio"
          />
          <span>{option.label}</span>
        </label>
      ))}
    </div>
  );

  const content = (
    <>
      {section === "general" && (
        <>
          {isMobile && <p className="data-hint">{t.mobileUnavailableHint}</p>}
          <fieldset>
            <legend>{t.settingsAppearance}</legend>
            {radios<ThemePreference>(
              "theme",
              preferences.theme,
              [
                { value: "system", label: t.themeSystem },
                { value: "light", label: t.themeLight },
                { value: "dark", label: t.themeDark },
              ],
              (theme) => onChange({ theme }),
            )}
          </fieldset>
          <label className="dialog-field">
            <span>{t.settingsZoom}</span>
            <select
              onChange={(event) => onChange({ zoom: Number(event.target.value) })}
              value={preferences.zoom}
            >
              {ZOOM_STEPS.map((step) => (
                <option key={step} value={step}>
                  {Math.round(step * 100)}%
                </option>
              ))}
            </select>
          </label>
          <fieldset>
            <legend>{t.settingsStartView}</legend>
            {radios<StartView>(
              "start",
              preferences.startView,
              [
                { value: "home", label: t.homeNav },
                { value: "notes", label: t.allNotes },
              ],
              (startView) => onChange({ startView }),
            )}
          </fieldset>
          {!isMobile && <BackgroundSection onChange={(enabled) => onBackgroundChange?.(enabled)} />}
        </>
      )}
      {section === "sidebar" && (
        <fieldset>
          <legend>{t.settingsSidebar}</legend>
          {toggle("sidebarHidden", t.hideSidebar)}
          {toggle("showNoteCounts", t.showNoteCounts)}
          {toggle("showRecentNotes", t.showRecentNotesInSidebar)}
          {toggle("showCreateButtons", t.showCreateButtons)}
          {toggle("groupInMore", t.groupInMore)}
          {toggle("showNotebooksInSpaces", t.showNotebooksInSpaces)}
        </fieldset>
      )}
      {section === "notes" && (
        <>
          <fieldset>
            <legend>{t.noteWidth}</legend>
            {radios<NoteWidth>(
              "width",
              preferences.noteWidth,
              [
                { value: "normal", label: t.noteWidthNormal },
                { value: "wide", label: t.noteWidthWide },
                { value: "full", label: t.noteWidthFull },
              ],
              (noteWidth) => onChange({ noteWidth }),
            )}
          </fieldset>
          <fieldset>
            <legend>{t.slashCommands}</legend>
            {toggle("slashCommands", t.enableSlashCommands)}
            <p className="data-hint">{t.slashCommandsHint}</p>
          </fieldset>
          <button className="data-action" onClick={onShowShortcuts} type="button">
            {t.keyboardShortcuts}
          </button>
        </>
      )}
      {section === "ai" && (
        <AiSettingsSection
          notebooks={notebooks}
          onCancelIndexing={onCancelIndexing}
          onStartIndexing={onStartIndexing}
          onStatus={onAiStatus}
          progress={aiProgress}
          status={aiStatus}
        />
      )}
      {section === "integrations" &&
        (isMobile ? (
          // Il server MCP si avvia da riga di comando: solo desktop.
          <div className="ai-settings integrations-settings">
            <CalendarIntegrations />
          </div>
        ) : (
          <IntegrationsSection />
        ))}
      {section === "sync" && (
        <SyncSection
          onOpenNote={(noteId) => {
            onClose();
            onOpenNote(noteId);
          }}
        />
      )}
      {section === "recordings" && (
        <RecordingsSection
          onOpenNote={(noteId) => {
            onClose();
            onOpenNote(noteId);
          }}
          onTranscribeInNewNote={(recording) => {
            onClose();
            onTranscribeRecording(recording);
          }}
        />
      )}
      {section === "updates" && (
        <UpdatesSection onInstall={onInstallUpdate} onStatus={onUpdateStatus} status={updateStatus} />
      )}
      {section === "data" && (
        <DataPanel
          initialTab={initialDataTab}
          notebooks={notebooks}
          onBusyChange={setDataBusy}
          onImported={onImported}
        />
      )}
    </>
  );

  // Entrando in una sezione si parte dall'alto con il focus su "Indietro";
  // tornando all'elenco il focus torna alla voce da cui si era entrati.
  useEffect(() => {
    if (!isMobile) return;
    const page = pageRef.current;
    if (!page) return;
    page.scrollTop = 0;
    if (mobileOpen) {
      page.querySelector<HTMLElement>(".settings-mobile-back")?.focus();
    } else if (lastSection.current) {
      page.querySelector<HTMLElement>(`[data-section="${lastSection.current}"]`)?.focus();
    }
  }, [mobileOpen]);

  if (isMobile) {
    const needle = query.trim().toLocaleLowerCase();
    const found = needle
      ? sections.filter((item) => `${item.label} ${item.hint}`.toLocaleLowerCase().includes(needle))
      : sections;
    const openSection = (id: SettingsSection) => {
      lastSection.current = id;
      setSection(id);
      setMobileOpen(true);
    };
    return (
      <PlannerDialog
        busy={dataBusy}
        focusButton
        headless
        mark="⚙"
        onClose={onClose}
        onEscape={mobileOpen ? () => setMobileOpen(false) : onClose}
        title={mobileOpen ? current.label : t.settingsTitle}
      >
        <div className="settings-mobile" ref={pageRef}>
          {mobileOpen ? (
            <>
              <header className="settings-mobile-header">
                <button
                  aria-label={t.settingsBack}
                  className="settings-mobile-icon settings-mobile-back"
                  disabled={dataBusy}
                  onClick={() => setMobileOpen(false)}
                  type="button"
                >
                  <Icon name="arrow-left" size={22} />
                </button>
                <h2>{current.label}</h2>
              </header>
              <p className="settings-mobile-hint">{current.hint}</p>
              <div className="settings-content">{content}</div>
            </>
          ) : (
            <>
              <header className="settings-mobile-header">
                <button aria-label={t.close} className="settings-mobile-icon" onClick={onClose} type="button">
                  <Icon name="x" size={22} />
                </button>
                <h2>{t.settingsTitle}</h2>
              </header>
              <label className="settings-search">
                <input
                  aria-label={t.settingsSearch}
                  onChange={(event) => setQuery(event.target.value)}
                  placeholder={t.settingsSearch}
                  type="search"
                  value={query}
                />
                <Icon name="search" size={20} />
              </label>
              {found.length === 0 ? (
                <p className="settings-mobile-empty" role="status">
                  {t.settingsSearchEmpty}
                </p>
              ) : (
                <nav aria-label={t.settingsTitle}>
                  <ul className="settings-mobile-list">
                    {found.map((item) => (
                      <li key={item.id}>
                        <button
                          className="settings-nav-item settings-mobile-row"
                          data-section={item.id}
                          onClick={() => openSection(item.id)}
                          type="button"
                        >
                          <Icon name={item.icon} size={22} />
                          <span>{item.label}</span>
                          <Icon className="settings-mobile-chevron" name="chevron-right" size={18} />
                        </button>
                      </li>
                    ))}
                  </ul>
                </nav>
              )}
            </>
          )}
        </div>
      </PlannerDialog>
    );
  }

  return (
    <PlannerDialog busy={dataBusy} mark="⚙" onClose={onClose} title={t.settingsTitle}>
      <div className="settings-layout">
        <nav aria-label={t.settingsTitle} className="settings-nav">
          {sections.map((item) => (
            <button
              aria-current={section === item.id ? "page" : undefined}
              className={`settings-nav-item${section === item.id ? " selected" : ""}`}
              disabled={dataBusy}
              key={item.id}
              onClick={() => setSection(item.id)}
              type="button"
            >
              <Icon name={item.icon} size={17} />
              <span>{item.label}</span>
            </button>
          ))}
        </nav>
        <div className="settings-main">
          <header className="settings-section-header">
            <span aria-hidden="true" className="settings-section-icon">
              <Icon name={current.icon} size={20} />
            </span>
            <div>
              <h3>{current.label}</h3>
              <p>{current.hint}</p>
            </div>
          </header>
          <div className="settings-content">{content}</div>
        </div>
      </div>
    </PlannerDialog>
  );
}
