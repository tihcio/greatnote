import type { MouseEvent as ReactMouseEvent } from "react";
import { t } from "../i18n";
import Icon from "../components/Icon";
import type { IconName } from "../components/Icon";
import type { Workspace } from "../types";

type Place = Extract<Workspace, "home" | "notes" | "tasks" | "assistant">;

const BEFORE: { place: Place; icon: IconName; label: () => string }[] = [
  { place: "home", icon: "home", label: () => t.homeNav },
  { place: "notes", icon: "notes", label: () => t.mobileTabNotes },
];
const AFTER: { place: Place; icon: IconName; label: () => string }[] = [
  { place: "tasks", icon: "check", label: () => t.tasksNav },
  { place: "assistant", icon: "sparkle", label: () => t.mobileTabAssistant },
];

/**
 * Barra di navigazione in basso su mobile, agganciata al bordo: i luoghi
 * principali ai lati e al centro «Crea», che apre il pannello con tutto ciò
 * che si può creare. La navigazione completa resta nel menu ☰ in alto. Non
 * compare mentre si scrive una nota.
 */
export default function MobileTabBar({
  workspace,
  onOpen,
  onCreate,
}: {
  workspace: Workspace;
  onOpen: (place: Place) => void;
  onCreate: (event: ReactMouseEvent) => void;
}) {
  const tab = ({ place, icon, label }: (typeof BEFORE)[number]) => (
    <button
      aria-current={workspace === place ? "page" : undefined}
      className="mobile-tab"
      key={place}
      onClick={() => onOpen(place)}
      type="button"
    >
      <span className="mobile-tab-icon">
        <Icon name={icon} size={22} />
      </span>
      <span className="mobile-tab-label">{label()}</span>
    </button>
  );
  return (
    <nav aria-label={t.mobileTabsLabel} className="mobile-tabbar">
      {BEFORE.map(tab)}
      <button aria-haspopup="menu" className="mobile-create-button" onClick={onCreate} type="button">
        <span className="mobile-create-mark">
          <Icon name="plus" size={24} />
        </span>
        <span>{t.mobileCreate}</span>
      </button>
      {AFTER.map(tab)}
    </nav>
  );
}
