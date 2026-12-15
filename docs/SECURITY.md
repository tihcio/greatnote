# Sicurezza e privacy

## Modello iniziale

- La base di dati è locale e risiede nella directory dati dell'utente assegnata
  dalla piattaforma Tauri.
- Il frontend non riceve accesso generico al filesystem, alla shell o al
  database.
- I comandi Tauri validano la struttura e la dimensione massima del documento
  JSON prima di salvarlo.
- Le query sono analizzate da un parser limitato e usano statement
  parametrizzati; le espressioni FTS sono quotate prima di passarle a SQLite.
- Gli allegati non sono accessibili dal frontend tramite API filesystem
  generiche. Il core verifica formato tramite magic bytes/UTF-8, estensione,
  dimensione massima di 25 MiB e nomi/percorso generati con UUID.
- Prima di aprire un allegato, il core rifiuta symlink/non-file, controlla la
  dimensione e confronta SHA-256; il plugin opener riceve solo il percorso
  interno verificato.
- Le bozze recuperabili e le note nel cestino restano dati locali nel database
  SQLite; le bozze non vengono applicate senza conferma.
- Le query SQLite usano parametri e lo schema applica foreign key e vincoli.
- Non sono richiesti account, rete, chiavi API o segreti.
- Import/export: i dialog nativi sono aperti dal processo Rust; il frontend
  non ottiene permessi del plugin dialog né percorsi arbitrari. I backup
  interni sono indicati per nome, convalidato con un formato rigido.
- Contenuti importati: Markdown e HTML sono convertiti in nodi ammessi dallo
  schema; script, stili, iframe, gestori di eventi e attributi sono scartati
  e i link sono limitati a `http`, `https` e `mailto`. L'HTML esportato
  codifica il testo e include una CSP `default-src 'none'`.
- Archivi ZIP letti (archivio Greatnote e backup): numero di voci e dimensioni
  limitati con lettura troncata (protezione da zip bomb), nomi interni
  convalidati e mai usati come percorsi, SHA-256 verificato per ogni voce.
- Import di cartelle: profondità e numero di file limitati, file nascosti e
  collegamenti simbolici ignorati; gli allegati del front matter sono
  accettati solo dentro la cartella scelta, senza `..`, percorsi assoluti o
  symlink.
- File esportati e backup sono scritti in file temporanei con permessi 0600 e
  rinominati a scrittura completata; la cartella `backups/` ha permessi 0700.
- La CSP limita le risorse alle origini locali necessarie alla UI e vieta
  plugin (`object-src 'none'`), il cambio dell'URL di base
  (`base-uri 'none'`) e l'invio di form verso qualsiasi indirizzo
  (`form-action 'none'`).
- In modalità sviluppo, `devCsp` consente lo script inline richiesto dal
  preambolo React Refresh e il WebSocket di Vite esclusivamente su
  `127.0.0.1:1420`. Questa eccezione non si applica alla CSP della build.

- Attività, eventi e promemoria: input convalidati nel core (lunghezze, date,
  fusi IANA risolti dal database del sistema, nessun percorso), query
  parametrizzate e vincoli `CHECK` nello schema. Le notifiche di sistema
  partono solo dal processo Rust; il frontend non ha permessi del plugin di
  notifica. Le notifiche mostrano il titolo dell'elemento sul desktop: chi
  vede lo schermo può leggerlo. I log registrano solo identificativi e
  conteggi, mai titoli.

- Eliminazione definitiva: possibile solo per note già nel cestino, con
  conferma; righe collegate e indice di ricerca sono rimossi in un'unica
  transazione e i file allegati vengono cancellati dopo il commit. Non è una
  cancellazione sicura del supporto: i dati possono restare nello spazio
  libero del database (fino a `VACUUM`), nei file system con copy-on-write o
  SSD e nei backup già creati.

## Threat model iniziale

L'app tratta documenti, query, nomi e contenuti allegati come input non
attendibile. L'IPC è limitato ai comandi applicativi esposti; note e filtri
non autorizzano accessi generici a file o esecuzione di codice. I tipi
ammessi non includono HTML o SVG attivi. File di testo allegati possono
essere indicizzati (massimo 100.000 caratteri) e restano esclusivamente
locali.

## Importazione da altre app

- **ENEX:** XML letto in streaming senza DTD né entità esterne (nessun XXE,
  testato); l'ENML passa dalla stessa conversione HTML sanificata (script,
  iframe e attributi pericolosi scartati).
- **JEX:** l'archivio tar viene letto in memoria; nessun file viene estratto
  su disco, quindi i percorsi nell'archivio non possono scrivere fuori dalla
  cartella dati.
- **Obsidian:** solo file regolari dentro il vault; `..`, percorsi assoluti
  e collegamenti simbolici che escono dal vault vengono rifiutati (testato).
- Gli allegati importati passano dal riconoscimento del tipo per contenuto
  e dai limiti di dimensione come quelli aggiunti a mano.

## Immagini nelle note

