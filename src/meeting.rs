//! Registrazione e trascrizione delle riunioni (ADR 0035).
//!
//! - La registrazione parte solo da un'azione esplicita nell'interfaccia,
//!   che mostra un indicatore finché è in corso. Qui arrivano i campioni già
//!   convertiti (PCM 16 bit, mono, 16 kHz), scritti man mano in
//!   `recordings/<id>.pcm` nella cartella dati: una chiusura inattesa non
//!   perde l'audio, che resta elencato per essere trascritto o eliminato.
//! - La trascrizione divide l'audio in tratti di al massimo 30 secondi,
//!   tagliati nelle pause, salta i tratti di solo silenzio (i modelli
//!   inventano testo dal silenzio) e li manda uno alla volta al modello che
//!   capisce l'audio, con avanzamento e annullamento.
//! - Per la trascrizione l'audio non lascia il dispositivo se il provider è
//!   locale; con un provider remoto valgono il consenso e le esclusioni
//!   delle impostazioni AI. L'utente può eliminare l'audio in ogni momento.
//! - I metadati sono nella tabella `recordings`. A registrazione conclusa
//!   ([`finish`]) l'audio è diviso in parti con il loro hash e si
//!   sincronizza con gli altri dispositivi (ADR 0037).

use std::{
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    ai::{AiError, provider::AiProvider},
    storage::{Database, StorageError},
};

pub const SAMPLE_RATE: u32 = 16_000;
const BYTES_PER_SECOND: u64 = SAMPLE_RATE as u64 * 2;
const DIRECTORY: &str = "recordings";
/// Durata massima di una registrazione (circa 460 MB).
pub const MAX_SECONDS: u64 = 4 * 60 * 60;
/// Blocco massimo ricevuto in una volta dall'interfaccia (circa 2 minuti).
pub const MAX_CHUNK_BYTES: usize = 4 * 1024 * 1024;
/// Tratti inviati al modello: al massimo 30 secondi, tagliati nella pausa
/// più marcata dopo i primi 20.
const SEGMENT_MAX_SECONDS: usize = 30;
const SEGMENT_MIN_SECONDS: usize = 20;
const WINDOW_SAMPLES: usize = SAMPLE_RATE as usize / 10;
/// Sotto questo livello medio (RMS su 16 bit) un tratto è silenzio.
const SILENCE_RMS: f64 = 120.0;
/// Tratti di zeri esatti più lunghi di così non sono audio ma buchi della
/// cattura (128 ms): un microfono vero ha sempre un po' di rumore.
const DROPOUT_SAMPLES: usize = 2048;

#[derive(Debug, thiserror::Error)]
pub enum MeetingError {
    #[error("{}", crate::tr!("Registrazione non trovata", "Recording not found"))]
    NotFound,
    #[error("{}", crate::tr!("Dati audio non validi", "Invalid audio data"))]
    InvalidAudio,
    #[error("{}", crate::tr!("La registrazione ha raggiunto la durata massima di 4 ore", "The recording reached the maximum length of 4 hours"))]
    TooLong,
    #[error("{}", crate::tr!("La registrazione non contiene parlato", "The recording contains no speech"))]
    Silent,
    #[error("{}", crate::tr!("L'audio di questa registrazione non è ancora arrivato su questo dispositivo: arriverà con la sincronizzazione", "The audio of this recording has not reached this device yet: it will arrive with sync"))]
    AudioMissing,
    #[error("{}", crate::tr!("Accesso ai file delle registrazioni non riuscito: {0}", "Could not access the recording files: {0}", .0))]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Ai(#[from] AiError),
}

/// Dimensione delle parti in cui l'audio viene sincronizzato (circa 2
/// minuti): ogni parte è un blob con il suo hash, così un caricamento
/// interrotto riprende dalla parte mancante e nessun file supera i limiti
/// dei servizi (ADR 0037).
pub const PART_BYTES: usize = if cfg!(test) {
    256 * 1024
} else {
    4 * 1024 * 1024
};
/// Parti al massimo di una registrazione (4 ore).
const MAX_PARTS: usize = (MAX_SECONDS * BYTES_PER_SECOND) as usize / PART_BYTES + 1;

/// Registrazione delle riunioni: metadati nel database (sincronizzati),
/// audio nella cartella `recordings/` dei dati.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recording {
    pub id: String,
    /// Nota in cui inserire la trascrizione.
    pub note_id: Option<String>,
    pub started_at: String,
    pub duration_seconds: f64,
    /// Spazio occupato dall'audio.
    pub size_bytes: u64,
    /// Trascrizione già fatta (l'audio resta finché l'utente non lo elimina).
    pub transcribed: bool,
    /// Lingua della riunione per Whisper (`it`, `en`, `auto`).
    pub language: String,
    /// Nomi e termini citati, suggeriti a Whisper.
    pub terms: String,
    /// Conclusa (si sincronizza); una registrazione non conclusa è in corso
    /// o è stata interrotta da una chiusura inattesa.
    pub finished: bool,
    /// L'audio completo è su questo dispositivo (una registrazione arrivata
    /// da un altro dispositivo lo riceve con la sincronizzazione).
    pub audio_available: bool,
}

