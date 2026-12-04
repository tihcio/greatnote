# ADR 0039: aggiornamenti dei modelli del motore AI integrato

- **Stato:** accettata
- **Data:** 2026-12-04

## Contesto

I modelli del motore integrato (ADR 0020, 0021) sono fissati a un commit di
Hugging Face e al loro SHA-256. Così un file non cambia mai da solo, ma
non c'era nemmeno un modo di sapere che ne esiste una versione nuova:
l'utente restava sulla versione scaricata finché uno sviluppatore non
aggiornava il catalogo in una release dell'app. L'utente ha chiesto un
avviso che proponga di installare le nuove versioni.

Un controllo reale del 2026-12-04 ha trovato tre nuove versioni nel
catalogo curato: il proiettore di Gemma 4 E2B, quello di Gemma 4 E4B e
Qwen3.5 0.8B. I file di Gemma 4 E4B e E2B usati per la chat erano invece
invariati.

## Decisione

- **Cosa è un aggiornamento.** Per ogni file di un modello installato si
  legge la revisione corrente del suo repository (`/api/models/<repo>`) e
  l'elenco dei file a quella revisione (`/tree/<rev>?recursive=true`). C'è
  un aggiornamento se nella nuova revisione **lo stesso percorso** ha uno
  **SHA-256 diverso**. Una nuova revisione con gli stessi file (README,
  altre quantizzazioni) non conta. Un file rinominato o tolto non ha un
  successore sicuro: il modello resta alla versione installata. Modulo
  `src/ai/builtin/updates.rs`.
- **Quali modelli.** Tutti quelli installati, del catalogo curato e da
  Hugging Face, Whisper compreso (file `.bin`). Ogni repository viene letto
  una volta per controllo.
- **Quando.** Un thread controlla in background al più una volta ogni 24
  ore, a partire da 3 minuti dopo l'avvio, e solo se l'AI è attiva con il
  motore integrato. Il controllo automatico si spegne nelle impostazioni,
  e **Controlla ora** funziona anche da spento. L'ora dell'ultimo
  controllo è salvata, così un riavvio non provoca un nuovo controllo.
- **Mai senza conferma.** Gli aggiornamenti trovati arrivano
  all'interfaccia con l'evento `ai-model-updates`, che chiede **Installa**
  o **Non ora**. «Non ora» memorizza `id@revisione` (le ultime 50): quella
  versione non viene più chiesta, ma resta installabile da Impostazioni ›
  AI con **Aggiorna**. Le preferenze sono in `settings` con chiave
  `ai.model_updates` e riguardano solo questo dispositivo.
- **Installazione senza interruzioni.** I nuovi file si scaricano accanto
  ai vecchi, con un nome legato a repository e revisione (`hf-<hash>-…`),
  quindi mai sopra un file in uso. Si usano lo stesso download, la ripresa
  e la verifica SHA-256 dei modelli. Solo a download verificato:
  1. la nuova versione viene registrata;
  2. i server vengono fermati, perché su Windows un file aperto non si
     elimina;
  3. i vecchi file non più usati da nessun modello vengono eliminati.

  Se il download fallisce o viene interrotto, resta in uso la versione
  precedente.
- **Catalogo curato.** Il catalogo è nel codice e non cambia. Le nuove
  versioni sono in `curated-updates.json`, nella cartella dei modelli: ogni
  voce sostituisce un file del catalogo, riconosciuto dal suo SHA-256
  originale.
  - Un secondo aggiornamento resta legato allo stesso file del catalogo.
  - Un file condiviso, come Gemma 4 E2B per chat, immagini e audio, viene
    aggiornato per tutti i modelli che lo usano, e la stessa proposta non
    compare due volte.
  - Quando una release dell'app cambia il file del catalogo, la voce non
    vale più: viene tolta e i suoi file eliminati.
- **Modelli da Hugging Face.** Vengono registrati di nuovo nel registro
  (`hub-models.json`) con la nuova revisione e i nuovi file.
- **Tornare indietro.** Le versioni nuove dei modelli curati non sono
  state provate con il `llama-server` distribuito, e la richiesta lo dice.
  Eliminare un modello curato dimentica le sue versioni nuove, se nessun
  altro modello installato le usa: riscaricandolo si torna alla versione
  del catalogo.

## Conseguenze

- Le nuove versioni arrivano senza aspettare una release, ma possono
  richiedere un llama.cpp più recente di quello incluso. Rimedio:
  eliminare il modello e riscaricarlo. Non c'è un ripristino automatico
  della versione precedente, perché tenerla raddoppierebbe lo spazio.
- A `huggingface.co` arrivano, una volta al giorno, i nomi dei repository
  dei modelli installati. Mai dati delle note.
- L'integrità resta quella dei download (ADR 0021): SHA-256 dai metadati
  di Hugging Face. Un autore che pubblica un file nuovo nello stesso
  percorso può proporre un aggiornamento, ma niente viene installato senza
  conferma.
- L'elenco dei file è letto con una sola richiesta, senza paginazione. I
  repository dei modelli hanno poche decine di file; uno con più di mille
  potrebbe non mostrare un aggiornamento.

## Alternative scartate

- **Aggiornamento automatico senza chiedere.** Scaricherebbe gigabyte
  all'insaputa dell'utente e cambierebbe il comportamento dell'AI senza
  preavviso.
- **Confrontare solo la revisione del repository.** Proporrebbe un
  aggiornamento a ogni modifica del README o a ogni nuova quantizzazione.
- **Sovrascrivere i file del catalogo con lo stesso nome.** Il file in uso
  verrebbe sostituito durante il download, e su Windows la sostituzione
  fallisce.