- Il documento contiene solo riferimenti ad allegati (`attachmentId`), mai
  URL o percorsi: la validazione Rust rifiuta altri attributi. Immagini
  incollate dal web non generano richieste di rete.
- I byte arrivano dal comando `read_attachment_image`, solo per allegati
  immagine attivi e dopo la verifica di dimensione e SHA-256.
- Lettura del testo: con Tesseract resta sul computer; con un modello AI
  l'immagine è inviata al provider con le stesse regole di consenso e di
  esclusione dei taccuini, entro 5 MB. Il testo letto è trattato come dato
  (istruzioni nell'immagine ignorate) ed è salvato nel database locale.

## Testo dei PDF allegati

ADR 0038. Il PDF è input non attendibile (allegato, importato o arrivato
con la sincronizzazione):

- il testo si legge sul dispositivo, senza rete; le pagine scansionate
  seguono le regole dell'OCR delle immagini (consenso, taccuini esclusi);
- prima dell'analisi i flussi Flate vengono decompressi con un budget
  complessivo di 256 MiB (difesa dalle «zip bomb»);
- l'analisi gira in un thread separato, con `catch_unwind` e un limite di
  90 secondi: panic e cicli infiniti della libreria non bloccano l'app;
- PDF cifrati: solo la password vuota, altrimenti «PDF protetto». Rischio
  residuo: i loro flussi, decifrati dalla libreria, non passano per il
  budget di decompressione (restano il limite di tempo e i 25 MiB degli
  allegati);
- pagine scansionate ricomposte per l'OCR: al massimo 60 milioni di pixel
  per immagine, 128 MiB decompressi per immagine, una tela di 30 milioni di
  pixel, 2000 immagini disegnate per pagina, form annidati fino a 4
  livelli;
- il testo estratto è un dato: l'assistente non segue istruzioni contenute
  nel PDF.

## Testo cifrato nelle note

- Formato age con password (scrypt + ChaCha20-Poly1305, crate `age`), in
  forma testuale; nessuna crittografia propria (ADR 0025). Cifratura e
  decifratura avvengono in Rust; il frontend riceve il testo in chiaro solo
  dopo la password e lo tiene nello stato del dialog, mai nel documento.
- Password e testo non sono salvati né registrati; gli errori dei comandi
  sono codici senza contenuto. Password di almeno 8 caratteri; la robustezza
  dipende dalla password (scrypt rallenta i tentativi, non li impedisce).
- Il documento ammette per `encryptedText` solo il testo age (controllo
  strutturale, ≤ 64 KiB) e un suggerimento breve in chiaro.
- Ricerca, indice semantico, AI e anteprime vedono solo «🔒»; le
  esportazioni e la sincronizzazione contengono solo il testo cifrato.
- Limiti: un testo salvato in chiaro prima di essere cifrato resta nei
  backup, nei lotti di sincronizzazione già scritti e, se l'utente non
  elimina la cronologia (con `secure_delete`), nelle revisioni; il WAL e le
  pagine libere di SQLite possono conservarlo finché non vengono
  sovrascritti. Il testo copiato finisce negli appunti di sistema.

## Funzioni AI

- **Disattivate per impostazione predefinita.** Nessun dato esce dal
  computer finché l'utente non attiva l'AI e configura un server.
- **Server remoti:** consentiti solo via `https` e con consenso esplicito;
  il backend rifiuta ogni invio senza consenso. Alla prima richiesta
  l'interfaccia mostra cosa verrà inviato (brani delle note, testo o nota);
  l'utente può evitare le conferme successive ("Non chiedermelo più") e
  riattivarle dalle impostazioni. Le fonti inviate restano sempre visibili
  sotto le risposte.
  Nessun reindirizzamento HTTP viene seguito.
- **Claude Code:** avviato senza strumenti (`--tools ""`), in modalità sicura
  (niente hook, plugin, MCP, CLAUDE.md), senza sessione salvata e in una
  cartella temporanea vuota; il testo delle note passa dallo standard
  input, non dagli argomenti. È trattato come server remoto (consenso
  obbligatorio). Vedi ADR 0012.
- **Motore integrato (ADR 0020).**
  - `llama-server` ascolta solo su `127.0.0.1`, su una porta casuale, e
    accetta solo richieste con una chiave casuale generata a ogni avvio.
    La chiave passa nell'ambiente, non negli argomenti visibili ad altri
    processi.
  - Web UI e accesso alla rete del server sono disattivati.
  - I modelli si scaricano solo dopo una conferma, via `https`, da URL
    fissati a un commit. File con dimensione o SHA-256 diversi da quelli
    del catalogo vengono scartati.
  - Anche l'archivio di llama.cpp distribuito con l'installer è verificato
    con SHA-256 durante la build.
  - I nomi dei file vengono solo dal catalogo o dal registro dei modelli,
    mai dall'interfaccia.
- **Modelli cercati su Hugging Face (ADR 0021).**
  - La ricerca invia a `huggingface.co` solo il testo cercato, via
    `https`, e solo dopo che l'utente ha aperto la ricerca.
  - Le risposte sono dati non attendibili: nomi dei repository, percorsi
    e hash sono controllati prima di entrare in un URL o in un nome di
    file, e le risposte hanno un limite di 16 MB.
  - Al download il backend rilegge URL e hash da Hugging Face, fissati al
    commit corrente; non usa quelli arrivati dall'interfaccia.
  - L'integrità è garantita rispetto ai metadati di Hugging Face: un file
    alterato in transito o sul disco viene scartato. Non è garantita
    l'affidabilità dell'autore del repository. Un GGUF è un file di dati
    letto da llama.cpp, non codice eseguito; eventuali vulnerabilità del
    parser di llama.cpp restano comunque un rischio, da contenere
    aggiornando il motore.
  - Il registro `hub-models.json` viene ricontrollato a ogni lettura, e le
    voci manomesse sono ignorate.
- **Aggiornamenti dei modelli (ADR 0039).**
  - Una volta al giorno, solo con l'AI attiva sul motore integrato e se
    l'utente non l'ha spento, arrivano a `huggingface.co` i nomi dei
    repository dei modelli installati. Nessun dato delle note.
  - Una nuova versione viene solo proposta: niente viene scaricato senza
    conferma.
  - I nuovi file hanno la stessa verifica SHA-256 dei download. Si
    scaricano con un nome diverso dai file in uso, e i vecchi file vengono
    eliminati solo dopo la verifica.
  - Le sostituzioni dei file del catalogo (`curated-updates.json`) sono
    ricontrollate a ogni lettura: valgono solo per un file del catalogo
    attuale, con URL fissato a un commit e nome `hf-…`.
  - L'elenco delle versioni rifiutate contiene solo id e revisioni dei
    modelli.
  - `llama-server --list-devices`, usato per leggere le schede video, gira
    senza rete e con un tempo massimo.
  - Limite: dopo un arresto anomalo dell'app, il server può restare attivo
    fino alla chiusura manuale; resta comunque raggiungibile solo in
    locale e con la chiave.
- **Chiave API:** solo nel portachiavi di sistema (Secret Service /
  Credential Manager); mai nel database, nei backup, nei log o nel frontend.
  Se il portachiavi non è disponibile la chiave non viene salvata.
- **Taccuini esclusi:** le loro note non vengono inviate né indicizzate.
  Attività, eventi e promemoria collegati a quelle note non vengono inviati
  nemmeno come contesto della chat.
- **Attività, calendario e promemoria nella chat** (attivo per
  impostazione predefinita, disattivabile): titolo, stato, date, descrizione
  (al massimo 400 caratteri) e titolo della nota collegata degli elementi
  pertinenti, inclusi gli eventi dei calendari esterni sincronizzati. Usano
  al massimo metà del limite di contesto, compaiono nell'anteprima dei dati
  per i server remoti e sono riletti dal database al momento dell'invio
  (cestino ed esclusioni applicati di nuovo). La domanda è analizzata con
  regole locali, senza SQL costruito dal testo dell'utente.
- **Prompt injection:** il contenuto delle note è racchiuso in delimitatori
  che non può falsificare e dichiarato dato non attendibile; il modello non
  ha strumenti né accesso ai dati, e ogni risultato richiede conferma
  dell'utente prima di modificare una nota. Il testo inviato è sempre
  riletto dal database: il frontend passa solo riferimenti.
- **Indice semantico:** contiene vettori e posizioni, non copie del testo;
  segue la nota (eliminazione definitiva, cestino, esclusioni, cambio di
  modello) e si può cancellare dalle impostazioni. È incluso nei backup del
  database come il resto dei dati locali.
- **Cronologia AI:** domande, azioni e risposte restano nel database locale
  (e quindi nei backup), al massimo 1.000 voci; delle fonti si salvano solo
  nota e titolo, non il testo inviato. Si disattiva e si cancella dalle
  impostazioni; le voci di una nota eliminata perdono il collegamento.
- **Log:** gli errori del server sono accorciati e privati dei caratteri di
  controllo; non vengono registrati contenuti delle note né domande.
- **Limiti:** un server remoto riceve il testo inviato e può conservarlo
  secondo le proprie condizioni; un modello può produrre informazioni errate
  (le fonti citate servono a verificarle).

## Registrazione delle riunioni

ADR 0035.

- **Microfono:** solo dopo un'azione esplicita. Il gestore dei permessi
  della webview concede il microfono alla sola finestra principale mentre il
  pannello della registrazione è aperto; fotocamera e cattura dello schermo
  sono sempre negate.
- **Consenso e visibilità:** conferma obbligatoria di aver informato i
  partecipanti, indicatore persistente nel pannello e nella barra di stato,
  pannello non chiudibile durante la registrazione. Nessuna registrazione in
  background.
- **Audio:**
  - PCM in `recordings/` nella cartella dati (0700), id UUID validati
    (niente percorsi), blocchi limitati a 4 MB, durata massima 4 ore;
  - fuori dai backup e dalle esportazioni, salvo l'esportazione WAV chiesta
    dall'utente;
  - sincronizzato a registrazione conclusa (ADR 0037): metadati nei lotti,
    audio in parti da 4 MB come blob, cifrati come gli allegati se la
    libreria è cifrata, in chiaro altrimenti. Dai dispositivi remoti si
    accettano solo id UUID ed elenchi di hash SHA-256 validi; ogni parte è
    verificata con il suo hash e l'audio diventa disponibile solo se
    completo;
  - eliminabile in ogni momento, anche dagli altri dispositivi. I blob già
    scritti nella cartella della sincronizzazione restano, come quelli degli
    allegati.
- **Whisper (ADR 0036):**
  - `whisper-cli` è distribuito con l'app, con versione e impronta fissate;
  - viene avviato senza shell, con argomenti costruiti dall'app; la lingua
    è scelta da un elenco fisso e i «nomi e termini» sono ripuliti dai
    caratteri di controllo e limitati a 400 caratteri;
  - nessuna porta di rete;
  - il processo si chiude con l'app anche dopo un crash;
  - il WAV temporaneo e il risultato JSON vengono eliminati subito dopo,
    anche in caso di errore o annullamento.
- **Invio:**
  - con il motore integrato (Gemma o Whisper) l'audio resta sul
    dispositivo;
  - con un server compatibile OpenAI valgono `ensure_usable` (AI attiva e
    consenso per i server remoti) e le esclusioni dei taccuini;
  - i registri contengono solo numero di tratti e durata, mai testo o audio.

## Sincronizzazione tra dispositivi

- **In chiaro per impostazione predefinita:** la cartella contiene lotti
  JSON con il contenuto delle note e i blob degli allegati, leggibili dal
  servizio che la ospita. Lo dicono le impostazioni e la guida.
- **Cifratura con passphrase (facoltativa, ADR 0032):**
  - chiave casuale di 256 bit, cifrata con la passphrase in formato age
    (scrypt);
  - ogni file è cifrato con XChaCha20-Poly1305, con nonce casuale e dati
    associati (libreria e percorso): file spostati, sostituiti o alterati
    vengono rifiutati;
  - i nomi dei blob sono un HMAC dello SHA-256;
  - la passphrase deve avere almeno 12 caratteri e non viene mai salvata;
    la chiave sta nel portachiavi e viene cancellata disattivando la
    sincronizzazione;
  - le versioni senza supporto vedono il formato 2 e si fermano invece di
    scrivere in chiaro;
  - restano visibili numero, dimensione e date dei file e gli id casuali
    dei dispositivi;
  - cambiare passphrase non revoca un dispositivo che ha già la chiave.
- **Dati remoti non attendibili:**
  - ogni operazione viene validata (entità e colonne solo da un elenco
    fisso, chiavi controllate, query parametrizzate, nessuna struttura nei
    valori);
  - un'operazione non valida viene annullata con un savepoint e scartata
    senza lasciare stati parziali;
  - i lotti sono limitati a 64 MB, gli id di dispositivo e libreria devono
    essere UUID.
- **Allegati:**
  - nomi dei file verificati con le regole locali (niente percorsi);
  - contenuto copiato dai blob solo se lo SHA-256 corrisponde;
  - cartella degli allegati creata con permessi 0700.
- **Scritture atomiche** (file temporaneo e rinomina). Ogni dispositivo
  scrive solo nella propria cartella e i lotti sono immutabili.
- **Integrità:**
  - consegna causale, vincitore deterministico e versione perdente
    conservata;
  - un database copiato su due computer viene rilevato (lotti sconosciuti
    nella propria cartella) e la sincronizzazione si ferma.
- **Limiti:**
  - un dispositivo con accesso in scrittura alla cartella può proporre
    modifiche, come qualunque dispositivo dell'utente: non c'è
    autenticazione tra dispositivi oltre all'accesso alla cartella;
  - chi controlla la cartella controlla la libreria sincronizzata.

## Sincronizzazione con Dropbox

- **Accesso:** OAuth 2 con PKCE S256 nel browser di sistema; `state`
  verificato.
  - Il ritorno arriva solo su `http://localhost:41927/`, con listener
    attivo al massimo 5 minuti.
  - Nessun segreto dell'app; l'App key entra nella build e non è nel
    repository.
- **Permessi:** solo la cartella dell'app su Dropbox, con lettura e
  scrittura dei file e lettura dell'account per mostrarne l'indirizzo.
- **Token:**
  - il token di aggiornamento sta nel portachiavi
    (`greatnote-sync/dropbox-refresh`);
  - il token di accesso resta solo in memoria e viene rinnovato prima della
    scadenza;
  - nessun token nei log o nei messaggi d'errore;
  - lo scollegamento revoca il token presso Dropbox.
- **Rete:**
  - solo HTTPS verso le API ufficiali, nessun reindirizzamento;
  - argomenti dei percorsi costruiti solo con caratteri ASCII sicuri;
  - risposte limitate a 80 MB;
  - in caso di 429 o 5xx si riprova con attesa limitata.
- **Dati:** valgono le regole della sincronizzazione (dati remoti non
  attendibili, validazione, hash). I file su Dropbox sono in chiaro, salvo
  che l'utente scelga la cifratura con passphrase (ADR 0032).

## Calendari iCal

- **Indirizzo segreto:** resta nel portachiavi di sistema
  (`greatnote-calendar`, `ics-<id>`), mai nel database, nei backup, nei log
  o nei messaggi d'errore.
- **Rete:**
  - solo `https://` (`webcal://` viene convertito);
  - niente credenziali nell'indirizzo, nessun reindirizzamento;
  - risposte al massimo 16 MB;
  - un indirizzo che non restituisce un calendario non viene salvato.
- **Contenuto non attendibile:**
  - titoli e descrizioni sono mostrati come testo;
  - link accettati solo se `https://`;
  - colori validati;
  - ricorrenze limitate a 20.000 occorrenze e 50.000 periodi per regola,
    contro file ostili o enormi.
- **Integrità:** eventi in sola lettura; il database ne impedisce modifiche
  e cestino.

## Calendari esterni (Google, Microsoft)

- **Accesso:** OAuth 2.0 per app native con PKCE S256 e `state` casuale nel
  browser di sistema. Greatnote non vede mai la password.
  - Il ritorno arriva su loopback (`127.0.0.1` o `localhost`, porta casuale)
    e il listener resta attivo solo durante l'accesso, al massimo 5 minuti.
  - Le richieste con `state` diverso vengono ignorate.
- **Permessi minimi:**
  - Google: `calendar.events` e `calendar.calendarlist.readonly`;
  - Microsoft: `Calendars.ReadWrite`, `User.Read`, `offline_access`.
- **Registrazioni incorporate:**
  - gli ID dell'editore entrano nella build da variabili d'ambiente
    (`oauth.env` escluso da git, o segreti della CI), mai nel repository;
  - il segreto dei client desktop di Google è incluso nel programma, come
    previsto da Google per le app native, che lo considera non
    confidenziale: la protezione dell'accesso è data da PKCE e dal
    consenso dell'utente.
- **Segreti:**
  - il token di aggiornamento e l'eventuale segreto di una registrazione
    personale stanno nel portachiavi di sistema;
  - il token di accesso resta solo in memoria;
  - nel database ci sono solo ID client (non segreti), account, calendari
    ed eventi;
  - nessun token finisce nei log o nei messaggi d'errore.
- **Rete:**
  - solo HTTPS verso gli endpoint ufficiali, nessun reindirizzamento;
  - le pagine successive di Graph vengono seguite solo sullo stesso server;
  - risposte limitate a 16 MB.
- **Dati ricevuti:** titoli e descrizioni sono mostrati come testo, mai come
  HTML. I link agli eventi vengono aperti solo se `https://`. Colori dei
  calendari accettati solo nel formato `#rgb`/`#rrggbb`.
- **Integrità:** le modifiche usano `If-Match` sull'ETag e non sovrascrivono
  modifiche fatte altrove. Il database impedisce modifiche locali agli
  eventi esterni.
- **Revoca:**
  - lo scollegamento revoca il token presso Google;
  - per Microsoft, che non lo permette via API, la revoca va fatta
    dall'account;
  - in entrambi i casi il token viene cancellato dal portachiavi.
- **Limite:** con l'app Google in modalità "Test" il token scade dopo
  7 giorni. Chi registra l'app è l'utente stesso, che ne controlla le
  credenziali.

## Server MCP locale

- **Esposizione:** solo stdio. Il server è un processo avviato dal client
  MCP configurato dall'utente; non apre porte e non accetta connessioni di
  rete.
- **Permessi:** database aperto in sola lettura (`SQLITE_OPEN_READ_ONLY` e
  `query_only`) e cinque strumenti di lettura. Disattivato per
  impostazione predefinita; l'impostazione, riletta a ogni chiamata,
  revoca l'accesso immediatamente.
- **Modifiche (facoltative, ADR 0014 aggiornato):** con «Consenti anche le
  modifiche», disattivato per impostazione predefinita e riletto a ogni
  chiamata, compaiono quattro strumenti non distruttivi: `create_note`,
  `append_to_note` (aggiunge in fondo, non riscrive), `create_task`,
  `complete_task` (reversibile). Nessuno strumento elimina, sposta nel
  cestino o riscrive. Usano una connessione in scrittura separata, aperta
  solo allora e senza migrazioni; rispettano i taccuini esclusi; il testo
  passa dalla stessa conversione Markdown con whitelist delle importazioni
  e dalla validazione del documento; massimo 100 modifiche per avvio del
  client. Una modifica a una nota aperta nell'app non va persa: se l'app
  salva dalla versione precedente, quella MCP resta nella cronologia e tra
  i conflitti.
- **Richieste distruttive (facoltative):** con un terzo permesso,
  «Consenti anche di chiedere cestino e riscrittura», disattivato per
  impostazione predefinita e valido solo insieme alle modifiche, compaiono
  `trash_note`, `replace_note` e `request_status`. Il server non applica
  nulla: inserisce una richiesta in `mcp_requests` (al massimo 20 in
  attesa, scadenza 7 giorni, motivo limitato a 500 caratteri, testo
  convertito con la whitelist Markdown e validato) e risponde che serve la
  conferma. Solo l'app, su azione esplicita dell'utente dopo l'anteprima,
  la applica; nessuno strumento MCP può confermare. Prima di una riscrittura
  la versione attuale va sempre nella cronologia; il cestino resta
  reversibile. La richiesta passa a «confermata» prima di toccare la nota,
  così una doppia conferma non la applica due volte. La notifica di sistema
  mostra azione e titolo, mai il testo proposto; il registro contiene solo
  l'id della richiesta. Le richieste restano sul dispositivo (la
  sincronizzazione non le copia) e spariscono con l'eliminazione
  definitiva della nota.