/// Metadati del vecchio formato (un file JSON per registrazione, fino alla
/// 0.2.20), importati nel database da [`import_legacy`].
#[derive(Debug, Clone, Deserialize)]
struct LegacyMeta {
    note_id: Option<String>,
    started_at: String,
    #[serde(default)]
    transcribed: bool,
    #[serde(default = "default_language")]
    language: String,
    #[serde(default)]
    terms: String,
}

fn default_language() -> String {
    "it".to_owned()
}

fn directory(data_directory: &Path) -> Result<PathBuf, MeetingError> {
    let path = data_directory.join(DIRECTORY);
    fs::create_dir_all(&path)?;
    crate::backup::private_directory(&path)?;
    Ok(path)
}

fn valid_id(id: &str) -> Result<(), MeetingError> {
    uuid::Uuid::parse_str(id)
        .map(|_| ())
        .map_err(|_| MeetingError::NotFound)
}

/// File dell'audio di una registrazione (l'id deve essere un UUID: niente
/// percorsi).
pub(crate) fn audio_path(data_directory: &Path, id: &str) -> Result<PathBuf, MeetingError> {
    valid_id(id)?;
    Ok(directory(data_directory)?.join(format!("{id}.pcm")))
}

/// Hash delle parti dell'audio, da un valore arrivato dal database o da un
/// altro dispositivo: `None` se non è un elenco valido.
pub(crate) fn parse_parts(text: &str) -> Option<Vec<String>> {
    let parts: Vec<String> = serde_json::from_str(text).ok()?;
    let valid = parts.len() <= MAX_PARTS
        && parts.iter().all(|part| {
            part.len() == 64
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        });
    valid.then_some(parts)
}

struct Row {
    id: String,
    note_id: Option<String>,
    started_at: String,
    duration_seconds: f64,
    size_bytes: i64,
    audio_parts: Option<String>,
    language: String,
    terms: String,
    transcribed: bool,
}

const COLUMNS: &str = "id, note_id, started_at, duration_seconds, size_bytes, audio_parts, \
                       language, terms, transcribed";

fn row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok(Row {
        id: row.get(0)?,
        note_id: row.get(1)?,
        started_at: row.get(2)?,
        duration_seconds: row.get(3)?,
        size_bytes: row.get(4)?,
        audio_parts: row.get(5)?,
        language: row.get(6)?,
        terms: row.get(7)?,
        transcribed: row.get(8)?,
    })
}

fn recording(data_directory: &Path, row: Row) -> Recording {
    let length = audio_path(data_directory, &row.id)
        .ok()
        .and_then(|path| fs::metadata(path).ok())
        .map(|metadata| metadata.len());
    let finished = row.audio_parts.is_some();
    let size_bytes = u64::try_from(row.size_bytes).unwrap_or(0);
    let (duration_seconds, size_bytes, audio_available) = if finished {
        (row.duration_seconds, size_bytes, length == Some(size_bytes))
    } else {
        // In corso o interrotta: conta ciò che è già su disco.
        let length = length.unwrap_or(0);
        (length as f64 / BYTES_PER_SECOND as f64, length, length > 0)
    };
    Recording {
        id: row.id,
        note_id: row.note_id,
        started_at: row.started_at,
        duration_seconds,
        size_bytes,
        transcribed: row.transcribed,
        language: row.language,
        terms: row.terms,
        finished,
        audio_available,
    }
}

fn load(database: &Database, id: &str) -> Result<Row, MeetingError> {
    valid_id(id)?;
    database
        .connection()?
        .query_row(
            &format!("SELECT {COLUMNS} FROM recordings WHERE id = ?1"),
            [id],
            row,
        )
        .optional()
        .map_err(StorageError::from)?
        .ok_or(MeetingError::NotFound)
}

/// Una registrazione.
pub fn info(
    database: &Database,
    data_directory: &Path,
    id: &str,
) -> Result<Recording, MeetingError> {
    Ok(recording(data_directory, load(database, id)?))
}

/// Nuova registrazione vuota.
pub fn start(
    database: &Database,
    data_directory: &Path,
    note_id: Option<&str>,
    language: &str,
    terms: &str,
) -> Result<Recording, MeetingError> {
    if let Some(note_id) = note_id {
        valid_id(note_id)?;
    }
    if !crate::ai::whisper::valid_language(language) {
        return Err(MeetingError::InvalidAudio);
    }
    let id = uuid::Uuid::new_v4().to_string();
    fs::File::create(audio_path(data_directory, &id)?)?;
    database
        .connection()?
        .execute(
            "INSERT INTO recordings (id, note_id, started_at, language, terms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                id,
                note_id,
                crate::time::format_utc(crate::time::now()),
                language,
                crate::ai::whisper::clean_terms(terms),
            ],
        )
        .map_err(StorageError::from)?;
    info(database, data_directory, &id)
}

