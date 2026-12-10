//! Spostamento dei dati dalla cartella usata prima del cambio di nome.
//!
//! La cartella dati nuova può esistere già prima che il database venga
//! aperto (il motore web vi crea le proprie cache), quindi la decisione si
//! basa sul database e non sull'esistenza della cartella. Vengono spostati
//! solo i file dell'app; le cache del motore web restano nella cartella
//! precedente.
//!
//! La versione del Microsoft Store usa una cartella diversa da quella degli
//! installer (ADR 0040): [`import_other_installation`] vi copia le note la
//! prima volta, senza modificare l'altra installazione.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use rusqlite::{Connection, OpenFlags};
use uuid::Uuid;

use crate::{
    backup::private_directory,
    storage::{StorageError, configure_connection, open_and_migrate},
};

pub const DATABASE_FILE: &str = "gna.sqlite3";
/// Voci appartenenti all'app, nell'ordine in cui vengono spostate.
const DATA_ENTRIES: [&str; 6] = [
    DATABASE_FILE,
    "gna.sqlite3-journal",
    "gna.sqlite3-wal",
    "gna.sqlite3-shm",
    "attachments",
    "backups",
];

/// Tabelle con i dati dell'utente: se sono tutte vuote il database è nuovo.
const USER_TABLES: [&str; 8] = [
    "notes",
    "notebooks",
    "spaces",
    "tags",
    "note_drafts",
    "tasks",
    "events",
    "recordings",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyMigration {
    /// Nessun database nella cartella precedente.
    NotNeeded,
    /// Entrambe le cartelle contengono dati: nessuna modifica.
    BothContainData,
    /// Dati spostati; l'eventuale database vuoto è conservato in `set_aside`.
    Moved { set_aside: Option<PathBuf> },
}

fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

/// Vero solo se il database non contiene alcun dato dell'utente. In caso di
/// dubbio (errore di lettura, schema inatteso) restituisce falso.
fn is_pristine_database(path: &Path) -> bool {
    let Ok(connection) = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return false;
    };
    USER_TABLES.iter().all(|table| {
        connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get::<_, i64>(0)
            })
            .is_ok_and(|count| count == 0)
    })
}

/// Sposta database, allegati e backup da `legacy` a `current` quando
/// `current` non contiene ancora dati dell'utente. Un database nuovo ma vuoto
/// viene spostato in una sottocartella `.replaced-<id>` invece di essere
/// eliminato. Se uno spostamento fallisce, quelli già eseguiti vengono
/// annullati e l'errore viene restituito.
pub fn migrate_legacy_data_directory(
    legacy: &Path,
    current: &Path,
) -> Result<LegacyMigration, StorageError> {
    if legacy == current || !is_regular_file(&legacy.join(DATABASE_FILE)) {
        return Ok(LegacyMigration::NotNeeded);
    }
    let current_database = current.join(DATABASE_FILE);
    let current_has_database = fs::symlink_metadata(&current_database).is_ok();
    if current_has_database
        && !(is_regular_file(&current_database) && is_pristine_database(&current_database))
    {
        return Ok(LegacyMigration::BothContainData);
    }
    private_directory(current)?;

    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let result = (|| -> Result<Option<PathBuf>, StorageError> {
        let set_aside = if current_has_database {
            let aside = current.join(format!(".replaced-{}", Uuid::new_v4().simple()));
            private_directory(&aside)?;
            for entry in DATA_ENTRIES {
                let source = current.join(entry);
                if fs::symlink_metadata(&source).is_ok() {
                    let target = aside.join(entry);
                    fs::rename(&source, &target)?;
                    moved.push((source, target));
                }
            }
            Some(aside)
        } else {
            for entry in DATA_ENTRIES {
                if fs::symlink_metadata(current.join(entry)).is_ok() {
                    return Err(StorageError::Io(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        crate::tr!(
                            "la cartella dati contiene già {entry}",
                            "the data folder already contains {entry}"
                        ),
                    )));
                }
            }
            None
        };
        for entry in DATA_ENTRIES {
            let source = legacy.join(entry);
            if fs::symlink_metadata(&source).is_ok() {
                let target = current.join(entry);
                fs::rename(&source, &target)?;
                moved.push((source, target));
            }
        }
        Ok(set_aside)
    })();

    match result {
        Ok(set_aside) => Ok(LegacyMigration::Moved { set_aside }),
        Err(error) => {
            for (source, target) in moved.iter().rev() {
                if let Err(undo) = fs::rename(target, source) {
                    tracing::error!("annullamento dello spostamento non riuscito: {undo}");
                }
            }
            Err(error)
        }
    }
}

