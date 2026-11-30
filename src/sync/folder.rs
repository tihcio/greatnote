//! Libreria di sincronizzazione: struttura, lotti, dispositivi e blob sopra
//! un archivio di file intercambiabile ([`SyncStore`]): una cartella locale
//! sincronizzata da un servizio esterno oppure Dropbox. Ogni dispositivo
//! scrive solo nei propri file; i lotti sono immutabili e i blob sono
//! indirizzati per hash.

use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::crypto::{self, CryptoError, LibraryKey};

pub(crate) const ROOT: &str = "greatnote-sync";
/// Formato dei lotti e di una libreria in chiaro.
pub const FORMAT: u32 = 1;
/// Libreria cifrata (ADR 0032): la libreria vera è in [`ENCRYPTED_DIR`] e il
/// `format.json` principale ha questo formato, così le versioni che non
/// conoscono la cifratura si fermano invece di scrivere in chiaro.
pub const ENCRYPTED_FORMAT: u32 = 2;
const ENCRYPTED_DIR: &str = "encrypted/";
/// Dimensione massima di un lotto letto (protezione da file anomali).
const MAX_BATCH_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum FolderError {
    #[error("{}", crate::tr!("cartella di sincronizzazione non accessibile: {0}", "sync folder not accessible: {0}", .0))]
    Io(#[from] std::io::Error),
    #[error(
        "{}",
        crate::tr!(
            "la cartella contiene una libreria di formato {}, più recente di questa versione di Greatnote",
            "the folder contains a library in format {}, newer than this version of Greatnote",
            .0
        )
    )]
    NewerFormat(u32),
    #[error("{}", crate::tr!("file di sincronizzazione non valido: {0}", "invalid sync file: {0}", .0))]
    Invalid(String),
    #[error("{}", crate::tr!("il file esiste già", "file already exists"))]
    Exists,
    #[error("{0}")]
    Remote(String),
    /// Il servizio remoto (es. Dropbox) ha rifiutato le credenziali: va
    /// ricollegato l'account. Distinto da `Remote` perché l'app dimentica
    /// il token invece di riprovare.
    #[error("{}", crate::tr!("Accesso a {0} non più valido: ricollega l'account", "Access to {0} has expired: reconnect the account", .0))]
    Unauthorized(&'static str),
    /// Libreria cifrata e nessuna chiave valida: serve la passphrase.
    #[error("{}", crate::tr!("La libreria di sincronizzazione è cifrata: inserisci la passphrase nelle impostazioni", "The sync library is encrypted: enter the passphrase in settings"))]
    PassphraseRequired,
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}

/// Archivio di file della libreria. I percorsi sono relativi alla radice
/// della libreria, con `/` come separatore, e vengono solo da questo modulo.
pub trait SyncStore {
    /// Contenuto di un file; `None` se non esiste.
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FolderError>;
    /// Scrive un file in modo atomico. Con `create_only` non sovrascrive:
    /// restituisce [`FolderError::Exists`] se il file c'è già.
    fn write(&self, path: &str, bytes: &[u8], create_only: bool) -> Result<(), FolderError>;
    fn exists(&self, path: &str) -> Result<bool, FolderError>;
    /// Voci di una cartella (nome, è cartella); vuoto se non esiste.
    fn list(&self, directory: &str) -> Result<Vec<(String, bool)>, FolderError>;
    /// Elimina un file o una cartella con il suo contenuto; nulla se manca.
    /// Usato solo per le istantanee superate del proprio dispositivo: i
    /// lotti non vengono mai eliminati.
    fn remove(&self, path: &str) -> Result<(), FolderError>;
}

/// Cartella locale (sincronizzata da Nextcloud, Syncthing, Dropbox…).
pub struct LocalStore {
    root: PathBuf,
}

impl LocalStore {
    pub fn new(folder: &Path) -> Result<Self, FolderError> {
        if !folder.is_dir() {
            return Err(FolderError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                crate::tr!(
                    "la cartella scelta non esiste",
                    "the chosen folder does not exist"
                ),
            )));
        }
        let root = folder.join(ROOT);
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    fn path(&self, relative: &str) -> PathBuf {
        relative
            .split('/')
            .filter(|part| !part.is_empty())
            .fold(self.root.clone(), |path, part| path.join(part))
    }
}

