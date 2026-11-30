# ADR 0037: sincronizzazione delle registrazioni delle riunioni

- **Stato:** accettata
- **Data:** 2026-11-30
- **Aggiorna:** ADR 0035 (l'audio restava solo sul dispositivo)

## Contesto

Con l'ADR 0035 l'audio delle riunioni restava sul dispositivo che lo aveva
registrato. I metadati erano in un file JSON accanto all'audio. Nell'uso
reale questo non basta:

- si registra spesso dal telefono, dove l'AI locale non c'è, e si vorrebbe
  trascrivere sul computer;
- eliminare la nota su un altro dispositivo lasciava l'audio sul telefono
  senza che il computer ne sapesse nulla.

L'utente ha chiesto che le registrazioni si sincronizzino come le note.

Vincoli:

- un'ora di audio occupa circa 115 MB (PCM 16 bit, 16 kHz, mono);
- l'upload semplice di Dropbox accetta al massimo 150 MB;
- i blob della sincronizzazione vengono letti per intero in memoria, anche
  per cifrarli;
- una registrazione in corso cambia ogni pochi secondi.

## Decisione

- **Metadati nel database.** La tabella `recordings` (migrazione 20) prende
  il posto dei file JSON. È sincronizzata come le altre (trigger su
  `sync_dirty`, `tables::TABLES`).
  - `note_id` non ha vincoli: la registrazione sopravvive alla nota, e la
    pagina «Registrazioni» lo segnala.
  - All'avvio i file JSON del vecchio formato vengono importati nel database
    e poi eliminati (`meeting::import_legacy`).
- **Solo registrazioni concluse.** `audio_parts` resta NULL finché la
  registrazione è in corso, e il filtro della tabella (`audio_parts IS NOT
  NULL`) la tiene fuori dalla sincronizzazione.
  - Una registrazione si conclude all'inizio della trascrizione o
    dell'esportazione (`meeting::finish`).
  - Quelle interrotte da una chiusura inattesa si concludono all'avvio
    successivo (`finish_interrupted`).
  - Una registrazione conclusa non accetta altro audio.
- **Audio a parti.**
  - `finish` divide il file in parti da 4 MB (circa 2 minuti) e salva
    nell'elenco JSON `audio_parts` l'SHA-256 di ogni parte.
  - Ogni parte è un blob della sincronizzazione, cifrato come gli allegati
    quando la libreria è cifrata.
  - Il caricamento avviene prima del lotto che riferisce la registrazione,
    una parte alla volta, saltando quelle già presenti. Un'interruzione
    riprende così dalla prima parte mancante, e nessun file supera i limiti
    dei servizi.
- **Download che si ripara da solo.**
  - A ogni giro la sincronizzazione cerca le registrazioni concluse il cui
    audio qui manca o ha una dimensione diversa: arrivate da un altro
    dispositivo, o rimaste senza audio dopo il ripristino di un backup.
  - Le parti vengono verificate con il loro hash e unite in
    `<id>.pcm.download`, che diventa l'audio solo se è completo.
  - Se manca ancora una parte, si riprova al giro successivo. Non serve una
    tabella dei download in sospeso.
- **Eliminazione.** Eliminare una registrazione elimina la riga. Il
  tombstone arriva agli altri dispositivi, che rimuovono anche l'audio dopo
  il commit, come per gli allegati.
- **Validazione dei dati remoti.**
  - Gli id sono UUID, quindi nessun percorso.
  - L'elenco delle parti accetta solo hash esadecimali minuscoli di 64
    caratteri, al massimo quante parti servono per 4 ore.
  - La dimensione deve coincidere con quella dei byte ricevuti.

## Alternative considerate

- **Audio come allegato della nota.** Gli allegati hanno un limite di
  25 MiB e un ciclo di vita legato alla nota. Proprio questo legame era
  il problema da risolvere.
- **Un solo blob per registrazione.** Supera il limite di Dropbox oltre
  circa 80 minuti, va tenuto tutto in memoria e un'interruzione riparte da
  zero.
- **Compressione (Opus, FLAC).** Ridurrebbe molto lo spazio: Opus porta
  un'ora a pochi MB. Richiede però una libreria nativa (libopus) o un
  codificatore in più, da verificare su Linux, Windows e Android. Le parti
  sono indipendenti dal formato, quindi la compressione si può aggiungere
  in seguito.
- **Download solo su richiesta.** Risparmierebbe dati mobili, ma
  complica l'interfaccia e il primo caso d'uso: registrare sul telefono e
  trascrivere sul computer. È rimandato.

## Conseguenze e limiti

- **Spazio.** L'audio occupa circa 115 MB per ora nella cartella o su
  Dropbox, e lo stesso su ogni dispositivo, telefoni compresi.
- **Blob non rimossi dalla cartella.** Come per gli allegati, i blob di
  una registrazione eliminata restano nella cartella della sincronizzazione:
  un altro dispositivo potrebbe ancora riferirli. Una pulizia sicura dei blob
  non più riferiti è un lavoro a parte.
- **Backup.** L'audio resta fuori dai backup, per dimensione; i metadati vi
  entrano. Dopo un ripristino la sincronizzazione riscarica l'audio delle
  registrazioni concluse.
- **Note eliminate.** La registrazione resta su tutti i dispositivi. Dalla
  pagina «Registrazioni» si trascrive in una nuova nota o si elimina.