/// Aggiunge campioni PCM 16 bit little endian a una registrazione in corso.
/// Restituisce la durata.
pub fn append(
    database: &Database,
    data_directory: &Path,
    id: &str,
    pcm: &[u8],
) -> Result<f64, MeetingError> {
    if pcm.len() > MAX_CHUNK_BYTES || !pcm.len().is_multiple_of(2) {
        return Err(MeetingError::InvalidAudio);
    }
    if load(database, id)?.audio_parts.is_some() {
        // Conclusa: l'audio non cambia più (è già sincronizzato).
        return Err(MeetingError::NotFound);
    }
    let mut file = OpenOptions::new()
        .append(true)
        .open(audio_path(data_directory, id)?)
        .map_err(|_| MeetingError::NotFound)?;
    let length = file.metadata()?.len();
    if length + pcm.len() as u64 > MAX_SECONDS * BYTES_PER_SECOND {
        return Err(MeetingError::TooLong);
    }
    file.write_all(pcm)?;
    file.sync_data()?;
    Ok((length + pcm.len() as u64) as f64 / BYTES_PER_SECOND as f64)
}

/// Conclude una registrazione: durata, dimensione e hash delle parti
/// dell'audio. Da qui in poi l'audio non cambia e si sincronizza.
pub fn finish(
    database: &Database,
    data_directory: &Path,
    id: &str,
) -> Result<Recording, MeetingError> {
    if load(database, id)?.audio_parts.is_none() {
        let path = audio_path(data_directory, id)?;
        let mut parts = Vec::new();
        let mut size: u64 = 0;
        if let Ok(mut file) = fs::File::open(&path) {
            let mut buffer = vec![0; PART_BYTES];
            loop {
                let read = read_full(&mut file, &mut buffer)?;
                if read == 0 {
                    break;
                }
                parts.push(format!("{:x}", Sha256::digest(&buffer[..read])));
                size += read as u64;
                if read < PART_BYTES {
                    break;
                }
            }
        } else {
            fs::File::create(&path)?;
        }
        database
            .connection()?
            .execute(
                "UPDATE recordings
                 SET audio_parts = ?2, size_bytes = ?3, duration_seconds = ?4,
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                 WHERE id = ?1 AND audio_parts IS NULL",
                rusqlite::params![
                    id,
                    serde_json::to_string(&parts).map_err(StorageError::from)?,
                    size as i64,
                    size as f64 / BYTES_PER_SECOND as f64,
                ],
            )
            .map_err(StorageError::from)?;
    }
    info(database, data_directory, id)
}

/// Legge finché il buffer è pieno o il file finisce.
fn read_full(file: &mut fs::File, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

/// All'avvio: conclude le registrazioni interrotte da una chiusura
/// inattesa (nessuna può essere in corso), così si sincronizzano.
pub fn finish_interrupted(
    database: &Database,
    data_directory: &Path,
) -> Result<usize, MeetingError> {
    let ids: Vec<String> = database
        .connection()?
        .prepare("SELECT id FROM recordings WHERE audio_parts IS NULL")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()
        })
        .map_err(StorageError::from)?;
    for id in &ids {
        finish(database, data_directory, id)?;
    }
    Ok(ids.len())
}

/// Importa nel database le registrazioni del vecchio formato (un file JSON
/// accanto all'audio) e le conclude. Il file JSON viene eliminato solo dopo
/// l'inserimento.
pub fn import_legacy(database: &Database, data_directory: &Path) -> Result<usize, MeetingError> {
    let directory = directory(data_directory)?;
    let mut imported = 0;
    for entry in fs::read_dir(&directory)?.filter_map(Result::ok) {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        if valid_id(id).is_err() {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(meta) = serde_json::from_str::<LegacyMeta>(&text) else {
            tracing::warn!("metadati di una registrazione non leggibili");
            continue;
        };
        let note_id = meta.note_id.filter(|note| valid_id(note).is_ok());
        let language = if crate::ai::whisper::valid_language(&meta.language) {
            meta.language
        } else {
            default_language()
        };
        database
            .connection()?
            .execute(
                "INSERT OR IGNORE INTO recordings
                     (id, note_id, started_at, language, terms, transcribed)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    id,
                    note_id,
                    meta.started_at,
                    language,
                    crate::ai::whisper::clean_terms(&meta.terms),
                    meta.transcribed,
                ],
            )
            .map_err(StorageError::from)?;
        finish(database, data_directory, id)?;
        fs::remove_file(entry.path())?;
        imported += 1;
    }
    Ok(imported)
}

/// Registrazioni presenti, dalla più recente.
pub fn list(database: &Database, data_directory: &Path) -> Result<Vec<Recording>, MeetingError> {
    let rows: Vec<Row> = database
        .connection()?
        .prepare(&format!(
            "SELECT {COLUMNS} FROM recordings ORDER BY started_at DESC, id"
        ))
        .and_then(|mut statement| statement.query_map([], row)?.collect::<Result<_, _>>())
        .map_err(StorageError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| recording(data_directory, row))
        .collect())
}