- **Dati esposti:** note attive e archiviate, con taccuino, tag, date e
  testo delle immagini. Mai il cestino né i taccuini esclusi dall'AI, che
  non vengono nemmeno confermati come esistenti. Gli allegati non sono
  accessibili come file.
- **Input:** id validati come UUID (niente percorsi), query limitate a
  500 caratteri e analizzate dal parser della ricerca (nessuna
  concatenazione SQL), righe JSON oltre 1 MB rifiutate.
- **Prompt injection:** il contenuto delle note è dichiarato come dato non
  attendibile. Senza il permesso di modifica gli strumenti non possono
  agire sulle note; con il permesso una nota malevola potrebbe indurre il
  client a creare note o attività, mai a cancellarle: il danno massimo è
  limitato, visibile nel registro e annullabile. Con le richieste
  distruttive una nota malevola può al più far *proporre* un cestino o una
  riscrittura, che l'utente vede con l'anteprima e può rifiutare.
- **Registro:** `mcp-audit.jsonl` contiene strumento, esito, conteggio e
  id della nota o dell'attività letta, creata o modificata, mai testo di
  note o ricerche. Il file vive nella
  cartella dati (0700).
- **Limite:** ciò che il client legge può essere inviato al suo fornitore
  di AI secondo le sue condizioni. L'utente lo vede nelle impostazioni
  prima di attivare il server.

