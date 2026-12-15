# Microsoft Store (pacchetto MSIX)

Gli installer `.exe`/`.msi` di GitHub non sono firmati con un certificato
di firma del codice, quindi SmartScreen e Smart App Control possono
bloccarli. Il pacchetto MSIX pubblicato sul Microsoft Store è firmato da
Microsoft dopo la certificazione e si installa senza avvisi. La decisione
è descritta nell'[ADR 0029](decisions/0029-microsoft-store-msix.md); la
cartella dati nell'[ADR 0040](decisions/0040-store-data-folder.md).

Greatnote è sullo Store dalla versione 0.2.25 (dicembre 2026):
<https://apps.microsoft.com/detail/9P7KJXLWGP5P>.

## Cosa contiene il pacchetto

- lo stesso `greatnote-desktop.exe` degli installer, con la cartella `llama`
  del motore AI integrato e la cartella `whisper` della trascrizione, con le
  DLL di Visual C++ di cui hanno bisogno (`scripts/copy-vc-runtime.ps1`);
- i loghi in `src-tauri/msix/Assets` (generati da `src-tauri/icons/icon.png`);
- il manifest `src-tauri/msix/AppxManifest.xml`.

Lo crea `scripts/build-msix.ps1` con `makepri` e `makeappx` del Windows
SDK; il workflow *Installers* lo produce a ogni esecuzione come artefatto
`greatnote-windows-msix`. La CI (`msix-manifest`) impacchetta un MSIX di
prova a ogni push, così un manifest non valido viene scoperto subito.

## Differenze dalla versione installata da GitHub

| | Installer GitHub | Microsoft Store |
|---|---|---|
| Firma | nessuna | Microsoft |
| Aggiornamenti | updater interno (ADR 0023) | dallo Store; l'updater interno è disattivato |
| Cartella dati | `%APPDATA%\dev.greatnote.notes` | `%USERPROFILE%\Greatnote` |
| Modelli AI e cache | `%LOCALAPPDATA%\dev.greatnote.notes` | area privata del pacchetto |
| Disinstallazione | i dati restano | note, allegati e backup restano; i modelli AI no |
| Server MCP | percorso di `greatnote-desktop.exe` | alias `%LOCALAPPDATA%\Microsoft\WindowsApps\greatnote.exe` |
| Notifiche | ID `dev.greatnote.notes` | ID dell'app del pacchetto |

L'app riconosce da sola se gira dentro il pacchetto (`src-tauri/src/msix.rs`).

I file che un pacchetto MSIX crea in `AppData` finiscono in un'area privata, che
Windows cancella con la disinstallazione. Per questo la versione Store tiene
le note in `%USERPROFILE%\Greatnote`, dove può scrivere senza capability
aggiuntive.

Al primo avvio, se quella cartella è vuota, Greatnote vi **copia** note,
allegati e registrazioni dell'installazione da GitHub, che non viene
modificata. I backup restano nella vecchia cartella. Dopo la copia le due
installazioni sono indipendenti: per tenerle allineate serve la
sincronizzazione, altrimenti è meglio usarne una sola. Se la copia non
riesce si riprova al successivo avvio, finché la libreria nuova resta vuota;
in alternativa si può creare un backup nella versione da GitHub e
ripristinarlo in quella dello Store.

## Pubblicazione (prima volta)

1. **Account sviluppatore** su <https://storedeveloper.microsoft.com>:
   per gli sviluppatori individuali è gratuito; serve la verifica
   dell'identità.
2. **Partner Center › App e giochi › Nuovo prodotto › App MSIX o PWA**:
   prenota il nome. Fatto: «Greatnote», Store ID `9P7KJXLWGP5P`,
   <https://apps.microsoft.com/detail/9P7KJXLWGP5P>.
3. **Gestione prodotto › Identità prodotto**: Partner Center mostra tre
   valori, che il pacchetto deve contenere esattamente (con valori diversi
   rifiuta il caricamento). Non sono nel repository: vanno inseriti come
   **secret** in GitHub, *Settings › Secrets and variables › Actions ›
   Secrets*, così nei log pubblici restano mascherati:

   | Partner Center | Secret | Esempio di formato |
   |---|---|---|
   | `Package/Identity/Name` | `MSIX_IDENTITY_NAME` | `Editore.Greatnote` |
   | `Package/Identity/Publisher` | `MSIX_PUBLISHER` | `CN=XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX` |
   | `Package/Properties/PublisherDisplayName` | `MSIX_PUBLISHER_DISPLAY_NAME` | `Editore` |

   Per creare il pacchetto in locale, imposta le tre variabili d'ambiente
   omonime e usa `./scripts/build-msix.ps1 -Store`. Senza `-Store` lo script
   crea un pacchetto di prova con un'identità segnaposto.
