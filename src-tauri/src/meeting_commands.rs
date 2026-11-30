//! Registrazione delle riunioni (ADR 0035): microfono della webview, audio
//! salvato man mano dal core (`greatnote_core::meeting`), esportazione in
//! WAV ed eliminazione. La trascrizione è in `ai_commands`.
//!
//! Il microfono si apre solo dopo un'azione esplicita: l'interfaccia chiama
//! [`allow_microphone`] subito prima di `getUserMedia`, e il gestore dei
//! permessi della webview concede il microfono solo in quel momento. La
//! fotocamera non viene mai concessa.

use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine as _;
use greatnote_core::{
    meeting::{self, Recording},
    storage::Database,
};
use tauri::{
    AppHandle, Manager, Runtime, State,
    webview::{PermissionKind, PermissionResponse, Webview},
};

use crate::file_access;

type CommandResult<T> = Result<T, String>;

/// Il microfono è stato chiesto dall'utente (pannello della registrazione
/// aperto).
static MICROPHONE_ALLOWED: AtomicBool = AtomicBool::new(false);

fn message(error: impl ToString) -> String {
    error.to_string()
}

fn data_directory(database: &Database) -> CommandResult<std::path::PathBuf> {
    database
        .data_directory()
        .map(std::path::Path::to_path_buf)
        .map_err(message)
}

/// Gestore dei permessi della webview: microfono solo se chiesto
/// dall'utente nella finestra principale, mai la fotocamera; il resto come
/// prima.
pub fn permission<R: Runtime>(webview: Webview<R>, kind: PermissionKind) -> PermissionResponse {
    match kind {
        PermissionKind::Microphone
            if webview.label() == "main" && MICROPHONE_ALLOWED.load(Ordering::SeqCst) =>
        {
            PermissionResponse::Allow
        }
        PermissionKind::Microphone | PermissionKind::Camera | PermissionKind::DisplayCapture => {
            PermissionResponse::Deny
        }
        _ => PermissionResponse::Default,
    }
}

/// Linux: WebKitGTK espone `getUserMedia` solo con l'impostazione attiva.
/// L'accesso resta comunque deciso da [`permission`].
pub fn enable_media_stream(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    if let Some(window) = app.get_webview_window("main") {
        let result = window.with_webview(|webview| {
            use webkit2gtk::{SettingsExt, WebViewExt};
            if let Some(settings) = webview.inner().settings() {
                settings.set_enable_media_stream(true);
            }
        });
        if let Err(error) = result {
            tracing::warn!("microfono della webview non attivato: {error}");
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
}

/// All'avvio: importa le registrazioni del vecchio formato (metadati in un
/// file JSON) e conclude quelle interrotte da una chiusura inattesa.
/// Un errore non blocca l'avvio: le registrazioni restano sul disco.
pub fn prepare_recordings(app: &AppHandle) {
    let database = app.state::<Database>();
    let Ok(directory) = data_directory(&database) else {
        return;
    };
    match meeting::import_legacy(&database, &directory) {
        Ok(0) => {}
        Ok(imported) => tracing::info!(imported, "registrazioni portate nel database"),
        Err(error) => tracing::warn!("registrazioni del vecchio formato non importate: {error}"),
    }
    match meeting::finish_interrupted(&database, &directory) {
        Ok(0) => {}
        Ok(finished) => tracing::info!(finished, "registrazioni interrotte concluse"),
        Err(error) => tracing::warn!("registrazioni interrotte non concluse: {error}"),
    }
}

/// Consente il microfono finché il pannello della registrazione è aperto.
#[tauri::command]
pub fn allow_microphone(allowed: bool) {
    MICROPHONE_ALLOWED.store(allowed, Ordering::SeqCst);
    tracing::info!(allowed, "microfono per la registrazione");
}

#[tauri::command]
pub fn start_recording(
    database: State<'_, Database>,
    note_id: Option<String>,
    language: Option<String>,
    terms: Option<String>,
) -> CommandResult<Recording> {
    let directory = data_directory(&database)?;
    let recording = meeting::start(
        &database,
        &directory,
        note_id.as_deref(),
        language.as_deref().unwrap_or("it"),
        terms.as_deref().unwrap_or_default(),
    )
    .map_err(message)?;
    tracing::info!("registrazione iniziata");
    Ok(recording)
}

/// Blocco di audio (PCM 16 bit, 16 kHz, mono, in base64). Restituisce la
/// durata registrata.
#[tauri::command]
pub fn append_recording(
    database: State<'_, Database>,
    id: String,
    data: String,
) -> CommandResult<f64> {
    if data.len() > meeting::MAX_CHUNK_BYTES * 4 / 3 + 4 {
        return Err(message(meeting::MeetingError::InvalidAudio));
    }
    let pcm = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|_| message(meeting::MeetingError::InvalidAudio))?;
    let directory = data_directory(&database)?;
    meeting::append(&database, &directory, &id, &pcm).map_err(message)
}

#[tauri::command]
pub fn list_recordings(database: State<'_, Database>) -> CommandResult<Vec<Recording>> {
    meeting::list(&database, &data_directory(&database)?).map_err(message)
}

/// Conclude una registrazione fermata: da qui l'audio si sincronizza.
#[tauri::command]
pub fn finish_recording(database: State<'_, Database>, id: String) -> CommandResult<Recording> {
    meeting::finish(&database, &data_directory(&database)?, &id).map_err(message)
}

/// Stato della nota collegata a una registrazione.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingNoteState {
    /// Registrazione senza nota.
    None,
    Active,
    Archived,
    Trash,
    /// La nota non esiste più su questo dispositivo.
    Missing,
}