/// Scrittura atomica: file temporaneo nascosto nella stessa cartella, poi
/// rinomina (i lettori ignorano i nomi non attesi).
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let directory = path.parent().ok_or_else(|| {
        std::io::Error::other(crate::tr_str!(
            "percorso senza cartella",
            "path without a folder"
        ))
    })?;
    fs::create_dir_all(directory)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let temporary = directory.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

impl SyncStore for LocalStore {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FolderError> {
        match fs::read(self.path(path)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn write(&self, path: &str, bytes: &[u8], create_only: bool) -> Result<(), FolderError> {
        let target = self.path(path);
        if create_only && target.exists() {
            return Err(FolderError::Exists);
        }
        write_atomic(&target, bytes)?;
        Ok(())
    }

    fn exists(&self, path: &str) -> Result<bool, FolderError> {
        Ok(self.path(path).exists())
    }

    fn list(&self, directory: &str) -> Result<Vec<(String, bool)>, FolderError> {
        let Ok(entries) = fs::read_dir(self.path(directory)) else {
            return Ok(Vec::new());
        };
        let mut items = Vec::new();
        for entry in entries {
            let entry = entry?;
            if let Some(name) = entry.file_name().to_str() {
                items.push((name.to_owned(), entry.file_type()?.is_dir()));
            }
        }
        Ok(items)
    }

    fn remove(&self, path: &str) -> Result<(), FolderError> {
        let target = self.path(path);
        // Mai la radice della libreria.
        if target == self.root {
            return Err(FolderError::Invalid(path.to_owned()));
        }
        let result = match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&target),
            Ok(_) => fs::remove_file(&target),
            Err(error) => Err(error),
        };
        match result {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FormatFile {
    pub format: u32,
    pub library: String,
    /// Solo in `encrypted/format.json`: come aprire la libreria.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption: Option<EncryptionInfo>,
    /// Solo nel `format.json` principale di una libreria convertita: la
    /// libreria in chiaro di prima, i cui dispositivi passano a quella
    /// cifrata riesportando tutto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_library: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct EncryptionInfo {
    pub scheme: String,
    /// Riconosce la chiave salvata nel portachiavi.
    pub key_id: String,
    /// Chiave della libreria cifrata con la passphrase (age).
    pub wrapped_key: String,
}

/// Accesso alla libreria: chiave già nota, passphrase appena inserita e
/// scelta di cifrare.
#[derive(Debug, Default)]
pub struct SyncAccess {
    /// Chiave salvata da una sincronizzazione precedente. Dopo l'apertura è
    /// quella della libreria (da salvare nel portachiavi), `None` per una
    /// libreria in chiaro.
    pub key: Option<LibraryKey>,
    /// Passphrase inserita dall'utente (mai salvata).
    pub passphrase: Option<String>,
    /// L'utente vuole la cifratura: una libreria nuova nasce cifrata e una
    /// in chiaro viene convertita.
    pub encrypt: bool,
}

/// Libreria aperta.
pub(crate) struct OpenedLibrary {
    pub folder: SyncFolder,
    pub library: String,
    /// Libreria in chiaro da cui questa cifrata è stata convertita.
    pub previous_library: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceFile {
    pub device: String,
    pub name: String,
    pub updated_at: String,
}

/// Dispositivi che questo dispositivo ha tolto dall'elenco, con l'istante
/// della scelta (`devices/<id>/retired.json`). Ogni dispositivo scrive solo
/// il proprio file; l'elenco condiviso è l'unione di tutti. I lotti dei
/// dispositivi tolti restano: servono a chi entra nella libreria dopo.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RetiredFile {
    #[serde(default)]
    pub retired: BTreeMap<String, String>,
}

/// Versione di un'entità: (contatore di Lamport, dispositivo).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Version(pub i64, pub String);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Operation {
    pub entity: String,
    pub key: String,
    pub version: Version,
    pub base: Option<Version>,
    /// Istantanea della riga, `null` per un'eliminazione definitiva.
    pub data: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Batch {
    pub format: u32,
    pub library: String,
    pub device: String,
    pub seq: u64,
    /// Ultimo lotto di ogni altro dispositivo già applicato da chi scrive.
    pub deps: BTreeMap<String, u64>,
    pub created_at: String,
    pub ops: Vec<Operation>,
}

/// Libreria sopra un archivio di file.
pub(crate) struct SyncFolder {
    store: Box<dyn SyncStore>,
    /// Cartella della libreria dentro l'archivio (`encrypted/` se cifrata).
    prefix: &'static str,
    /// Chiave e id della libreria, se cifrata.
    cipher: Option<(LibraryKey, String)>,
}

/// Id di dispositivo o libreria ammessi come nome di cartella.
pub(crate) fn valid_id(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok()
}

/// Usata solo se `format.json` è comparso tra la lettura e la scrittura:
/// a quel punto la libreria esiste e viene letta, non creata.
fn library_created_elsewhere() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn batch_name(seq: u64) -> String {
    format!("{seq:012}.json")
}

fn parse_batch_name(name: &str) -> Option<u64> {
    name.strip_suffix(".json")
        .filter(|digits| digits.len() == 12 && digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse().ok())
}

fn changes_dir(device: &str) -> String {
    format!("devices/{device}/changes")
}

fn blob_path(sha256: &str) -> Option<String> {
    (sha256.len() == 64
        && sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
    .then(|| format!("blobs/{}/{sha256}", &sha256[..2]))
}

/// `format.json` (principale o della libreria cifrata), validato.
fn read_format(store: &dyn SyncStore, path: &str) -> Result<Option<FormatFile>, FolderError> {
    let Some(bytes) = store.read(path)? else {
        return Ok(None);
    };
    let format: FormatFile = serde_json::from_slice(&bytes)
        .map_err(|error| FolderError::Invalid(format!("format.json: {error}")))?;
    if format.format > ENCRYPTED_FORMAT {
        return Err(FolderError::NewerFormat(format.format));
    }
    if !valid_id(&format.library) {
        return Err(FolderError::Invalid(crate::tr!(
            "format.json: libreria non valida",
            "format.json: invalid library"
        )));
    }
    Ok(Some(format))
}

fn write_format(
    store: &dyn SyncStore,
    path: &str,
    format: &FormatFile,
    create_only: bool,
) -> Result<(), FolderError> {
    let bytes = serde_json::to_vec_pretty(format)
        .map_err(|error| FolderError::Invalid(error.to_string()))?;
    store.write(path, &bytes, create_only)
}

impl SyncFolder {
    /// Apre (o crea) la libreria nell'archivio. Con `access.encrypt` una
    /// libreria nuova nasce cifrata e una in chiaro viene convertita (serve
    /// la passphrase); una libreria cifrata richiede la chiave o la
    /// passphrase, e `access.key` riporta la chiave in uso.
    pub(crate) fn open(
        store: Box<dyn SyncStore>,
        create_library: impl FnOnce() -> String,
        access: &mut SyncAccess,
    ) -> Result<OpenedLibrary, FolderError> {
        match read_format(store.as_ref(), "format.json")? {
            Some(root) if root.format == ENCRYPTED_FORMAT => {
                let previous = root.previous_library.filter(|id| valid_id(id));
                Self::open_encrypted(store, None, access, previous)
            }
            Some(root) if !access.encrypt => {
                access.key = None;
                Ok(Self::plain(store, root.library))
            }
            Some(root) => {
                // Conversione: libreria cifrata nuova accanto a quella in
                // chiaro, poi il formato principale la indica a tutti.
                let opened = Self::open_encrypted(
                    store,
                    Some(uuid::Uuid::new_v4().to_string()),
                    access,
                    Some(root.library.clone()),
                )?;
                write_format(
                    opened.folder.store.as_ref(),
                    "format.json",
                    &FormatFile {
                        format: ENCRYPTED_FORMAT,
                        library: opened.library.clone(),
                        encryption: None,
                        previous_library: Some(root.library),
                    },
                    false,
                )?;
                Ok(opened)
            }
            None if access.encrypt => {
                let opened = Self::open_encrypted(store, Some(create_library()), access, None)?;
                let marker = FormatFile {
                    format: ENCRYPTED_FORMAT,
                    library: opened.library.clone(),
                    encryption: None,
                    previous_library: None,
                };
                match write_format(opened.folder.store.as_ref(), "format.json", &marker, true) {
                    Ok(()) => Ok(opened),
                    // Libreria in chiaro creata nel frattempo da un altro
                    // dispositivo: si riapre, convertendola.
                    Err(FolderError::Exists) => {
                        let OpenedLibrary { folder, .. } = opened;
                        Self::open(folder.store, library_created_elsewhere, access)
                    }
                    Err(error) => Err(error),
                }
            }
            None => {
                let library = create_library();
                let format = FormatFile {
                    format: FORMAT,
                    library: library.clone(),
                    encryption: None,
                    previous_library: None,
                };
                match write_format(store.as_ref(), "format.json", &format, true) {
                    Ok(()) => {
                        access.key = None;
                        Ok(Self::plain(store, library))
                    }
                    // Creata nel frattempo da un altro dispositivo: vale quella.
                    Err(FolderError::Exists) => {
                        Self::open(store, library_created_elsewhere, access)
                    }
                    Err(error) => Err(error),
                }
            }
        }
    }

    fn plain(store: Box<dyn SyncStore>, library: String) -> OpenedLibrary {
        OpenedLibrary {
            folder: Self {
                store,
                prefix: "",
                cipher: None,
            },
            library,
            previous_library: None,
        }
    }

    /// Apre la libreria cifrata in `encrypted/`, creandola con `create` se
    /// manca.
    fn open_encrypted(
        store: Box<dyn SyncStore>,
        create: Option<String>,
        access: &mut SyncAccess,
        previous_library: Option<String>,
    ) -> Result<OpenedLibrary, FolderError> {
        let path = format!("{ENCRYPTED_DIR}format.json");
        let format = match read_format(store.as_ref(), &path)? {
            Some(format) => format,
            None => {
                let Some(library) = create else {
                    return Err(FolderError::Invalid(crate::tr!(
                        "libreria cifrata mancante",
                        "encrypted library missing"
                    )));
                };
                let Some(passphrase) = access.passphrase.as_deref() else {
                    return Err(FolderError::PassphraseRequired);
                };
                let key = LibraryKey::generate();
                let format = FormatFile {
                    format: ENCRYPTED_FORMAT,
                    library,
                    encryption: Some(EncryptionInfo {
                        scheme: crypto::SCHEME.to_owned(),
                        key_id: key.key_id(),
                        wrapped_key: key.wrap(passphrase)?,
                    }),
                    previous_library: None,
                };
                match write_format(store.as_ref(), &path, &format, true) {
                    Ok(()) => {
                        access.key = Some(key);
                        format
                    }
                    // Creata nel frattempo da un altro dispositivo.
                    Err(FolderError::Exists) => {
                        read_format(store.as_ref(), &path)?.ok_or(FolderError::Exists)?
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        let info = format.encryption.as_ref().ok_or_else(|| {
            FolderError::Invalid(crate::tr!(
                "libreria cifrata senza chiave",
                "encrypted library without a key"
            ))
        })?;
        if info.scheme != crypto::SCHEME {
            return Err(FolderError::NewerFormat(format.format));
        }
        let known = access.key.take().filter(|key| key.key_id() == info.key_id);
        let key = match (known, access.passphrase.as_deref()) {
            (Some(key), _) => key,
            (None, Some(passphrase)) => {
                let key = LibraryKey::unwrap(&info.wrapped_key, passphrase)?;
                if key.key_id() != info.key_id {
                    return Err(CryptoError::Invalid.into());
                }
                key
            }
            (None, None) => return Err(FolderError::PassphraseRequired),
        };
        access.key = Some(key.clone());
        Ok(OpenedLibrary {
            folder: Self {
                store,
                prefix: ENCRYPTED_DIR,
                cipher: Some((key, format.library.clone())),
            },
            library: format.library,
            previous_library,
        })
    }

    /// Cambia la passphrase della libreria cifrata: la chiave resta la
    /// stessa, quindi gli altri dispositivi non devono fare nulla.
    pub(crate) fn change_passphrase(&self, passphrase: &str) -> Result<(), FolderError> {
        let Some((key, _)) = &self.cipher else {
            return Err(FolderError::Invalid(crate::tr!(
                "la libreria non è cifrata",
                "the library is not encrypted"
            )));
        };
        let path = format!("{ENCRYPTED_DIR}format.json");
        let mut format = read_format(self.store.as_ref(), &path)?.ok_or_else(|| {
            FolderError::Invalid(crate::tr!(
                "libreria cifrata mancante",
                "encrypted library missing"
            ))
        })?;
        let info = format
            .encryption
            .as_mut()
            .filter(|info| info.key_id == key.key_id())
            .ok_or_else(|| {
                FolderError::Invalid(crate::tr!(
                    "la chiave della libreria è cambiata",
                    "the library key has changed"
                ))
            })?;
        info.wrapped_key = key.wrap(passphrase)?;
        write_format(self.store.as_ref(), &path, &format, false)
    }

    pub(crate) fn is_encrypted(&self) -> bool {
        self.cipher.is_some()
    }

    fn read_file(&self, path: &str) -> Result<Option<Vec<u8>>, FolderError> {
        let full = format!("{}{path}", self.prefix);
        let Some(bytes) = self.store.read(&full)? else {
            return Ok(None);
        };
        match &self.cipher {
            None => Ok(Some(bytes)),
            Some((key, library)) => Ok(key.open(library, path, &bytes)?),
        }
    }

    fn write_file(&self, path: &str, bytes: &[u8], create_only: bool) -> Result<(), FolderError> {
        let full = format!("{}{path}", self.prefix);
        match &self.cipher {
            None => self.store.write(&full, bytes, create_only),
            Some((key, library)) => {
                self.store
                    .write(&full, &key.seal(library, path, bytes), create_only)
            }
        }
    }

    fn list_dir(&self, directory: &str) -> Result<Vec<(String, bool)>, FolderError> {
        self.store.list(&format!("{}{directory}", self.prefix))
    }

    /// File della libreria (cifrati se lo è la libreria), per le istantanee.
    pub(crate) fn read_named(&self, path: &str) -> Result<Option<Vec<u8>>, FolderError> {
        let bytes = self.read_file(path)?;
        if bytes
            .as_ref()
            .is_some_and(|bytes| bytes.len() > MAX_BATCH_BYTES)
        {
            return Err(FolderError::Invalid(crate::tr!(
                "{path} troppo grande",
                "{path} too large"
            )));
        }
        Ok(bytes)
    }

    pub(crate) fn write_named(
        &self,
        path: &str,
        bytes: &[u8],
        create_only: bool,
    ) -> Result<(), FolderError> {
        self.write_file(path, bytes, create_only)
    }

    pub(crate) fn list_named(&self, directory: &str) -> Result<Vec<(String, bool)>, FolderError> {
        self.list_dir(directory)
    }

    pub(crate) fn remove_named(&self, path: &str) -> Result<(), FolderError> {
        self.store.remove(&format!("{}{path}", self.prefix))
    }

    /// Percorso del blob di un allegato: con la cifratura il nome è un HMAC
    /// dell'hash, che non rivela quale file sia.
    fn blob_path(&self, sha256: &str) -> Option<String> {
        let name = blob_path(sha256)?;
        Some(match &self.cipher {
            None => name,
            Some((key, _)) => {
                let hidden = key.blob_name(sha256);
                format!("blobs/{}/{hidden}", &hidden[..2])
            }
        })
    }

    pub(crate) fn write_device(&self, file: &DeviceFile) -> Result<(), FolderError> {
        let bytes = serde_json::to_vec_pretty(file)
            .map_err(|error| FolderError::Invalid(error.to_string()))?;
        self.write_file(
            &format!("devices/{}/device.json", file.device),
            &bytes,
            false,
        )
    }

    pub(crate) fn read_device(&self, device: &str) -> Option<DeviceFile> {
        let bytes = self
            .read_file(&format!("devices/{device}/device.json"))
            .ok()??;
        serde_json::from_slice(&bytes).ok()
    }

    /// Rimozioni dall'elenco decise da `device`; vuoto se il file manca o
    /// non è valido (un file illeggibile non deve fermare la sincronizzazione).
    pub(crate) fn read_retired(&self, device: &str) -> BTreeMap<String, String> {
        self.read_file(&format!("devices/{device}/retired.json"))
            .ok()
            .flatten()
            .and_then(|bytes| serde_json::from_slice::<RetiredFile>(&bytes).ok())
            .map(|file| {
                file.retired
                    .into_iter()
                    .filter(|(id, _)| valid_id(id))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn write_retired(
        &self,
        device: &str,
        retired: &BTreeMap<String, String>,
    ) -> Result<(), FolderError> {
        let bytes = serde_json::to_vec_pretty(&RetiredFile {
            retired: retired.clone(),
        })
        .map_err(|error| FolderError::Invalid(error.to_string()))?;
        self.write_file(&format!("devices/{device}/retired.json"), &bytes, false)
    }

    /// Dispositivi presenti (solo nomi validi).
    pub(crate) fn devices(&self) -> Result<Vec<String>, FolderError> {
        let mut devices: Vec<String> = self
            .list_dir("devices")?
            .into_iter()
            .filter(|(name, is_dir)| *is_dir && valid_id(name))
            .map(|(name, _)| name)
            .collect();
        devices.sort();
        Ok(devices)
    }

    /// Numero di sequenza più alto presente per un dispositivo.
    pub(crate) fn last_seq(&self, device: &str) -> Result<u64, FolderError> {
        Ok(self
            .list_dir(&changes_dir(device))?
            .into_iter()
            .filter(|(_, is_dir)| !is_dir)
            .filter_map(|(name, _)| parse_batch_name(&name))
            .max()
            .unwrap_or(0))
    }

    pub(crate) fn write_batch(&self, batch: &Batch) -> Result<(), FolderError> {
        let bytes =
            serde_json::to_vec(batch).map_err(|error| FolderError::Invalid(error.to_string()))?;
        let path = format!("{}/{}", changes_dir(&batch.device), batch_name(batch.seq));
        match self.write_file(&path, &bytes, true) {
            Err(FolderError::Exists) => Err(FolderError::Invalid(crate::tr!(
                "il lotto {} esiste già",
                "batch {} already exists",
                batch.seq
            ))),
            other => other,
        }
    }

    /// Lotto `seq` di un dispositivo: `Ok(None)` se non è (ancora) arrivato
    /// o è incompleto, errore se è presente ma non valido.
    pub(crate) fn read_batch(&self, device: &str, seq: u64) -> Result<Option<Batch>, FolderError> {
        let Some(bytes) =
            self.read_file(&format!("{}/{}", changes_dir(device), batch_name(seq)))?
        else {
            return Ok(None);
        };
        if bytes.len() > MAX_BATCH_BYTES {
            return Err(FolderError::Invalid(crate::tr!(
                "lotto {seq} troppo grande",
                "batch {seq} too large"
            )));
        }
        match serde_json::from_slice::<Batch>(&bytes) {
            Ok(batch) if batch.device == device && batch.seq == seq => Ok(Some(batch)),
            Ok(_) => Err(FolderError::Invalid(crate::tr!(
                "lotto {} con intestazione incoerente",
                "batch {} has an inconsistent header",
                seq
            ))),
            // Probabilmente ancora in trasferimento: si riprova più tardi.
            Err(error) if error.is_eof() => Ok(None),
            Err(error) => Err(FolderError::Invalid(format!("lotto {seq}: {error}"))),
        }
    }

    /// Copia un allegato nei blob se non c'è già.
    pub(crate) fn put_blob(&self, sha256: &str, source: &Path) -> Result<(), FolderError> {
        if self.has_blob(sha256)? {
            return Ok(());
        }
        self.put_blob_bytes(sha256, &fs::read(source)?)
    }

    /// Il blob è già nella cartella (scritto da qui o da un altro
    /// dispositivo).
    pub(crate) fn has_blob(&self, sha256: &str) -> Result<bool, FolderError> {
        let path = self
            .blob_path(sha256)
            .ok_or_else(|| FolderError::Invalid(crate::tr!("hash non valido", "invalid hash")))?;
        self.store.exists(&format!("{}{path}", self.prefix))
    }

    /// Scrive un blob dal suo contenuto, verificandone l'hash.
    pub(crate) fn put_blob_bytes(&self, sha256: &str, bytes: &[u8]) -> Result<(), FolderError> {
        let path = self
            .blob_path(sha256)
            .ok_or_else(|| FolderError::Invalid(crate::tr!("hash non valido", "invalid hash")))?;
        if format!("{:x}", Sha256::digest(bytes)) != sha256 {
            return Err(FolderError::Invalid(crate::tr!(
                "un allegato locale non corrisponde al suo hash",
                "a local attachment does not match its hash"
            )));
        }
        match self.write_file(&path, bytes, true) {
            // Stesso hash, stesso contenuto: scritto da un altro dispositivo.
            Ok(()) | Err(FolderError::Exists) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Contenuto di un blob verificato con il suo hash; `None` se manca o è
    /// incompleto.
    pub(crate) fn get_blob(&self, sha256: &str) -> Option<Vec<u8>> {
        let bytes = self.read_file(&self.blob_path(sha256)?).ok()??;
        (format!("{:x}", Sha256::digest(&bytes)) == sha256).then_some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_local(
        path: &Path,
        library: impl FnOnce() -> String,
    ) -> Result<(SyncFolder, String), FolderError> {
        SyncFolder::open(
            Box::new(LocalStore::new(path)?),
            library,
            &mut SyncAccess::default(),
        )
        .map(|opened| (opened.folder, opened.library))
    }

    #[test]
    fn layout_batches_and_blobs() {
        let directory = tempfile::tempdir().expect("dir");
        let library = uuid::Uuid::new_v4().to_string();
        let (folder, opened) = open_local(directory.path(), || library.clone()).expect("open");
        assert_eq!(opened, library);
        // Riaperta: stessa libreria, la funzione di creazione non serve.
        let (_, again) = open_local(directory.path(), || unreachable!()).expect("reopen");
        assert_eq!(again, library);

        let device = uuid::Uuid::new_v4().to_string();
        assert_eq!(folder.last_seq(&device).expect("seq"), 0);
        let batch = Batch {
            format: FORMAT,
            library: library.clone(),
            device: device.clone(),
            seq: 1,
            deps: BTreeMap::new(),
            created_at: "2026-10-20T10:00:00Z".to_owned(),
            ops: vec![Operation {
                entity: "notes".to_owned(),
                key: "n".to_owned(),
                version: Version(1, device.clone()),
                base: None,
                data: None,
            }],
        };
        folder.write_batch(&batch).expect("write");
        assert!(
            folder.write_batch(&batch).is_err(),
            "i lotti sono immutabili"
        );
        assert_eq!(folder.last_seq(&device).expect("seq"), 1);
        assert_eq!(folder.read_batch(&device, 1).expect("read"), Some(batch));
        assert_eq!(folder.read_batch(&device, 2).expect("read"), None);
        assert_eq!(folder.devices().expect("devices"), vec![device.clone()]);

        // File troncato (ancora in trasferimento): non disponibile, non errore.
        let partial = directory
            .path()
            .join(ROOT)
            .join("devices")
            .join(&device)
            .join("changes")
            .join(batch_name(2));
        fs::write(&partial, br#"{"format":1,"library":"#).expect("partial");
        assert_eq!(folder.read_batch(&device, 2).expect("read"), None);
        fs::write(&partial, b"non json").expect("garbage");
        assert!(folder.read_batch(&device, 2).is_err());

        let source = directory.path().join("allegato.txt");
        fs::write(&source, b"ciao").expect("source");
        let hash = format!("{:x}", Sha256::digest(b"ciao"));
        folder.put_blob(&hash, &source).expect("blob");
        folder.put_blob(&hash, &source).expect("blob già presente");
        assert_eq!(folder.get_blob(&hash).as_deref(), Some(&b"ciao"[..]));
        assert!(folder.put_blob(&"0".repeat(64), &source).is_err());
        assert!(folder.get_blob("../../etc/passwd").is_none());
        // Nessun file temporaneo rimasto.
        let leftovers = fs::read_dir(directory.path().join(ROOT).join("blobs").join(&hash[..2]))
            .expect("dir")
            .filter(|entry| {
                entry
                    .as_ref()
                    .is_ok_and(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            })
            .count();
        assert_eq!(leftovers, 0);

        fs::write(
            directory.path().join(ROOT).join("format.json"),
            br#"{"format":99,"library":"x"}"#,
        )
        .expect("format");
        assert!(matches!(
            open_local(directory.path(), String::new),
            Err(FolderError::NewerFormat(99))
        ));
        assert!(LocalStore::new(&directory.path().join("non-esiste")).is_err());
    }
}