/// Elimina i file di una registrazione (audio, download a metà, file
/// temporanei di una trascrizione interrotta).
pub(crate) fn remove_files(data_directory: &Path, id: &str) -> Result<(), MeetingError> {
    let audio = audio_path(data_directory, id)?;
    let directory = directory(data_directory)?;
    let others = [
        directory.join(format!("{id}.pcm.download")),
        directory.join(format!("{id}.whisper.wav")),
        directory.join(format!("{id}.whisper.json")),
    ];
    for path in std::iter::once(audio).chain(others) {
        match fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    Ok(())
}

/// Elimina la registrazione, anche dagli altri dispositivi con la
/// sincronizzazione.
pub fn delete(database: &Database, data_directory: &Path, id: &str) -> Result<(), MeetingError> {
    valid_id(id)?;
    database
        .connection()?
        .execute("DELETE FROM recordings WHERE id = ?1", [id])
        .map_err(StorageError::from)?;
    remove_files(data_directory, id)
}

/// Cambia la nota in cui inserire la trascrizione (per esempio perché
/// quella di origine è stata eliminata).
pub fn assign_note(
    database: &Database,
    data_directory: &Path,
    id: &str,
    note_id: Option<&str>,
) -> Result<Recording, MeetingError> {
    if let Some(note_id) = note_id {
        valid_id(note_id)?;
    }
    load(database, id)?;
    database
        .connection()?
        .execute(
            "UPDATE recordings SET note_id = ?2,
                 updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
             WHERE id = ?1",
            rusqlite::params![id, note_id],
        )
        .map_err(StorageError::from)?;
    info(database, data_directory, id)
}

pub fn mark_transcribed(database: &Database, id: &str) -> Result<(), MeetingError> {
    load(database, id)?;
    database
        .connection()?
        .execute(
            "UPDATE recordings SET transcribed = 1,
                 updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
             WHERE id = ?1",
            [id],
        )
        .map_err(StorageError::from)?;
    Ok(())
}

/// File dell'audio, se completo su questo dispositivo.
fn available_audio(
    database: &Database,
    data_directory: &Path,
    id: &str,
) -> Result<PathBuf, MeetingError> {
    let recording = info(database, data_directory, id)?;
    if !recording.audio_available {
        return Err(MeetingError::AudioMissing);
    }
    audio_path(data_directory, id)
}

fn samples(database: &Database, data_directory: &Path, id: &str) -> Result<Vec<i16>, MeetingError> {
    let mut bytes = Vec::new();
    fs::File::open(available_audio(database, data_directory, id)?)
        .map_err(|_| MeetingError::NotFound)?
        .read_to_end(&mut bytes)?;
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes(*pair))
        .collect())
}

/// File WAV completo della registrazione (per esportarla).
pub fn wav_file(
    database: &Database,
    data_directory: &Path,
    id: &str,
    target: &Path,
) -> Result<(), MeetingError> {
    let audio = available_audio(database, data_directory, id)?;
    let length = fs::metadata(&audio)
        .map_err(|_| MeetingError::NotFound)?
        .len();
    let mut source = fs::File::open(&audio)?;
    let mut output = fs::File::create(target)?;
    output.write_all(&wav_header(
        u32::try_from(length).map_err(|_| MeetingError::TooLong)?,
    ))?;
    source.seek(SeekFrom::Start(0))?;
    std::io::copy(&mut source, &mut output)?;
    output.sync_all()?;
    Ok(())
}

fn wav_header(data_bytes: u32) -> Vec<u8> {
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes()); // PCM
    header.extend_from_slice(&1u16.to_le_bytes()); // mono
    header.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    header.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    header.extend_from_slice(&2u16.to_le_bytes());
    header.extend_from_slice(&16u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data_bytes.to_le_bytes());
    header
}

/// WAV in memoria di un tratto di campioni.
pub fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let mut bytes = wav_header((samples.len() * 2) as u32);
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

/// Toglie i tratti di zeri esatti lasciati dalla cattura. WebKitGTK, con il
/// contesto audio a 16 kHz, alternava ogni 256 ms un blocco di voce e uno di
/// zeri: la voce arrivava spezzettata e la trascrizione era piena di errori.
/// Ripara anche le registrazioni fatte prima della correzione.
pub fn remove_dropouts(samples: &[i16]) -> Vec<i16> {
    let mut output = Vec::with_capacity(samples.len());
    let mut index = 0;
    while index < samples.len() {
        if samples[index] == 0 {
            let start = index;
            while index < samples.len() && samples[index] == 0 {
                index += 1;
            }
            if index - start < DROPOUT_SAMPLES {
                output.extend_from_slice(&samples[start..index]);
            }
        } else {
            output.push(samples[index]);
            index += 1;
        }
    }
    output
}

fn rms(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|s| f64::from(*s).powi(2)).sum();
    (sum / samples.len() as f64).sqrt()
}