4. **Crea una release** (tag `vX.Y.Z`) e scarica l'artefatto
   `greatnote-windows-msix` dall'esecuzione del workflow *Installers*.
   La versione del pacchetto è `X.Y.Z.0` e deve crescere a ogni invio.
5. **Nuovo invio** in Partner Center:
   - *Prezzi e disponibilità*: prezzo base **Free** (senza, l'invio si blocca
     chiedendo i dati fiscali), mercati a scelta;
   - *Proprietà*: categoria Produttività; alla domanda sui dati personali
     rispondi **Sì** (l'app accede alle note e, se configurati, a
     calendari, Dropbox e provider AI); URL dell'informativa sulla privacy
     `https://github.com/tihcio/greatnote/blob/main/docs/PRIVACY.md`. Lo
     Store la richiede comunque per le capability dichiarate;
   - *Pacchetti › Disponibilità per famiglia di dispositivi*: solo
     Windows 10/11 Desktop (il manifest dichiara `Windows.Desktop`);
   - *Classificazioni per età*: questionario;
   - *Pacchetti*: carica il file `.msix`;
   - *Elenchi dello Store* (italiano e inglese): descrizione e almeno una
     schermata (le immagini di `tests/ui` possono servire da base);
   - *Elenchi dello Store › Informazioni aggiuntive*: **Sito web**
     `https://github.com/tihcio/greatnote` e **Contatto di supporto**
     `https://github.com/tihcio/greatnote/issues` (o un indirizzo email).
     Il rapporto di dicembre 2026 li chiedeva esplicitamente;
   - *Elenchi dello Store › Loghi*: i file in `docs/branding/store`, uguali
     per tutte le lingue;
   - *Opzioni di invio › Capability ristrette*: solo `runFullTrust`. Se
     compare ancora `unvirtualizedResources` è rimasto un pacchetto vecchio
     tra quelli dell'invio: rimuovilo. Motivazione da incollare (il campo
     accetta circa 500 caratteri):

     > Greatnote is a classic Win32 desktop app built with Tauri (Rust core,
     > WebView2 UI), packaged as MSIX; the same executable is also
     > distributed outside the Store, so it must run as a full-trust process.
     > Full trust is used to read and write the local SQLite notes database,
     > attachments and backups, and to start the bundled open-source AI
     > engine (llama-server.exe from llama.cpp) as a child process. No
     > drivers, services or system changes.

   - *Note per la certificazione*: utile spiegare cosa è cambiato:

     > The unvirtualizedResources capability has been removed, as requested
     > in the previous certification report (10.6.3). The app no longer
     > changes file system virtualization: user notes are stored in
     > %USERPROFILE%\Greatnote. The only restricted capability is
     > runFullTrust. Website: https://github.com/tihcio/greatnote - Support:
     > https://github.com/tihcio/greatnote/issues
6. **Certificazione**: di solito da qualche ora a qualche giorno. Gli invii
   successivi richiedono solo il nuovo pacchetto e le note di versione.

## Prova in locale

Serve il Windows SDK (makeappx, makepri, signtool) e un'app compilata:

``` powershell
npx tauri build
./scripts/build-msix.ps1 -TestCertificate
```

`-TestCertificate` firma il pacchetto con un certificato autofirmato
(`target/release/bundle/msix/Greatnote-test.cer`). Per installarlo,
da PowerShell come amministratore:

``` powershell
Import-Certificate -FilePath target\release\bundle\msix\Greatnote-test.cer -CertStoreLocation Cert:\LocalMachine\TrustedPeople
Add-AppxPackage target\release\bundle\msix\Greatnote_X.Y.Z.0_x64.msix
```

Dopo la prova rimuovi il pacchetto (`Get-AppxPackage *Greatnote* |
Remove-AppxPackage`) e il certificato da *Persone attendibili*.

Da controllare nel pacchetto installato: le note dell'installazione da
GitHub compaiono al primo avvio e restano intatte nella vecchia cartella;
`%USERPROFILE%\Greatnote` resta dopo la disinstallazione; un modello AI si
scarica e risponde; il server MCP trova le note.

Attenzione: la prova usa il tuo profilo, quindi copia le tue note vere in
`%USERPROFILE%\Greatnote`. Se la sincronizzazione è attiva, la copia si
collega come dispositivo nuovo. Meglio una VM o un altro utente di Windows.

## Limiti

- WebView2 deve essere presente: lo è su Windows 11 e su Windows 10
  aggiornato. Il pacchetto non può installarlo.
- Solo x64 (come gli installer).
- I binari di llama.cpp sono inclusi così come sono: la firma di
  Microsoft copre il pacchetto intero.