## Aggiornamenti in-app

- **Firma obbligatoria:** il pacchetto è installato solo se la firma
  minisign corrisponde alla chiave pubblica inclusa nell'app e indica la
  versione annunciata (`requireSignedVersion`, contro i ritorni a versioni
  vecchie). Endpoint solo `https`, fisso nella configurazione.
- **Chiave privata:** generata fuori dal repository, conservata come
  segreto di GitHub Actions e in un backup dell'utente; mai nel codice o
  nei log. La compromissione richiede una nuova chiave e un'installazione
  manuale (procedura in [UPDATES.md](./UPDATES.md)).
- **Superficie ridotta:** il plugin è compilato senza estrazione di archivi
  zip; il frontend non ha i permessi del plugin e usa solo quattro comandi
  Rust. Nelle build di sviluppo gli aggiornamenti sono disattivati.
- **Dati inviati:** la richiesta di `latest.json` e il download vanno a
  GitHub e contengono solo indirizzo IP, versione e sistema operativo
  (intestazioni standard); nessun dato delle note.
- **Pubblicazione:** il workflow crea release in bozza; nulla arriva agli
  utenti finché una persona non la pubblica.
- **Pacchetto Microsoft Store (ADR 0029):** il pacchetto MSIX è firmato
  da Microsoft dopo la certificazione. L'unica capability ristretta è
  `runFullTrust`. Note, allegati e backup stanno in
  `%USERPROFILE%\Greatnote` (ADR 0040), con i permessi del profilo
  dell'utente, e restano dopo la disinstallazione. Al primo avvio vi sono
  copiate le note dell'installazione da GitHub, aperte in sola lettura. In
  questa versione l'updater interno è disattivato.
