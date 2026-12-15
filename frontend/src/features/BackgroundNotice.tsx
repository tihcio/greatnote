import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { isMobile } from "../app/platform";
import { t } from "../i18n";
import { errorMessage } from "../lib/format";
import { updatesApi } from "./updates/updatesApi";

/**
 * Su Android: avviso se Greatnote non è esente dall'ottimizzazione della
 * batteria. Su alcuni telefoni (vivo, Xiaomi, Oppo…) senza esenzione l'app
 * chiusa viene congelata e il sistema cancella le notifiche programmate dei
 * promemoria. Il pulsante apre la richiesta di sistema; tornando nell'app lo
 * stato viene riletto. La versione di Google Play può solo aprire le
 * informazioni dell'app (ADR 0043): l'avviso spiega cosa scegliere lì.
 */
export default function BackgroundNotice() {
  const [allowed, setAllowed] = useState(true);
  const [store, setStore] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const check = useCallback(() => {
    void invoke<boolean>("get_background_allowed")
      .then((value) => setAllowed(value !== false))
      .catch(() => undefined);
  }, []);

  useEffect(() => {
    if (!isMobile) return;
    check();
    void updatesApi
      .status()
      .then((status) => setStore(status.managed_by_store))
      .catch(() => undefined);
    const recheck = () => {
      if (document.visibilityState === "visible") check();
    };
    document.addEventListener("visibilitychange", recheck);
    return () => document.removeEventListener("visibilitychange", recheck);
  }, [check]);

  if (!isMobile || allowed) return null;
  return (
    <div className="inline-error notification-notice" role="status">
      <span>
        {t.backgroundRestricted}
        {store && ` ${t.backgroundStoreHint}`}
      </span>
      <button
        className="subtle-action"
        onClick={() =>
          void invoke("request_background_allowed").catch((cause: unknown) => setError(errorMessage(cause)))
        }
        type="button"
      >
        {store ? t.backgroundOpenSettings : t.backgroundAllow}
      </button>
      {error && <span>{error}</span>}
    </div>
  );
}
