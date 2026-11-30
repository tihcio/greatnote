BEGIN IMMEDIATE;

-- Registrazioni delle riunioni (ADR 0035, ADR 0037). L'audio resta nella
-- cartella `recordings/` dei dati; qui ci sono i metadati, sincronizzati
-- con gli altri dispositivi. `audio_parts` è l'elenco JSON degli hash
-- SHA-256 delle parti dell'audio (blob della sincronizzazione): resta NULL
-- finché la registrazione non è conclusa, e una registrazione in corso non
-- viene sincronizzata. `note_id` non ha vincoli: la registrazione resta
-- anche se la nota viene eliminata, e la pagina "Registrazioni" lo segnala.
CREATE TABLE recordings (
    id TEXT PRIMARY KEY NOT NULL,
    note_id TEXT,
    started_at TEXT NOT NULL,
    duration_seconds REAL NOT NULL DEFAULT 0,
    size_bytes INTEGER NOT NULL DEFAULT 0 CHECK (size_bytes >= 0),
    audio_parts TEXT,
    language TEXT NOT NULL DEFAULT 'it',
    terms TEXT NOT NULL DEFAULT '',
    transcribed INTEGER NOT NULL DEFAULT 0 CHECK (transcribed IN (0, 1)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX recordings_note ON recordings(note_id);

CREATE TRIGGER sync_recordings_insert AFTER INSERT ON recordings
WHEN (SELECT applying FROM sync_control WHERE id = 1) = 0
BEGIN
    INSERT INTO sync_dirty (entity, entity_key)
    SELECT 'recordings', NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'recordings' AND entity_key = NEW.id);
END;

CREATE TRIGGER sync_recordings_update AFTER UPDATE ON recordings
WHEN (SELECT applying FROM sync_control WHERE id = 1) = 0
BEGIN
    INSERT INTO sync_dirty (entity, entity_key)
    SELECT 'recordings', NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'recordings' AND entity_key = NEW.id);
END;

CREATE TRIGGER sync_recordings_delete AFTER DELETE ON recordings
WHEN (SELECT applying FROM sync_control WHERE id = 1) = 0
BEGIN
    INSERT INTO sync_dirty (entity, entity_key)
    SELECT 'recordings', OLD.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'recordings' AND entity_key = OLD.id);
END;

PRAGMA user_version = 20;
COMMIT;