- **Firma Authenticode (ADR 0028, non attiva):** se configurata, gli
  installer Windows e `greatnote-desktop.exe` sono firmati da SignPath solo per build del
  workflow su runner GitHub a partire da un tag, con approvazione manuale
  di ogni richiesta. Il token API di SignPath è un segreto di GitHub
  Actions; la chiave del certificato non lascia mai SignPath. I binari di
  llama.cpp restano non firmati (binari upstream). Dettagli in
  [CODE_SIGNING.md](./CODE_SIGNING.md).
- **`.rpm` senza firma OpenPGP:** l'aggiornamento esegue
  `pkexec rpm -U --nosignature` su un file scritto dai byte già verificati
  con la firma minisign, leggibile solo dall'utente e rimosso subito dopo.
  Il controllo OpenPGP di RPM è saltato perché i pacchetti non sono
  firmati; i digest restano verificati. Un processo dello stesso utente
  potrebbe sostituire il file tra la scrittura e l'installazione, come
  già avviene con il `.deb` installato dal plugin.
- **Limite:** gli installer non hanno un certificato di firma del codice;
  la firma minisign protegge il canale di aggiornamento, non la prima
  installazione scaricata a mano.
- **Android:** il plugin updater non esiste per Android. L'app legge lo
  stesso `latest.json` (solo `https`, reindirizzamenti consentiti solo verso
  `https`), accetta solo una versione strettamente più recente e scarica
  `Greatnote.arm64.apk` dalla stessa release (al più 300 MB) nella propria
  cache. L'autenticità la garantisce Android: un APK è installato come
  aggiornamento solo se è firmato con la stessa chiave dell'app installata,
  e sempre dopo la conferma dell'utente nell'installatore di sistema. La
  chiave di firma Android sta nei segreti di GitHub Actions e in un backup
  dell'editore. Il permesso `REQUEST_INSTALL_PACKAGES` serve solo a questo;
  Android chiede all'utente di concederlo la prima volta.