/// Cartelle con i file a cui il database fa riferimento. I backup non si
/// copiano: restano nell'altra installazione.
const FILE_DIRECTORIES: [&str; 2] = ["attachments", "recordings"];
const IMPORT_PREFIX: &str = ".import-";
/// Segna che la copia è già avvenuta: una libreria svuotata dall'utente non
/// deve riempirsi di nuovo con le vecchie note.
const IMPORT_MARKER: &str = ".imported";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallationImport {
    /// Nessuna nota da copiare, o cartella di destinazione già in uso.
    NotNeeded,
    /// Note copiate dalla cartella indicata, che non è stata modificata.
    Copied { source: PathBuf },
}

/// Copia in `current` le note della prima cartella di `sources` che ne
/// contiene, se `current` non ha ancora dati dell'utente. L'origine si apre in
/// sola lettura e può essere in uso. La copia si prepara in una sottocartella
/// e si mette al suo posto solo se completa.
///
/// La copia perde l'identità di sincronizzazione: le due installazioni sono
/// due dispositivi diversi, e quella nuova si unisce alla libreria al primo
/// giro.
pub fn import_other_installation(
    sources: &[PathBuf],
    current: &Path,
) -> Result<InstallationImport, StorageError> {
    let current_database = current.join(DATABASE_FILE);
    if fs::symlink_metadata(current.join(IMPORT_MARKER)).is_ok()
        || (fs::symlink_metadata(&current_database).is_ok()
            && !is_pristine_database(&current_database))
    {
        return Ok(InstallationImport::NotNeeded);
    }
    let Some(source) = sources.iter().find(|source| {
        let database = source.join(DATABASE_FILE);
        source.as_path() != current
            && is_regular_file(&database)
            && !is_pristine_database(&database)
    }) else {
        return Ok(InstallationImport::NotNeeded);
    };

    private_directory(current)?;
    remove_interrupted_imports(current)?;
    let staging = current.join(format!("{IMPORT_PREFIX}{}", Uuid::new_v4().simple()));
    let result = (|| {
        private_directory(&staging)?;
        copy_database(&source.join(DATABASE_FILE), &staging.join(DATABASE_FILE))?;
        for directory in FILE_DIRECTORIES {
            copy_files(&source.join(directory), &staging.join(directory))?;
        }
        put_in_place(&staging, current)?;
        fs::write(current.join(IMPORT_MARKER), b"")?;
        Ok(InstallationImport::Copied {
            source: source.clone(),
        })
    })();
    if let Err(error) = fs::remove_dir_all(&staging)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!("copia temporanea dei dati non rimossa: {error}");
    }
    result
}

