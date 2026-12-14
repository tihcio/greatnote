import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { isMobile } from "../app/platform";
import { t } from "../i18n";
import BackgroundNotice from "./BackgroundNotice";
import { ensureNotificationPermission } from "../lib/notificationPermission";
import { suggestedReminder, toLocalInput } from "../lib/dates";
import Icon from "../components/Icon";
import { errorMessage, formatDateTime } from "../lib/format";
import type { Recurrence, RecurrenceFrequency, Reminder, ReminderEntity } from "../types";
import DateTimeField from "./DateTimeField";

interface EntityRemindersProps {
  entityType: ReminderEntity;
  entityId: string;
  /** Chiamato dopo ogni modifica, per aggiornare contatori e liste. */
  onChanged?: () => void;
  /** Cambia per forzare il ricaricamento (es. promemoria scattato). */
  refreshKey?: number;
}

/** Scelte rapide per il telefono: orari tipici, senza aprire il selettore. */
function reminderPresets(now = new Date()): { id: string; label: string; value: string }[] {
  const at = (days: number, hours: number) => {
    const date = new Date(now);
    date.setDate(date.getDate() + days);
    date.setHours(hours, 0, 0, 0);
    return toLocalInput(date);
  };
  const inHour = new Date(now.getTime() + 60 * 60 * 1000);
  inHour.setMinutes(Math.ceil(inHour.getMinutes() / 5) * 5, 0, 0);
  const daysToMonday = ((8 - now.getDay()) % 7) || 7;
  return [
    { id: "hour", label: t.reminderPresetHour, value: toLocalInput(inHour) },
    ...(now.getHours() < 17 ? [{ id: "evening", label: t.reminderPresetEvening, value: at(0, 18) }] : []),
    { id: "tomorrow", label: t.reminderPresetTomorrow, value: at(1, 9) },
    { id: "monday", label: t.reminderPresetMonday, value: at(daysToMonday, 9) },
  ];
}

/** Elenco e aggiunta dei promemoria di una nota, attività o evento. */
export default function EntityReminders({
  entityType,
  entityId,
  onChanged,
  refreshKey,
}: EntityRemindersProps) {
  const [reminders, setReminders] = useState<Reminder[]>([]);
  const [localTime, setLocalTime] = useState(suggestedReminder);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** Solo le note hanno una ripetizione propria del promemoria. */
  const [repeat, setRepeat] = useState<RecurrenceFrequency | "">("");

  const load = useCallback(async () => {
    try {
      setReminders(
        await invoke<Reminder[]>("list_entity_reminders", { entityType, entityId }),
      );
    } catch (cause) {
      setError(errorMessage(cause));
    }
  }, [entityId, entityType]);

  useEffect(() => {
    void load();
  }, [load, refreshKey]);

  const add = async () => {
    if (!localTime) return;
    setBusy(true);
    try {
      const recurrence: Recurrence | null =
        entityType === "note" && repeat ? { frequency: repeat, interval: 1 } : null;
      await invoke<Reminder>("create_reminder", { entityType, entityId, localTime, recurrence });
      setError(null);
      // Su mobile il promemoria è una notifica di sistema: al primo si chiede
      // il permesso; se manca, il promemoria resta salvato ma va detto.
      if (isMobile) {
        const permission = await ensureNotificationPermission();
        if (permission !== "granted") {
          setError(permission === "denied" ? t.notificationsBlocked : t.notificationsOff);
        }
      }
      setLocalTime(suggestedReminder());
      setRepeat("");
      await load();
      onChanged?.();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  const remove = async (reminder: Reminder) => {
    try {
      await invoke("delete_reminder", { id: reminder.id });
      await load();
      onChanged?.();
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  return (
    <div className="entity-reminders">
      {reminders.length === 0 ? (
        <p className="detail-empty">{t.noNoteReminders}</p>
      ) : (
        <ul className="planner-mini-list">
          {reminders.map((reminder) => (
            <li key={reminder.id}>
              <span className={`reminder-state ${reminder.status}`} aria-hidden="true">
                {reminder.status === "fired" ? "!" : "◷"}
              </span>
              <span className="planner-mini-text">
                {formatDateTime(reminder.remind_at)}
                {reminder.status === "fired" && <small> · {t.firedReminders}</small>}
                {reminder.recurrence && (
                  <small className="reminder-repeat">
                    {" "}
                    · ↻ {t.repeatEvery(reminder.recurrence.frequency, reminder.recurrence.interval).toLowerCase()}
                  </small>
                )}
                {reminder.repeats_with_event && (
                  <small className="reminder-repeat"> · ↻ {t.reminderRepeatsWithEvent}</small>
                )}
              </span>
              <button
                aria-label={`${t.deleteReminder}: ${formatDateTime(reminder.remind_at)}`}
                className={isMobile ? "reminder-icon-button" : "text-button destructive-text"}
                onClick={() => void remove(reminder)}
                title={t.deleteReminder}
                type="button"
              >
                {isMobile ? <Icon name="trash" size={20} /> : "×"}
              </button>
            </li>
          ))}
        </ul>
      )}
      {/* Non è un <form>: questo componente sta anche dentro i dialog di
          attività ed eventi, e un form annidato invierebbe anche quello esterno. */}
      {isMobile && (
        <div aria-label={t.reminderPresetsLabel} className="reminder-presets" role="group">
          {reminderPresets().map((preset) => (
            <button
              aria-pressed={localTime === preset.value}
              key={preset.id}
              onClick={() => setLocalTime(preset.value)}
              type="button"
            >
              {preset.label}
            </button>
          ))}
        </div>
      )}
      <div className="inline-form reminder-add">
        <DateTimeField
          label={t.reminderTimeLabel}
          onChange={setLocalTime}
          onEnter={() => void add()}
          value={localTime}
        />
        {entityType === "note" && (
          <select
            aria-label={t.reminderRepeatLabel}
            onChange={(event) => setRepeat(event.target.value as RecurrenceFrequency | "")}
            title={t.reminderRepeatLabel}
            value={repeat}
          >
            <option value="">{t.reminderRepeatOnce}</option>
            <option value="daily">{t.repeatDaily}</option>
            <option value="weekly">{t.repeatWeekly}</option>
            <option value="monthly">{t.repeatMonthly}</option>
            <option value="yearly">{t.repeatYearly}</option>
          </select>
        )}
        <button
          className="subtle-action"
          disabled={busy || localTime.length !== 16}
          onClick={() => void add()}
          type="button"
        >
          {t.addReminder}
        </button>
      </div>
      {error && (
        <p className="inline-error" role="alert">
          {error}
        </p>
      )}
      {reminders.some((reminder) => reminder.status === "pending") && <BackgroundNotice />}
    </div>
  );
}
