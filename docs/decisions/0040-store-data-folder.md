# ADR 0040: cartella dati della versione Microsoft Store

- **Stato:** accettata
- **Data:** 2026-12-10
- **Sostituisce:** la parte dell'[ADR 0029](0029-microsoft-store-msix.md)
  sulle cartelle dati e su `unvirtualizedResources`

## Contesto

Il pacchetto MSIX chiedeva la capability ristretta `unvirtualizedResources`
per usare le stesse cartelle in `AppData` dell'installazione da GitHub. La
certificazione dello Store l'ha respinta due volte (policy 10.6.3, novembre
e dicembre 2026), la seconda con una motivazione estesa.

Senza quella capability, in `AppData` un'app in un pacchetto MSIX scrive i
file nuovi in un'area privata, che Windows cancella con la disinstallazione,
ma modifica sul posto quelli già esistenti. Le note andrebbero perse
disinstallando, e un database già presente avrebbe il journal in un'altra
cartella. Fuori da `AppData`, invece, l'app scrive normalmente ovunque
l'utente abbia i permessi, senza alcuna capability
([documentazione Microsoft](https://learn.microsoft.com/windows/msix/desktop/flexible-virtualization)).

## Decisione

- Il manifest non chiede più `unvirtualizedResources` e non cambia la
  virtualizzazione. Resta solo `runFullTrust`, necessaria a ogni app Win32.
- Nel pacchetto i dati dell'utente (database, allegati, registrazioni,
  backup) stanno in `%USERPROFILE%\Greatnote`. Gli installer di GitHub
  continuano a usare `%APPDATA%\dev.greatnote.notes`.
- Al primo avvio, se la cartella non contiene note, vi si **copiano** quelle
  dell'installazione da GitHub (`import_other_installation`): database in
  sola lettura con `VACUUM INTO`, allegati e registrazioni. La copia va al
  suo posto solo se completa; l'originale non viene modificato. I backup non
  si copiano.
- La copia perde l'identità di sincronizzazione, perché due database con la
  stessa identità bloccano la sincronizzazione (`DuplicateDevice`). Se la
  sincronizzazione è attiva, la versione Store si unisce alla libreria come
  un dispositivo nuovo.
- Modelli AI e cache restano in `%LOCALAPPDATA%`, nell'area privata del
  pacchetto: si possono riscaricare, ed è giusto che Windows li tolga con la
  disinstallazione.

## Alternative scartate

- **Chiedere ancora la capability:** Microsoft avverte che senza elementi
  nuovi l'esito non cambia, e ora un'alternativa c'è.
- **Cartella Documenti:** spesso è sincronizzata da OneDrive, che può
  bloccare o duplicare un database SQLite aperto.
- **Dati nell'area privata del pacchetto:** la disinstallazione
  cancellerebbe tutte le note.
- **Stessa cartella per entrambe le versioni:** gli installer dovrebbero
  spostare i dati di chi li usa già, con un rischio non giustificato.

## Conseguenze

- Le due installazioni hanno librerie separate: dopo la prima copia le
  modifiche dell'una arrivano all'altra solo con la sincronizzazione.
- La copia occupa altro spazio, finché l'utente non elimina la vecchia
  cartella.
- La cartella è visibile nel profilo dell'utente e resta dopo la
  disinstallazione.
