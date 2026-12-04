# ADR 0038: testo dei PDF allegati per la ricerca e l'assistente AI

- **Stato:** accettata
- **Data:** 2026-12-04

## Contesto

Il testo degli allegati entrava nella ricerca e nell'assistente AI solo per
le immagini, tramite OCR (Tesseract o un modello con visione). I PDF
allegati, spesso contratti, bollette o manuali, restavano trovabili solo
per nome. L'utente ha chiesto di poter cercare con l'AI anche nei PDF.

Vincoli:

- la maggior parte dei PDF contiene già il testo: leggerlo non richiede né
  AI né rete;
- i PDF scansionati contengono solo immagini delle pagine;
- un PDF arriva da fuori (allegato, importazione, sincronizzazione) ed è un
  formato complesso: va trattato come input ostile;
- nessuna libreria nativa in più da distribuire su Linux, Windows e Android.

## Decisione

- **Libreria.** `pdf-extract` 0.12 (MIT, puro Rust), che usa `lopdf` (MIT),
  per il testo; con lo stesso `lopdf` si leggono le immagini delle pagine.
  Modulo `src/pdf_text.rs`.
- **Stesse colonne dell'OCR.** Il testo va in `attachments.ocr_text`, già
  sincronizzato, ricercabile (`search_text`) e usato dall'indice AI. Nessuna
  migrazione.
  - Motore `PDF` se tutte le pagine hanno testo; `PDF + <motore>` se alcune
    pagine sono state lette con l'OCR.
  - Stato intermedio: testo trovato ma pagine scansionate da leggere
    (`ocr_status` NULL, `ocr_engine` = `PDF`). Il testo è già ricercabile e
    usato dall'assistente; il PDF resta tra quelli «da leggere» con l'OCR.
- **Lettura in background, sul dispositivo.** Un thread
  (`spawn_pdf_text_worker`) legge il testo dei PDF mai letti: all'avvio
  (anche quelli allegati prima di questa funzione), dopo un nuovo allegato
  PDF, dopo un'importazione e dopo ogni sincronizzazione. Niente AI, niente
  rete, nessun consenso necessario.
  - Salva solo se il PDF è ancora da leggere, nella stessa transazione: una
    lettura manuale o il risultato arrivato da un altro dispositivo non
    vengono mai sovrascritti.
  - Un PDF illeggibile o protetto viene segnato come non riuscito, per non
    riprovarlo a ogni avvio; si può rileggere a mano.
  - A fine lettura l'evento `attachment-text-updated` aggiorna il pannello
    allegati della nota aperta.
- **Pagine scansionate con l'OCR esistente.** «Leggi le pagine
  scansionate», la lettura di tutti gli allegati e la lettura automatica
  all'allegato passano ogni pagina senza testo (meno di 20 caratteri
  alfanumerici) al motore configurato, come un'immagine. Al massimo 200
  pagine per PDF.
  - Pagina fatta di una sola immagine: passata così com'è se JPEG, oppure
    convertita in PNG se 8 bit grigia o RGB, non compressa o Flate.
  - Pagina composta da più immagini, o in un formato che va decodificato
    (CCITT): viene ricomposta come la disegna un lettore PDF, in scala di
    grigi a 300 dpi (`pdf_text/compose.rs`). È il caso degli scanner che
    comprimono con MRC: uno sfondo JPEG (anche dentro Flate) e il testo in
    maschere CCITT G4 colorate, ognuna nella sua posizione. Nessuna delle
    immagini, da sola, contiene la pagina leggibile.
  - Il compositore gestisce le trasformazioni senza rotazione, il colore
    di riempimento delle maschere, i form XObject annidati (fino a 4
    livelli), JPEG, CCITT G3 (1D) e G4 (crate `fax`, MIT, già nel lockfile
    tramite `tiff`), pixel grezzi o Flate a 1 o 8 bit.
- **Difese contro PDF ostili.**
  - Prima dell'analisi, tutti i flussi Flate vengono decompressi con un
    budget complessivo di 256 MiB, contro le «zip bomb».
  - L'analisi gira in un thread separato con `catch_unwind` e un limite di
    90 secondi: un panic o un ciclo infinito della libreria non blocca
    l'app.
  - PDF cifrati: si prova solo la password vuota (permessi senza password
    di apertura), altrimenti l'errore «PDF protetto».
  - Il testo estratto è un dato non attendibile, come quello delle
    immagini: l'assistente non ne segue le istruzioni.

## Alternative considerate

- **`pdftotext` (Poppler) o PDFium.** Più accurati sui layout complessi, ma
  sono librerie native da distribuire e aggiornare su tre piattaforme.
- **Rasterizzare le pagine scansionate.** Servirebbe un motore di rendering
  (PDFium, MuPDF). Prendere l'immagine incorporata copre il caso comune
  (una scansione per pagina) senza dipendenze native.
- **Mandare il PDF intero a un modello AI.** Invierebbe documenti a un
  provider per un lavoro che quasi sempre si fa in locale.

## Conseguenze e limiti

- Layout a colonne e tabelle possono uscire con un ordine di lettura
  imperfetto; per la ricerca e l'assistente basta di solito.
- Pagine scansionate con immagini in formati non supportati (JBIG2,
  JPEG 2000, CCITT G3 bidimensionale, 16 bit, spazi colore indicizzati) o
  ruotate restano non lette. Se nessuna pagina scansionata si può preparare,
  la lettura finisce con un errore visibile invece che con un testo vuoto.
- Nella 0.2.22 il compositore mancava, e le pagine MRC davano un PDF
  «letto» senza testo. Questi PDF vengono rimessi automaticamente tra
  quelli da leggere (`reset_empty_pdf_readings`).
- PDF cifrati con password vuota: i loro flussi vengono decifrati dalla
  libreria e non passano per il budget di decompressione; restano il
  limite di tempo e il limite di 25 MiB degli allegati.
- Il testo di un PDF letto su un dispositivo arriva agli altri con la
  sincronizzazione; un dispositivo con una versione precedente lo usa già
  per la ricerca.