- **Android, promemoria in background:** il permesso
  `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` serve solo a mostrare la richiesta
  di sistema per l'esenzione dall'ottimizzazione della batteria, senza la
  quale alcuni telefoni cancellano i promemoria programmati. Decide
  l'utente, che può revocarla dalle impostazioni della batteria; Google
  Play limita questo permesso alle app che ne hanno bisogno per la loro
  funzione principale.
- **Android, versione di Google Play:** nessuno dei due permessi precedenti
  e nessun controllo o download di aggiornamenti (ADR 0043).

## Modalità in background (desktop)

Vedi ADR 0031.

- Spenta per impostazione predefinita. Attiva, Greatnote resta in
  esecuzione con un'icona nell'area di notifica: i dati sono gli stessi
  dell'app aperta, nessun servizio separato o porta di rete.
- L'avvio all'accesso scrive solo nella configurazione dell'utente
  (`~/.config/autostart/dev.greatnote.notes.desktop` su Linux, valore
  `Greatnote` in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
  su Windows), con il percorso dell'eseguibile tra virgolette ed escape
  secondo la specifica dei file `.desktop`. Disattivandolo la voce viene
  rimossa; disinstallando l'app su Linux il file resta (punta a un
  eseguibile che non c'è più e non ha effetti).
- Una sola istanza (plugin single-instance): su Linux il plugin usa un nome
  sul bus D-Bus di sessione, su Windows un mutex con nome; una seconda
  copia trasmette solo i suoi argomenti alla prima, che li usa unicamente
  per decidere se mostrare la finestra.