/// Tratti `[inizio, fine)` (in campioni): al massimo 30 secondi, tagliati
/// nella finestra più silenziosa tra i 20 e i 30 secondi.
pub fn segments(samples: &[i16]) -> Vec<(usize, usize)> {
    let rate = SAMPLE_RATE as usize;
    let mut result = Vec::new();
    let mut start = 0;
    while start < samples.len() {
        let remaining = samples.len() - start;
        if remaining <= SEGMENT_MAX_SECONDS * rate {
            result.push((start, samples.len()));
            break;
        }
        let from = start + SEGMENT_MIN_SECONDS * rate;
        let to = start + SEGMENT_MAX_SECONDS * rate;
        let mut best = to;
        let mut quietest = f64::MAX;
        let mut window = from;
        while window + WINDOW_SAMPLES <= to {
            let level = rms(&samples[window..window + WINDOW_SAMPLES]);
            if level < quietest {
                quietest = level;
                best = window + WINDOW_SAMPLES / 2;
            }
            window += WINDOW_SAMPLES;
        }
        result.push((start, best));
        start = best;
    }
    result
}

/// Tratto di trascrizione con il suo tempo nella registrazione.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub text: String,
}

/// Istruzioni per il modello.
pub fn prompt(english: bool) -> (&'static str, &'static str) {
    if english {
        (
            "You are a transcriber. Write down exactly what is said in the audio, in the language it is spoken in. Do not translate, summarize, explain or add comments. If nobody speaks, answer with nothing.",
            "Transcribe this audio.",
        )
    } else {
        (
            "Sei un trascrittore. Scrivi esattamente ciò che viene detto nell'audio, nella lingua in cui è pronunciato. Non tradurre, non riassumere, non spiegare e non aggiungere commenti. Se nessuno parla, non rispondere nulla.",
            "Trascrivi questo audio.",
        )
    }
}

/// Trascrive una registrazione con Whisper (ADR 0036): un'unica passata
/// sull'audio ripulito dai buchi della cattura, con VAD, lingua e nomi della
/// registrazione. `on_progress` riceve la percentuale.
#[allow(clippy::too_many_arguments)]
pub fn transcribe_with_whisper(
    database: &Database,
    data_directory: &Path,
    id: &str,
    executable: &Path,
    model: &Path,
    vad_model: &Path,
    threads: usize,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u8),
) -> Result<Vec<TranscriptSegment>, MeetingError> {
    let recording = info(database, data_directory, id)?;
    let samples = remove_dropouts(&samples(database, data_directory, id)?);
    if samples.is_empty() || rms(&samples) < SILENCE_RMS / 4.0 {
        return Err(MeetingError::Silent);
    }
    let directory = directory(data_directory)?;
    let audio = directory.join(format!("{id}.whisper.wav"));
    let output = directory.join(format!("{id}.whisper"));
    fs::write(&audio, wav_bytes(&samples))?;
    let prompt = crate::ai::whisper::prompt(&recording.language, &recording.terms);
    let job = crate::ai::whisper::WhisperJob {
        executable,
        model,
        vad_model,
        audio: &audio,
        output: &output,
        language: &recording.language,
        prompt: &prompt,
        threads,
    };
    let result = crate::ai::whisper::run(&job, cancel, on_progress);
    // Il WAV temporaneo non resta in ogni caso.
    let _ = fs::remove_file(&audio);
    let segments = result?;
    mark_transcribed(database, id)?;
    Ok(segments)
}

/// Testo che un modello restituisce quando non c'è parlato.
fn is_empty_answer(text: &str) -> bool {
    let normalized: String = text
        .trim()
        .trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace())
        .to_lowercase();
    normalized.is_empty()
        || matches!(
            normalized.as_str(),
            "silenzio" | "silence" | "nessun parlato" | "no speech" | "musica" | "music"
        )
}

