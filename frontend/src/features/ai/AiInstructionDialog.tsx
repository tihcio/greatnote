import { useState } from "react";
import { t } from "../../i18n";
import PlannerDialog from "../PlannerDialog";

/** Limite applicato anche dal nucleo (`MAX_INSTRUCTION_CHARS`). */
const MAX_INSTRUCTION_CHARS = 1000;

interface AiInstructionDialogProps {
  scope: "selection" | "note";
  /** Il testo supera una richiesta e verrà elaborato a parti. */
  long: boolean;
  onSubmit: (instruction: string, combine: boolean) => void;
  onClose: () => void;
}

/** Richiesta libera sulla nota: l'utente scrive cosa fare del testo. */
export default function AiInstructionDialog({ scope, long, onSubmit, onClose }: AiInstructionDialogProps) {
  const [instruction, setInstruction] = useState("");
  const [combine, setCombine] = useState(true);
  const value = instruction.trim();
  const examples = [
    t.aiCustomExampleTable,
    t.aiCustomExampleBold,
    t.aiCustomExampleSections,
    t.aiCustomExampleChecklist,
  ];
  return (
    <PlannerDialog mark="✦" onClose={onClose} title={t.aiCustomTitle}>
      <form
        className="organization-dialog-form"
        onSubmit={(event) => {
          event.preventDefault();
          if (value) onSubmit(value, combine);
        }}
      >
        <p className="data-hint">{scope === "selection" ? t.aiScopeSelection : t.aiScopeNote}</p>
        <label className="dialog-field">
          <span>{t.aiCustomLabel}</span>
          <textarea
            autoFocus
            maxLength={MAX_INSTRUCTION_CHARS}
            onChange={(event) => setInstruction(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                event.preventDefault();
                event.currentTarget.form?.requestSubmit();
              }
            }}
            placeholder={t.aiCustomPlaceholder}
            rows={3}
            value={instruction}
          />
        </label>
        <div className="ai-instruction-examples" role="group" aria-label={t.aiCustomExamples}>
          {examples.map((example) => (
            <button className="data-action" key={example} onClick={() => setInstruction(example)} type="button">
              {example}
            </button>
          ))}
        </div>
        {long && (
          <fieldset className="ai-long-text-choice">
            <legend>{t.aiLongTextChoice}</legend>
            <label className="checkbox-field">
              <input checked={combine} name="ai-combine" onChange={() => setCombine(true)} type="radio" />
              <span>{t.aiLongTextCombine}</span>
            </label>
            <label className="checkbox-field">
              <input checked={!combine} name="ai-combine" onChange={() => setCombine(false)} type="radio" />
              <span>{t.aiLongTextInPlace}</span>
            </label>
          </fieldset>
        )}
        <footer className="organization-dialog-actions">
          <button className="dialog-cancel-button" onClick={onClose} type="button">
            {t.cancel}
          </button>
          <button className="dialog-submit-button" disabled={!value} type="submit">
            {t.aiCustomRun}
          </button>
        </footer>
      </form>
    </PlannerDialog>
  );
}