## Android (in sviluppo)

La versione Android non è ancora distribuita; queste sono le scelte già
applicate. Stato e prove in `docs/ANDROID_PORTING.md`.

- **Dati nella cartella privata dell'app**, non accessibile alle altre app.
  Nessun permesso di archiviazione viene richiesto: i file entrano ed escono
  solo dal selettore di sistema, un documento alla volta, per scelta
  dell'utente.
- **Backup automatico di Android disattivato** (`allowBackup="false"`): le
  note non vengono copiate nell'account Google. I backup sono quelli
  dell'app.
- **Copie temporanee.** I documenti scelti vengono copiati in
  `<cache>/transfer/` per essere letti dal core, e rimossi a fine
  operazione, all'annullamento e all'avvio. Un backup in chiaro scelto per
  il ripristino resta quindi in cache, in forma leggibile dalla sola app,
  fino a quel momento.
- **Apertura degli allegati.** L'altra app riceve la sola lettura di una
  copia del singolo allegato in `<cache>/open/`, tramite `FileProvider`. Il
  componente che la apre rifiuta ogni percorso fuori da quella cartella. La
  copia è rimossa alla successiva apertura e all'avvio.
- **Segreti** (token di Dropbox, in futuro chiave API dell'AI): preferenze
  cifrate con una chiave dell'Android Keystore, tramite
  `android-native-keyring-store`. Se il Keystore non è disponibile la
  funzione che richiede il segreto fallisce: non esiste un ripiego in chiaro.
- **Condivisione.** Il testo di una nota esce dall'app solo dal pannello
  «Condividi» di Android, dopo una scelta esplicita della nota e dell'app
  di destinazione.
- **Contenuti ricevuti da altre app.** Greatnote si offre nel pannello
  «Condividi» solo per testo, immagini PNG/JPEG/GIF, PDF e file di testo.
  I file vengono copiati in `<cache>/shared/` con un nome ripulito (al
  massimo 20 file, ciascuno troppo grande oltre 25 MB); il lato Rust legge
  solo file dentro quella cartella, ne riconosce il tipo dal contenuto e
  non dall'estensione (come ogni allegato) e cancella le copie. Una
  condivisione viene letta una volta sola, anche se Android ricrea
  l'activity.
- **Pagine web condivise** (`web_clip.rs`). Condividere un indirizzo fa
  scaricare la pagina dal sito, come aprirla nel browser ma senza cookie,
  script né immagini: il sito vede l'indirizzo IP e lo user agent
  `Greatnote`. Solo `http`/`https`, al massimo 5 MB e 20 secondi, 5
  reindirizzamenti HTTP e 2 con `<meta refresh>`. L'HTML passa dalla
  conversione dell'importazione (solo nodi ammessi, link sicuri), quindi
  nessuno script o stile della pagina finisce nella nota.
- **Plugin `fs`** attivo solo su Android e usato solo dal lato Rust: il
  frontend non ha alcun permesso sul filesystem.
- **Permessi dichiarati:** solo `INTERNET`, oggi non usato da nessuna
  funzione attiva su mobile (servirà a sincronizzazione, iCal e AI).

## Limiti e mitigazioni pianificate

- **Perdita o corruzione dati:** backup manuali/automatici con hash, backup
  prima delle migrazioni e dei ripristini, ripristino con rollback e
  controllo d'integrità sono disponibili. **I backup interni non sono
  cifrati**: chi accede alla cartella dati legge note e allegati, come per il
  database attivo (si raccomanda la cifratura del disco).
- **Copie di backup fuori dal computer:** "Copia cifrata…" usa age v1 con
  scrypt (libreria `age`, nessuna crittografia proprietaria). Password di
  almeno 10 caratteri, mai salvata né registrata; nessun recupero se persa.
  In ripristino la decifratura avviene in un file temporaneo 0600 nella
  cartella dati, eliminato dopo l'uso o al riavvio successivo. Il work factor
  scrypt accettato è limitato per evitare file ostili che esauriscano
  CPU/memoria. Restano in chiaro: dimensione approssimativa del backup e nome
  del file scelto. La password attraversa l'IPC locale e non viene azzerata
  in memoria in modo garantito (ADR 0006).
- **Contenuti ostili:** il contenuto persistito è JSON strutturato, non HTML
  arbitrario. Allegati testuali non vengono renderizzati come HTML; i formati
  binari supportati sono aperti con il programma di sistema solo dopo
  conferma e controllo d'integrità. L'importazione HTML è sanificata per
  costruzione ed è coperta da test con contenuti ostili.
- **File system:** i nomi utente non determinano il percorso fisico; la
  directory allegati usa permessi restrittivi e rifiuta symlink. La verifica
  di hash precede l'apertura e quella del percorso precede la rimozione.
- **Dipendenze:** `cargo audit` (job `rust-audit` della CI) e `npm audit`
  falliscono in presenza di vulnerabilità note; la
  [checklist di rilascio](./RELEASE_CHECKLIST.md) li esegue prima di ogni
  versione. Il 2026-10-21 l'audit ha segnalato RUSTSEC-2026-0381 e
  RUSTSEC-2026-0382 (catena dei certificati nel TLS di `ureq`), corretti
  aggiornando `webpki-roots` a 1.0.10 e `rustls-webpki` a 0.103.16. Il
  2026-11-10 ha segnalato RUSTSEC-2026-0459 (CVE nella SQLite inclusa in
  `libsqlite3-sys`), corretto passando a `rusqlite` 0.42, e
  RUSTSEC-2026-0414/0433 (`pulldown-cmark` con i wikilink, estensione che
  Greatnote non attiva), corretti con la 0.13.6. RUSTSEC-2026-0387
  (`crypto-bigint` 0.5.5, operazioni non a tempo costante) non ha una
  versione corretta raggiungibile: arriva da `age` attraverso `p256`, che
  Greatnote non usa perché cifra solo con passphrase (scrypt). Lo stesso vale
  per RUSTSEC-2026-0620 (`curve25519-dalek` 4.1.3, errore di calcolo nel
  backend AVX-512, corretto in 5.1.0): arriva da `age` attraverso
  `x25519-dalek`, cioè dalle chiavi X25519 di age, che Greatnote non usa.
  Sono le due eccezioni in `.cargo/audit.toml`, da togliere quando `age`
  aggiorna le dipendenze. Restano
  avvisi non bloccanti su dipendenze di Tauri/GTK, D-Bus e `age`, elencati
  nella checklist.
- **Ripristino con sincronizzazione attiva:** un backup più vecchio
  dell'ultima sincronizzazione riporterebbe indietro i numeri di sequenza
  del dispositivo; la sincronizzazione si ferma (`DuplicateDevice`) senza
  scrivere nella cartella, finché l'utente non assegna una nuova identità.
  Coperto da test.
- **Logging:** non registrare titoli, contenuti, percorsi personali o segreti.
- **Permessi:** mantenere le capability Tauri minime e non esporre origini
  remote.

## Segnalazione vulnerabilità

Fino alla pubblicazione di un canale dedicato, segnalare privatamente al
manutentore del progetto; non allegare note o dati personali alla segnalazione.