/// Trascrive una registrazione tratto per tratto. `on_segment` riceve
/// (tratti fatti, tratti totali, ultimo tratto se con testo).
#[allow(clippy::too_many_arguments)]
pub fn transcribe(
    database: &Database,
    data_directory: &Path,
    id: &str,
    provider: &dyn AiProvider,
    model: &str,
    english: bool,
    cancel: &AtomicBool,
    on_segment: &mut dyn FnMut(usize, usize, Option<&TranscriptSegment>),
) -> Result<Vec<TranscriptSegment>, MeetingError> {
    let samples = remove_dropouts(&samples(database, data_directory, id)?);
    let rate = f64::from(SAMPLE_RATE);
    let spoken: Vec<(usize, usize)> = segments(&samples)
        .into_iter()
        .filter(|(start, end)| rms(&samples[*start..*end]) >= SILENCE_RMS)
        .collect();
    if spoken.is_empty() {
        return Err(MeetingError::Silent);
    }
    let (instructions, request) = prompt(english);
    let total = spoken.len();
    on_segment(0, total, None);
    let mut transcript = Vec::new();
    for (index, (start, end)) in spoken.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiError::Cancelled.into());
        }
        let text = provider.transcribe_audio(
            model,
            instructions,
            request,
            &wav_bytes(&samples[start..end]),
            cancel,
        )?;
        let segment = TranscriptSegment {
            start_seconds: start as f64 / rate,
            end_seconds: end as f64 / rate,
            text: text.trim().to_owned(),
        };
        if is_empty_answer(&segment.text) {
            on_segment(index + 1, total, None);
        } else {
            on_segment(index + 1, total, Some(&segment));
            transcript.push(segment);
        }
    }
    mark_transcribed(database, id)?;
    Ok(transcript)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Parlato finto: un tono, con pause di silenzio.
    fn tone(seconds: f64) -> Vec<i16> {
        (0..(seconds * f64::from(SAMPLE_RATE)) as usize)
            .map(|i| ((i as f64 * 0.05).sin() * 8000.0) as i16)
            .collect()
    }

    fn silence(seconds: f64) -> Vec<i16> {
        vec![0; (seconds * f64::from(SAMPLE_RATE)) as usize]
    }

    fn bytes(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    struct FakeAudio {
        calls: Mutex<Vec<usize>>,
    }

    impl AiProvider for FakeAudio {
        fn list_models(&self) -> Result<Vec<String>, AiError> {
            Ok(Vec::new())
        }
        fn chat(
            &self,
            _: &str,
            _: &[crate::ai::provider::ChatMessage],
            _: f32,
            _: &AtomicBool,
            _: &mut dyn FnMut(&str),
        ) -> Result<String, AiError> {
            unreachable!()
        }
        fn embed(&self, _: &str, _: &[String], _: &AtomicBool) -> Result<Vec<Vec<f32>>, AiError> {
            unreachable!()
        }
        fn provenance(&self, model: &str) -> crate::ai::provider::Provenance {
            crate::ai::provider::Provenance {
                host: "finto".to_owned(),
                model: model.to_owned(),
                local: true,
            }
        }
        fn transcribe_audio(
            &self,
            _: &str,
            _: &str,
            _: &str,
            wav: &[u8],
            _: &AtomicBool,
        ) -> Result<String, AiError> {
            assert!(wav.starts_with(b"RIFF") && &wav[8..12] == b"WAVE");
            let mut calls = self.calls.lock().expect("lock");
            calls.push(wav.len());
            Ok(if calls.len() == 2 {
                "[silenzio]".to_owned()
            } else {
                format!("frase {}", calls.len())
            })
        }
    }

    /// `whisper-cli` finto: controlla gli argomenti e scrive il risultato.
    #[cfg(unix)]
    #[test]
    fn whisper_gets_language_terms_and_clean_audio() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().expect("dir");
        let db = Database::in_memory().expect("db");
        let script = directory.path().join("whisper-cli");
        let arguments = directory.path().join("argomenti.txt");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n\
                 out=''; audio=''\n\
                 while [ $# -gt 0 ]; do case \"$1\" in --output-file) out=\"$2\";; --file) audio=\"$2\";; esac; shift; done\n\
                 wc -c < \"$audio\" > \"$out.size\"\n\
                 printf '{{\"transcription\":[{{\"offsets\":{{\"from\":0,\"to\":1500}},\"text\":\" Ciao a tutti.\"}}]}}' > \"$out.json\"\n",
                arguments.display()
            ),
        )
        .expect("script");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod");

        let recording =
            start(&db, directory.path(), None, "en", "Anna Rossi\nVLAN").expect("start");
        assert_eq!(recording.language, "en");
        assert_eq!(recording.terms, "Anna Rossi, VLAN");
        assert!(start(&db, directory.path(), None, "fr", "").is_err());
        // Voce con i buchi di zeri della cattura: a Whisper arriva solo la voce.
        let voice = tone(2.0);
        let mut broken = Vec::new();
        for chunk in voice.chunks(4096) {
            broken.extend_from_slice(chunk);
            broken.extend(std::iter::repeat_n(0, 4096));
        }
        append(&db, directory.path(), &recording.id, &bytes(&broken)).expect("append");
        let mut progress = Vec::new();
        let segments = transcribe_with_whisper(
            &db,
            directory.path(),
            &recording.id,
            &script,
            Path::new("modello.bin"),
            Path::new("vad.bin"),
            4,
            &AtomicBool::new(false),
            &mut |p| progress.push(p),
        )
        .expect("whisper");
        assert_eq!(segments[0].text, "Ciao a tutti.");
        assert_eq!(progress.last(), Some(&100));
        let passed = fs::read_to_string(&arguments).expect("arguments");
        assert!(passed.contains("--language\nen\n"), "{passed}");
        assert!(
            passed.contains("Names and terms: Anna Rossi, VLAN."),
            "{passed}"
        );
        let size_file = directory
            .path()
            .join("recordings")
            .join(format!("{}.whisper.size", recording.id));
        let size: usize = fs::read_to_string(&size_file)
            .expect("size")
            .trim()
            .parse()
            .expect("n");
        assert_eq!(size, 44 + voice.len() * 2);
        // Nessun file temporaneo rimasto, registrazione segnata.
        assert!(
            !directory
                .path()
                .join("recordings")
                .join(format!("{}.whisper.wav", recording.id))
                .exists()
        );
        assert!(list(&db, directory.path()).expect("list")[0].transcribed);
    }

    #[test]
    fn capture_dropouts_are_removed_before_transcribing() {
        // Voce e blocchi di zeri esatti alternati ogni 4096 campioni, come
        // registrava WebKitGTK; i brevi zeri dentro la voce restano.
        let voice = tone(4.0);
        let mut broken = Vec::new();
        for chunk in voice.chunks(4096) {
            broken.extend_from_slice(chunk);
            broken.extend(std::iter::repeat_n(0, 4096));
        }
        let repaired = remove_dropouts(&broken);
        assert_eq!(repaired, voice);
        let short = [vec![100i16; 10], vec![0; 100], vec![100; 10]].concat();
        assert_eq!(remove_dropouts(&short), short);

        let directory = tempfile::tempdir().expect("dir");
        let db = Database::in_memory().expect("db");
        let recording = start(&db, directory.path(), None, "it", "").expect("start");
        append(&db, directory.path(), &recording.id, &bytes(&broken)).expect("append");
        let provider = FakeAudio {
            calls: Mutex::new(Vec::new()),
        };
        transcribe(
            &db,
            directory.path(),
            &recording.id,
            &provider,
            "audio",
            false,
            &AtomicBool::new(false),
            &mut |_, _, _| {},
        )
        .expect("transcribe");
        // Al modello arrivano solo i 4 secondi di voce, senza buchi.
        assert_eq!(
            provider.calls.lock().expect("lock")[0],
            44 + voice.len() * 2
        );
    }

    #[test]
    fn recordings_are_written_listed_and_deleted() {
        let directory = tempfile::tempdir().expect("dir");
        let db = Database::in_memory().expect("db");
        let note = uuid::Uuid::new_v4().to_string();
        let recording = start(&db, directory.path(), Some(&note), "it", "").expect("start");
        assert_eq!(recording.note_id.as_deref(), Some(note.as_str()));
        let duration =
            append(&db, directory.path(), &recording.id, &bytes(&tone(1.5))).expect("append");
        assert!((duration - 1.5).abs() < 0.01);
        assert!(append(&db, directory.path(), &recording.id, &[1, 2, 3]).is_err());
        assert!(append(&db, directory.path(), "../../etc/passwd", &[0, 0]).is_err());
        assert!(
            append(
                &db,
                directory.path(),
                &uuid::Uuid::new_v4().to_string(),
                &[0, 0]
            )
            .is_err()
        );
        let listed = list(&db, directory.path()).expect("list");
        assert_eq!(listed.len(), 1);
        assert!((listed[0].duration_seconds - 1.5).abs() < 0.01);
        assert_eq!(listed[0].size_bytes, 48_000);

        // La nota di destinazione si può cambiare, mai con un id non valido.
        let other = uuid::Uuid::new_v4().to_string();
        let moved =
            assign_note(&db, directory.path(), &recording.id, Some(&other)).expect("assign");
        assert_eq!(moved.note_id.as_deref(), Some(other.as_str()));
        assert!(assign_note(&db, directory.path(), &recording.id, Some("../x")).is_err());
        assert!(
            assign_note(
                &db,
                directory.path(),
                &uuid::Uuid::new_v4().to_string(),
                None
            )
            .is_err()
        );
        assert_eq!(
            list(&db, directory.path()).expect("list")[0]
                .note_id
                .as_deref(),
            Some(other.as_str())
        );

        let target = directory.path().join("export.wav");
        wav_file(&db, directory.path(), &recording.id, &target).expect("wav");
        let wav = fs::read(&target).expect("read");
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(wav.len(), 44 + 48_000);
        assert_eq!(
            u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]),
            SAMPLE_RATE
        );

        delete(&db, directory.path(), &recording.id).expect("delete");
        assert!(list(&db, directory.path()).expect("list").is_empty());
        delete(&db, directory.path(), &recording.id).expect("already gone");
    }

    #[test]
    fn legacy_recordings_move_to_the_database_and_interrupted_ones_finish() {
        let directory = tempfile::tempdir().expect("dir");
        let db = Database::in_memory().expect("db");
        let folder = directory.path().join(DIRECTORY);
        fs::create_dir_all(&folder).expect("folder");
        let id = uuid::Uuid::new_v4().to_string();
        let note = uuid::Uuid::new_v4().to_string();
        fs::write(folder.join(format!("{id}.pcm")), bytes(&tone(1.0))).expect("audio");
        fs::write(
            folder.join(format!("{id}.json")),
            format!(
                r#"{{"note_id":"{note}","started_at":"2026-11-20T10:00:00Z","transcribed":true,"language":"en","terms":"VLAN"}}"#
            ),
        )
        .expect("meta");
        // Metadati illeggibili e nomi non validi restano dove sono.
        fs::write(
            folder.join(format!("{}.json", uuid::Uuid::new_v4())),
            "{rotto",
        )
        .expect("broken");
        fs::write(folder.join("non-un-id.json"), "{}").expect("invalid name");

        assert_eq!(import_legacy(&db, directory.path()).expect("import"), 1);
        assert!(!folder.join(format!("{id}.json")).exists());
        let listed = list(&db, directory.path()).expect("list");
        assert_eq!(listed.len(), 1);
        let recording = &listed[0];
        assert_eq!(recording.note_id.as_deref(), Some(note.as_str()));
        assert!(recording.transcribed && recording.finished && recording.audio_available);
        assert_eq!(
            (recording.language.as_str(), recording.terms.as_str()),
            ("en", "VLAN")
        );
        assert_eq!(recording.size_bytes, 32_000);
        // Già importata: niente doppioni.
        assert_eq!(import_legacy(&db, directory.path()).expect("again"), 0);

        // Interrotta da una chiusura inattesa: conclusa all'avvio.
        let open = start(&db, directory.path(), None, "it", "").expect("start");
        append(&db, directory.path(), &open.id, &bytes(&tone(0.5))).expect("append");
        assert!(
            !info(&db, directory.path(), &open.id)
                .expect("info")
                .finished
        );
        assert_eq!(
            finish_interrupted(&db, directory.path()).expect("finish"),
            1
        );
        let finished = info(&db, directory.path(), &open.id).expect("info");
        assert!(finished.finished && finished.audio_available);
        assert!((finished.duration_seconds - 0.5).abs() < 0.01);

        // Audio troncato (per esempio da un download interrotto): non è
        // disponibile e non si esporta.
        let path = audio_path(directory.path(), &open.id).expect("path");
        fs::write(&path, [0u8; 10]).expect("truncate");
        let broken = info(&db, directory.path(), &open.id).expect("info");
        assert!(!broken.audio_available);
        assert!(matches!(
            wav_file(
                &db,
                directory.path(),
                &open.id,
                &directory.path().join("x.wav")
            ),
            Err(MeetingError::AudioMissing)
        ));
    }

    #[test]
    fn audio_parts_from_other_devices_are_validated() {
        let hash = "a".repeat(64);
        assert_eq!(
            parse_parts(&format!(r#"["{hash}"]"#)),
            Some(vec![hash.clone()])
        );
        assert_eq!(parse_parts("[]"), Some(Vec::new()));
        assert_eq!(parse_parts(r#"["../../etc/passwd"]"#), None);
        assert_eq!(parse_parts(&format!(r#"["{}"]"#, "A".repeat(64))), None);
        assert_eq!(parse_parts(r#"{"a":1}"#), None);
        let too_many = vec![hash; MAX_PARTS + 1];
        assert_eq!(
            parse_parts(&serde_json::to_string(&too_many).expect("json")),
            None
        );
    }

    #[test]
    fn segments_are_cut_in_pauses_and_silence_is_skipped() {
        // 25 s di parlato, pausa, 20 s di parlato, 40 s di silenzio, 5 s.
        let audio = [
            tone(25.0),
            silence(1.0),
            tone(20.0),
            silence(40.0),
            tone(5.0),
        ]
        .concat();
        let cuts = segments(&audio);
        let rate = SAMPLE_RATE as usize;
        assert!(cuts.iter().all(|(start, end)| end - start <= 30 * rate));
        // Il primo taglio cade nella pausa dopo 25 secondi.
        let first = cuts[0].1 as f64 / f64::from(SAMPLE_RATE);
        assert!((25.0..26.0).contains(&first), "{first}");
        assert_eq!(cuts.last().map(|cut| cut.1), Some(audio.len()));

        let directory = tempfile::tempdir().expect("dir");
        let db = Database::in_memory().expect("db");
        let recording = start(&db, directory.path(), None, "it", "").expect("start");
        append(&db, directory.path(), &recording.id, &bytes(&audio)).expect("append");
        let provider = FakeAudio {
            calls: Mutex::new(Vec::new()),
        };
        let mut progress = Vec::new();
        let transcript = transcribe(
            &db,
            directory.path(),
            &recording.id,
            &provider,
            "audio",
            false,
            &AtomicBool::new(false),
            &mut |done, total, segment| progress.push((done, total, segment.is_some())),
        )
        .expect("transcribe");
        let sent = provider.calls.lock().expect("lock").len();
        // I tratti di solo silenzio non vengono inviati.
        assert!(sent < cuts.len(), "{sent} su {}", cuts.len());
        // La risposta «[silenzio]» non entra nella trascrizione.
        assert_eq!(transcript.len(), sent - 1);
        assert_eq!(transcript[0].text, "frase 1");
        assert_eq!(transcript[0].start_seconds, 0.0);
        assert!(
            transcript
                .windows(2)
                .all(|pair| pair[0].end_seconds <= pair[1].start_seconds)
        );
        assert_eq!(progress.first(), Some(&(0, sent, false)));
        assert_eq!(progress.last().map(|p| p.0), Some(sent));
        assert!(list(&db, directory.path()).expect("list")[0].transcribed);

        // Solo silenzio: nessuna richiesta.
        let quiet = start(&db, directory.path(), None, "it", "").expect("start");
        append(&db, directory.path(), &quiet.id, &bytes(&silence(5.0))).expect("append");
        assert!(matches!(
            transcribe(
                &db,
                directory.path(),
                &quiet.id,
                &provider,
                "audio",
                false,
                &AtomicBool::new(false),
                &mut |_, _, _| {}
            ),
            Err(MeetingError::Silent)
        ));
        // Annullata prima di iniziare.
        assert!(matches!(
            transcribe(
                &db,
                directory.path(),
                &recording.id,
                &provider,
                "audio",
                false,
                &AtomicBool::new(true),
                &mut |_, _, _| {}
            ),
            Err(MeetingError::Ai(AiError::Cancelled))
        ));
    }
}
