# ADR 0041: testi più lunghi del contesto del modello

- **Stato:** accettata
- **Data:** 2026-12-11

## Contesto

La trascrizione di un'ora di riunione supera i 50.000 caratteri. Le modifiche
AI rifiutavano i testi oltre i 30.000, e **Estrai attività** li tagliava
senza avvisare. Anche sotto quel limite il testo poteva non entrare: con le
impostazioni predefinite il motore integrato ha un contesto di 8.192 token,
da dividere tra istruzioni, testo e risposta.

## Decisione

- **Parti** (`ai::long_text`). Il testo viene diviso ai confini dei
  paragrafi. Una parte è al massimo 3/4 di `max_context_chars`, da cui il
  motore integrato ricava il contesto, e mai più di 16.000 caratteri: resta
  spazio per una risposta lunga quanto il testo. Con Claude Code, che ha un
  contesto ampio, è di 30.000 caratteri.
- **Due strategie**, secondo l'azione (`TransformAction::condenses`):
  - le azioni che riscrivono (correggi, riscrivi, espandi, traduci,
    formatta) elaborano ogni parte e le riuniscono in ordine;
  - quelle che condensano (riassumi, elenco, tabella, decisioni e azioni)
    ricavano un risultato da ogni parte e poi li uniscono, a gruppi se non
    stanno in una richiesta.
- **Richiesta libera.** Dal testo della richiesta non si capisce in modo
  affidabile quale strategia serva: con un testo lungo la sceglie l'utente.
- **Niente perdite silenziose.**
  - Se il server rifiuta il testo o la risposta è troncata
    (`finish_reason: length`), si ricomincia con parti grandi la metà.
  - Una parte senza risposta è un errore: unire le altre la farebbe sparire
    dalla nota.
  - Risultati parziali troppo lunghi per essere uniti vengono mostrati tutti,
    in ordine.
- **Limite totale** di 400.000 caratteri, circa otto ore di parlato.

## Conseguenze

- Più richieste per lo stesso testo: più attesa con i modelli locali, più
  costo con quelli a pagamento. Avanzamento e annullamento restano
  disponibili.
- L'unione dipende dal modello: con quelli piccoli può restare qualche
  ripetizione.
- **Suggerisci tag** usa solo l'inizio delle note lunghe, sufficiente per
  classificarle. Il confronto tra versioni resta limitato a 15.000 caratteri
  per versione.