/// Registrazione con il titolo e lo stato della nota collegata (pagina
/// "Registrazioni" delle impostazioni).
#[derive(Debug, Clone, serde::Serialize)]
pub struct RecordingEntry {
    #[serde(flatten)]
    pub recording: Recording,
    pub note_title: Option<String>,
    pub note_state: RecordingNoteState,
}

#[tauri::command]
pub fn recordings_overview(database: State<'_, Database>) -> CommandResult<Vec<RecordingEntry>> {
    let recordings = meeting::list(&database, &data_directory(&database)?).map_err(message)?;
    recordings
        .into_iter()
        .map(|recording| {
            let presence = match recording.note_id.as_deref() {
                Some(id) => Some(database.note_presence(id).map_err(message)?),
                None => None,
            };
            let (note_title, note_state) = match presence {
                None => (None, RecordingNoteState::None),
                Some(None) => (None, RecordingNoteState::Missing),
                Some(Some(note)) => {
                    let state = if note.trashed {
                        RecordingNoteState::Trash
                    } else if note.archived {
                        RecordingNoteState::Archived
                    } else {
                        RecordingNoteState::Active
                    };
                    (Some(note.title), state)
                }
            };
            Ok(RecordingEntry {
                recording,
                note_title,
                note_state,
            })
        })
        .collect()
}

/// Collega la registrazione a un'altra nota, che deve esistere e non essere
/// nel cestino.
#[tauri::command]
pub fn assign_recording(
    database: State<'_, Database>,
    id: String,
    note_id: String,
) -> CommandResult<Recording> {
    match database.note_presence(&note_id).map_err(message)? {
        Some(note) if !note.trashed => {}
        _ => return Err(message(greatnote_core::storage::StorageError::NoteNotFound)),
    }
    meeting::assign_note(&database, &data_directory(&database)?, &id, Some(&note_id))
        .map_err(message)
}

#[tauri::command]
pub fn delete_recording(database: State<'_, Database>, id: String) -> CommandResult<()> {
    meeting::delete(&database, &data_directory(&database)?, &id).map_err(message)?;
    tracing::info!("registrazione eliminata");
    Ok(())
}

/// Salva l'audio in un file WAV scelto dall'utente.
#[tauri::command]
pub async fn export_recording(
    app: AppHandle,
    id: String,
    title: String,
    file_name: String,
) -> CommandResult<Option<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let database = app.state::<Database>();
        let directory = data_directory(&database)?;
        let name = format!(
            "{}.wav",
            greatnote_core::transfer::sanitize_file_name(&file_name, "riunione")
        );
        let builder = crate::data_commands::dialog(&app, &title)
            .set_file_name(&name)
            .add_filter("WAV", &["wav"]);
        let Some(output) = file_access::pick_output(&app, builder, "wav")? else {
            return Ok(None);
        };
        meeting::wav_file(&database, &directory, &id, output.path()).map_err(message)?;
        output.finish(&app).map(Some)
    })
    .await
    .map_err(message)?
}
