# ADR 0042: novità della versione nell'app

- **Stato:** accettata
- **Data:** 2026-12-14

## Contesto

Dopo un aggiornamento l'utente non sa cosa è cambiato, a meno di aprire la
pagina delle release. Le note di ogni versione esistono già: sono le sezioni
di `CHANGELOG.md`, da cui la CI ricava anche il testo delle release.

## Decisione

- **Fonte unica.** `CHANGELOG.md` è incluso nel binario
  (`include_str!`, modulo `release_notes`) e diviso nelle sezioni
  `## X.Y.Z — AAAA-MM-GG`. «Non rilasciato» non compare. Nessuna richiesta
  di rete: le novità si leggono anche offline.
- **Ultima versione vista** nella tabella `settings`
  (`release_notes_seen`). All'avvio la finestra principale chiede
  `whats_new` e, se ci sono versioni più recenti di quella vista (fino a
  quella installata, al massimo 10), apre il dialog **Novità della
  versione** dopo un breve ritardo. Chiudendolo, la versione installata
  diventa quella vista; le finestre delle singole note non lo aprono.
- **Prima installazione.** Senza valore salvato e senza note non c'è nulla
  di nuovo da mostrare: la versione viene solo registrata. Con delle note,
  l'utente arriva da una versione precedente a questa funzione e vede le
  novità della versione installata.
- **Menu Aiuto › Novità della versione** mostra tutto il changelog incluso:
  la versione più recente aperta, le altre in sezioni comprimibili.
- **Visualizzazione sicura.** Le note passano dalla stessa conversione
  Markdown → documento delle risposte AI e sono disegnate solo con elementi
  React dei nodi ammessi: nessun HTML del changelog arriva alla pagina.

## Conseguenze

- Il changelog è scritto in italiano; in inglese il dialog lo segnala.
- Le voci del changelog diventano testo rivolto agli utenti: vanno scritte
  in modo comprensibile e senza informazioni non pubbliche.
- Un ritorno a una versione precedente non mostra novità; al successivo
  aggiornamento ricompaiono quelle delle versioni nuove.