/// Copie a metà lasciate da una chiusura durante l'importazione.
fn remove_interrupted_imports(directory: &Path) -> Result<(), StorageError> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        if entry.file_type()?.is_dir() && name.to_string_lossy().starts_with(IMPORT_PREFIX) {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

fn copy_database(source: &Path, target: &Path) -> Result<(), StorageError> {
    let target_text = target.to_str().ok_or_else(|| {
        StorageError::InvalidBackup(crate::tr!("percorso non UTF-8", "path is not UTF-8"))
    })?;
    let connection = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    configure_connection(&connection)?;
    connection.execute("VACUUM INTO ?1", [target_text])?;
    drop(connection);
    // Le migrazioni e il cambio di identità avvengono solo sulla copia.
    let copy = open_and_migrate(target)?;
    crate::sync::reset_protocol_state(&copy)?;
    copy.close().map_err(|(_, error)| error)?;
    Ok(())
}

/// Copia i file normali di una cartella, se esiste (niente collegamenti né
/// sottocartelle: l'app non ne crea).
fn copy_files(source: &Path, target: &Path) -> Result<(), StorageError> {
    if !fs::symlink_metadata(source).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(());
    }
    private_directory(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            fs::copy(entry.path(), target.join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// Sposta la copia completa nella cartella dati. Un database vuoto già
/// presente finisce in `.replaced-<id>`; un errore annulla gli spostamenti.
fn put_in_place(staging: &Path, current: &Path) -> Result<(), StorageError> {
    let aside = current.join(format!(".replaced-{}", Uuid::new_v4().simple()));
    let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
    for entry in DATA_ENTRIES.into_iter().chain(["recordings"]) {
        if fs::symlink_metadata(current.join(entry)).is_ok() {
            moves.push((current.join(entry), aside.join(entry)));
        }
    }
    if !moves.is_empty() {
        private_directory(&aside)?;
    }
    // Il database per ultimo: senza di esso la copia risulta da rifare.
    for entry in FILE_DIRECTORIES.into_iter().chain([DATABASE_FILE]) {
        if fs::symlink_metadata(staging.join(entry)).is_ok() {
            moves.push((staging.join(entry), current.join(entry)));
        }
    }
    for (index, (from, to)) in moves.iter().enumerate() {
        if let Err(error) = fs::rename(from, to) {
            for (from, to) in moves[..index].iter().rev() {
                if let Err(undo) = fs::rename(to, from) {
                    tracing::error!("annullamento dello spostamento non riuscito: {undo}");
                }
            }
            return Err(error.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{
        DATABASE_FILE, InstallationImport, LegacyMigration, import_other_installation,
        migrate_legacy_data_directory,
    };
    use crate::{domain::note::empty_document, storage::Database};

    fn database_with_note(directory: &std::path::Path, title: &str) {
        let database = Database::open(directory.join(DATABASE_FILE)).expect("database opens");
        let note = database
            .create_note(title, &empty_document())
            .expect("note");
        database
            .add_attachment(&note.id, "a.txt", b"allegato", directory)
            .expect("attachment");
        database
            .create_backup(crate::backup::BackupKind::Manual)
            .expect("backup");
    }

    #[test]
    fn moves_legacy_data_when_current_directory_holds_only_web_caches() {
        let root = tempfile::tempdir().expect("temporary directory");
        let legacy = root.path().join("dev.gna.notes");
        let current = root.path().join("dev.greatnote.notes");
        fs::create_dir(&legacy).expect("legacy");
        database_with_note(&legacy, "Vecchia");
        fs::create_dir_all(current.join("WebKitCache")).expect("web cache");
        fs::create_dir_all(legacy.join("WebKitCache")).expect("legacy web cache");

        assert_eq!(
            migrate_legacy_data_directory(&legacy, &current).expect("migration"),
            LegacyMigration::Moved { set_aside: None }
        );
        let database = Database::open(current.join(DATABASE_FILE)).expect("reopen");
        let notes = database.list_notes(10, 0).expect("notes");
        assert_eq!(notes[0].title, "Vecchia");
        let attachments = database
            .list_attachments(&notes[0].id)
            .expect("attachments");
        database
            .verified_attachment_path(&notes[0].id, &attachments[0].id, &current)
            .expect("attachment moved");
        assert_eq!(database.list_backups().expect("backups").len(), 1);
        assert!(!legacy.join(DATABASE_FILE).exists());
        assert!(legacy.join("WebKitCache").exists());

        // Una seconda esecuzione non fa nulla.
        assert_eq!(
            migrate_legacy_data_directory(&legacy, &current).expect("again"),
            LegacyMigration::NotNeeded
        );
    }

    #[test]
    fn replaces_an_empty_new_database_but_keeps_it_aside() {
        let root = tempfile::tempdir().expect("temporary directory");
        let legacy = root.path().join("dev.gna.notes");
        let current = root.path().join("dev.greatnote.notes");
        fs::create_dir(&legacy).expect("legacy");
        fs::create_dir(&current).expect("current");
        database_with_note(&legacy, "Vecchia");
        {
            let empty = Database::open(current.join(DATABASE_FILE)).expect("empty database");
            empty.run_automatic_backup().expect("automatic backup");
        }

        let LegacyMigration::Moved {
            set_aside: Some(aside),
        } = migrate_legacy_data_directory(&legacy, &current).expect("migration")
        else {
            panic!("the empty database must be set aside");
        };
        assert!(aside.join(DATABASE_FILE).exists());
        assert!(aside.join("backups").exists());
        let database = Database::open(current.join(DATABASE_FILE)).expect("reopen");
        assert_eq!(
            database.list_notes(10, 0).expect("notes")[0].title,
            "Vecchia"
        );
    }

    #[test]
    fn never_touches_data_when_both_directories_have_notes() {
        let root = tempfile::tempdir().expect("temporary directory");
        let legacy = root.path().join("dev.gna.notes");
        let current = root.path().join("dev.greatnote.notes");
        fs::create_dir(&legacy).expect("legacy");
        fs::create_dir(&current).expect("current");
        database_with_note(&legacy, "Vecchia");
        database_with_note(&current, "Nuova");

        assert_eq!(
            migrate_legacy_data_directory(&legacy, &current).expect("migration"),
            LegacyMigration::BothContainData
        );
        assert!(legacy.join(DATABASE_FILE).exists());
        let database = Database::open(current.join(DATABASE_FILE)).expect("reopen");
        assert_eq!(database.list_notes(10, 0).expect("notes")[0].title, "Nuova");
    }

    fn titles(database: &Database) -> Vec<String> {
        let notes = database.list_notes(10, 0).expect("notes");
        notes.into_iter().map(|note| note.title).collect()
    }

    #[test]
    fn copies_the_other_installation_without_touching_it() {
        let root = tempfile::tempdir().expect("temporary directory");
        let missing = root.path().join("assente");
        let source = root.path().join("dev.greatnote.notes");
        let current = root.path().join("Greatnote");
        fs::create_dir_all(source.join("recordings")).expect("source");
        fs::write(source.join("recordings").join("r.pcm"), b"audio").expect("recording");
        database_with_note(&source, "Mia");
        // L'altra installazione è aperta durante la copia.
        let open = Database::open(source.join(DATABASE_FILE)).expect("source in use");
        open.connection()
            .expect("connection")
            .execute(
                "INSERT INTO sync_state (key, value) VALUES ('device_id', 'originale')",
                [],
            )
            .expect("identity");
        // Copia interrotta da una chiusura inattesa.
        fs::create_dir_all(current.join(".import-vecchia")).expect("leftover");

        let sources = [missing, source.clone()];
        let expected = InstallationImport::Copied {
            source: source.clone(),
        };
        assert_eq!(
            import_other_installation(&sources, &current).expect("import"),
            expected
        );
        let copy = Database::open(current.join(DATABASE_FILE)).expect("copy");
        assert_eq!(titles(&copy), ["Mia"]);
        let note = copy.list_notes(10, 0).expect("notes").remove(0);
        let attachments = copy.list_attachments(&note.id).expect("attachments");
        copy.verified_attachment_path(&note.id, &attachments[0].id, &current)
            .expect("attachment copied");
        assert!(current.join("recordings").join("r.pcm").exists());
        assert_eq!(copy.sync_status().expect("status").device_id, None);

        assert_eq!(titles(&open), ["Mia"]);
        assert_eq!(
            open.sync_status().expect("status").device_id.as_deref(),
            Some("originale")
        );
        open.verified_attachment_path(&note.id, &attachments[0].id, &source)
            .expect("original attachment");
        let staging = fs::read_dir(&current)
            .expect("directory")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".import-"))
            .count();
        assert_eq!(staging, 0);
    }

    #[test]
    fn imports_once_and_never_over_existing_notes() {
        let root = tempfile::tempdir().expect("temporary directory");
        let source = root.path().join("dev.greatnote.notes");
        let current = root.path().join("Greatnote");
        fs::create_dir(&source).expect("source");
        fs::create_dir(&current).expect("current");
        database_with_note(&current, "Nuova");
        database_with_note(&source, "Vecchia");
        let sources = [source];
        assert_eq!(
            import_other_installation(&sources, &current).expect("import"),
            InstallationImport::NotNeeded
        );
        assert_eq!(
            titles(&Database::open(current.join(DATABASE_FILE)).expect("current")),
            ["Nuova"]
        );

        // Database vuoto: sostituito, ma conservato da parte.
        let empty = root.path().join("Vuota");
        fs::create_dir(&empty).expect("empty");
        drop(Database::open(empty.join(DATABASE_FILE)).expect("empty database"));
        import_other_installation(&sources, &empty).expect("import");
        {
            let database = Database::open(empty.join(DATABASE_FILE)).expect("copy");
            assert_eq!(titles(&database), ["Vecchia"]);
            let note = database.list_notes(10, 0).expect("notes").remove(0);
            database.trash_note(&note.id).expect("trash");
            database
                .delete_note_permanently(&note.id, &empty)
                .expect("deleted");
        }
        // Una libreria svuotata dall'utente resta vuota.
        assert_eq!(
            import_other_installation(&sources, &empty).expect("again"),
            InstallationImport::NotNeeded
        );
    }

    #[test]
    fn failed_import_leaves_no_partial_library() {
        let root = tempfile::tempdir().expect("temporary directory");
        let source = root.path().join("dev.greatnote.notes");
        let current = root.path().join("Greatnote");
        fs::create_dir(&source).expect("source");
        fs::write(source.join(DATABASE_FILE), b"non e' un database").expect("corrupted");
        assert!(import_other_installation(&[source], &current).is_err());
        assert_eq!(fs::read_dir(&current).expect("directory").count(), 0);
    }
}
