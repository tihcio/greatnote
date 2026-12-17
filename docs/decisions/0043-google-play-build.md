# ADR 0043: build Android per Google Play

- **Stato:** accettata
- **Data:** 2026-12-15

## Contesto

L'APK allegato alle release di GitHub si aggiorna da solo: scarica il nuovo
APK e apre l'installatore di Android (`REQUEST_INSTALL_PACKAGES`). Chiede
inoltre l'esenzione dall'ottimizzazione della batteria per i promemoria
(`REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`). Google Play non consente alle app
di aggiornarsi fuori dallo store e limita entrambi i permessi.

## Decisione

- **Una variabile di compilazione**, `GREATNOTE_ANDROID_STORE=1`, produce la
  versione per lo store. La leggono `src-tauri/build.rs` (`cfg(play_store)`)
  e `app/build.gradle.kts`. Senza, si ottiene la versione di GitHub.
- **Permessi:** i due permessi stanno in
  `app/src/github/AndroidManifest.xml`, unito al manifest principale solo
  nella versione di GitHub.
- **Aggiornamenti:** con `cfg(play_store)` l'app non controlla e non scarica
  nulla; Impostazioni › Aggiornamenti dice che aggiorna lo store.
- **Batteria:** senza il permesso, l'avviso nei promemoria apre le
  informazioni dell'app e spiega di scegliere Batteria › Senza limitazioni.
- **CI:** il job `android` compila l'APK per GitHub e poi
  `Greatnote-GooglePlay.aab`, e si ferma se il manifest dell'AAB contiene
  uno dei due permessi.
- **Architetture:** l'AAB contiene le librerie arm64 e armv7, perché alcuni
  telefoni con processore a 64 bit hanno Android a 32 bit. Play consegna a
  ogni telefono solo la sua. L'APK di GitHub resta solo arm64.

## Alternative scartate

- *Product flavor di Gradle:* la CLI di Tauri usa già i flavor per le
  architetture e si aspetta nomi e cartelle fissi.
- *Togliere la funzione ovunque:* chi installa da GitHub perderebbe gli
  aggiornamenti.

## Conseguenze

- Identificatore e numero di versione sono gli stessi. Si passa da una
  versione all'altra senza perdere le note solo se la chiave di firma
  dell'app in Play è la stessa dell'APK di GitHub.
- Su alcuni telefoni l'esenzione dalla batteria richiede un passaggio in
  più nella versione dello store.
