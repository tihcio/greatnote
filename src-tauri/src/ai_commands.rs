//! Comandi delle funzioni AI (ADR 0010). Le chiamate di rete girano fuori
//! dal thread principale; ogni richiesta ha un identificativo per
//! l'annullamento. La chiave API resta nel portachiavi di sistema e non viene
//! mai restituita al frontend.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use greatnote_core::{
    ai::{
        AiError,
        builtin::BuiltinProvider,
        claude_code::{self, ClaudeCode, ClaudeCodeStatus},
        history::{HistoryEntry, HistoryKind, HistorySource, NewHistoryEntry},
        index::{AiIndexStatus, IndexProgress, IndexReport, SemanticResult, index_pending_notes},
        long_text::{self, LongTextEvent, Step, part_chars},
        planner_context::describe_now,
        prompt::{self, Language, MAX_QUESTION_CHARS, SuggestedTask, TransformAction, parse_tags},
        provider::{AiProvider, ApiKey, ChatMessage, OpenAiCompatible, Provenance},
        retrieval::{
            ContextSource, RetrievalMethod, SourceKind, SourceRef, SourceTarget, renumber,
        },
        settings::{AiSettings, Endpoint, OcrEngine, ProviderKind},
    },
    content::{document_to_ai_markdown, markdown_fragment_to_document, to_plain_text},
    ocr::{
        MAX_VISION_IMAGE_BYTES, TesseractInfo, is_context_overflow, prepare_for_vision,
        run_tesseract, tesseract_info, vision_prompt, vision_sizes,
    },
    pdf_text,
    storage::Database,
    time::{self, Zone},
};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State, ipc::Channel};

use crate::{
    builtin_ai_commands,
    data_commands::blocking,
    planner_commands::{UiLanguage, get_time_context},
};

type CommandResult<T> = Result<T, String>;

const KEYRING_SERVICE: &str = "dev.greatnote.notes";
const KEYRING_USER: &str = "ai-provider-api-key";
const MAX_API_KEY_LENGTH: usize = 4096;
const MAX_HISTORY_MESSAGES: usize = 50;
const MAX_MARKDOWN_CHARS: usize = 400_000;
pub const INDEX_PROGRESS_EVENT: &str = "ai-index-progress";
pub const INDEX_FINISHED_EVENT: &str = "ai-index-finished";
/// Controllo dell'indicizzazione automatica.
const AUTO_INDEX_INTERVAL: Duration = Duration::from_secs(90);

fn message(error: impl ToString) -> String {
    error.to_string()
}

/// Richieste in corso (per l'annullamento) e indicizzazione attiva.
#[derive(Default)]
pub struct AiJobs {
    requests: Mutex<HashMap<String, Arc<AtomicBool>>>,
    indexing: Mutex<Option<Arc<AtomicBool>>>,
    /// Lettura del testo di tutte le immagini in corso.
    image_text: Mutex<Option<Arc<AtomicBool>>>,
}

struct RequestGuard<'a> {
    jobs: &'a AiJobs,
    id: String,
    cancel: Arc<AtomicBool>,
}

impl Drop for RequestGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut requests) = self.jobs.requests.lock() {
            requests.remove(&self.id);
        }
    }
}

impl AiJobs {
    fn begin(&self, id: &str) -> CommandResult<RequestGuard<'_>> {
        if id.is_empty()
            || id.len() > 64
            || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err(greatnote_core::tr!(
                "Identificativo di richiesta non valido",
                "Invalid request ID"
            ));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.requests
            .lock()
            .map_err(|_| {
                greatnote_core::tr!(
                    "Stato delle richieste AI non disponibile",
                    "AI request state unavailable"
                )
            })?
            .insert(id.to_owned(), Arc::clone(&cancel));
        Ok(RequestGuard {
            jobs: self,
            id: id.to_owned(),
            cancel,
        })
    }

    fn cancel(&self, id: &str) {
        if let Ok(requests) = self.requests.lock()
            && let Some(flag) = requests.get(id)
        {
            flag.store(true, Ordering::Relaxed);
        }
    }

    fn begin_indexing(&self) -> Option<Arc<AtomicBool>> {
        let mut indexing = self.indexing.lock().ok()?;
        if indexing.is_some() {
            return None;
        }
        let flag = Arc::new(AtomicBool::new(false));
        *indexing = Some(Arc::clone(&flag));
        Some(flag)
    }

    fn end_indexing(&self) {
        if let Ok(mut indexing) = self.indexing.lock() {
            *indexing = None;
        }
    }

    fn cancel_indexing(&self) {
        if let Ok(indexing) = self.indexing.lock()
            && let Some(flag) = indexing.as_ref()
        {
            flag.store(true, Ordering::Relaxed);
        }
    }

    fn is_indexing(&self) -> bool {
        self.indexing
            .lock()
            .map(|indexing| indexing.is_some())
            .unwrap_or(false)
    }
}

// ---------------------------------------------------------------------------
// Portachiavi

fn keyring_error(error: String) -> String {
    message(AiError::Keyring(error))
}

fn read_api_key() -> CommandResult<Option<ApiKey>> {
    Ok(crate::secrets::read(KEYRING_SERVICE, KEYRING_USER)
        .map_err(keyring_error)?
        .and_then(ApiKey::new))
}

fn provider_for(settings: &AiSettings, endpoint: Endpoint) -> CommandResult<Box<dyn AiProvider>> {
    provider_with_key(settings, endpoint, None)
}

/// Come [`provider_for`], ma una chiave appena digitata (non ancora salvata)
/// ha la precedenza su quella del portachiavi.
fn provider_with_key(
    settings: &AiSettings,
    endpoint: Endpoint,
    typed_key: Option<ApiKey>,
) -> CommandResult<Box<dyn AiProvider>> {
    let timeout = Duration::from_secs(settings.timeout_seconds.into());
    if settings.provider == ProviderKind::ClaudeCode {
        let executable = claude_code::locate(&settings.claude_path).map_err(message)?;
        return Ok(Box::new(ClaudeCode::new(executable, timeout)));
    }
    if settings.provider == ProviderKind::Builtin {
        return Ok(Box::new(BuiltinProvider::new(
            builtin_ai_commands::runtime()?,
            settings,
            timeout,
        )));
    }
    let key = if typed_key.is_some() {
        typed_key
    } else if settings.use_api_key {
        Some(read_api_key()?.ok_or_else(|| {
            greatnote_core::tr!("Chiave API non trovata nel portachiavi: inseriscila di nuovo nelle impostazioni AI", "API key not found in system keyring: please re-enter it in AI settings")
        })?)
    } else {
        None
    };
    Ok(Box::new(OpenAiCompatible::new(endpoint, key, timeout)))
}

/// Impostazioni e provider per una richiesta che invia dati: AI attiva,
/// consenso per i server remoti, modello di chat scelto.
fn chat_provider(database: &Database) -> CommandResult<(AiSettings, Box<dyn AiProvider>)> {
    let settings = database.ai_settings().map_err(message)?;
    let endpoint = settings.ensure_usable().map_err(message)?;
    settings.ensure_chat_model().map_err(message)?;
    let provider = provider_for(&settings, endpoint)?;
    Ok((settings, provider))
}

fn language(app: &AppHandle) -> Language {
    if app.state::<UiLanguage>().is_english() {
        Language::En
    } else {
        Language::It
    }
}

/// Registra la richiesta nella cronologia, se attiva. Le richieste annullate
/// non vengono registrate; un errore di salvataggio non blocca la risposta.
#[allow(clippy::too_many_arguments)]
fn remember(
    database: &Database,
    settings: &AiSettings,
    provenance: &Provenance,
    kind: HistoryKind,
    conversation_id: Option<&str>,
    note_id: Option<&str>,
    prompt: &str,
    sources: Vec<HistorySource>,
    outcome: Result<&str, &AiError>,
) {
    if !settings.keep_history || matches!(outcome, Err(AiError::Cancelled)) {
        return;
    }
    let error = outcome.err().map(ToString::to_string);
    let entry = NewHistoryEntry {
        kind,
        conversation_id,
        note_id,
        prompt,
        response: outcome.unwrap_or_default(),
        sources,
        provenance,
        error: error.as_deref(),
    };
    if let Err(error) = database.ai_history_add(entry) {
        tracing::warn!("cronologia AI non salvata: {error}");
    }
}

// ---------------------------------------------------------------------------
// Impostazioni e stato

#[derive(Debug, Serialize)]
pub struct AiStatus {
    pub settings: AiSettings,
    /// Il server configurato è su questo computer.
    pub local: bool,
    pub host: String,
    pub index: AiIndexStatus,
    pub indexing: bool,
    /// Testo per singola richiesta: uno più lungo viene elaborato a parti.
    pub part_chars: usize,
}

fn status(database: &Database, jobs: &AiJobs) -> CommandResult<AiStatus> {
    let settings = database.ai_settings().map_err(message)?;
    let endpoint = settings.endpoint().map_err(message)?;
    let index = database.ai_index_status(&settings).map_err(message)?;
    Ok(AiStatus {
        local: endpoint.is_local(),
        host: endpoint.host,
        index,
        indexing: jobs.is_indexing(),
        part_chars: part_chars(&settings),
        settings,
    })
}

#[tauri::command]
pub async fn get_ai_status(app: AppHandle) -> CommandResult<AiStatus> {
    blocking(app, |app| {
        status(&app.state::<Database>(), &app.state::<AiJobs>())
    })
    .await
}

#[tauri::command]
pub async fn update_ai_settings(app: AppHandle, settings: AiSettings) -> CommandResult<AiStatus> {
    blocking(app, move |app| {
        let database = app.state::<Database>();
        let jobs = app.state::<AiJobs>();
        let previous = database.ai_settings().map_err(message)?;
        // La presenza della chiave cambia solo con i comandi del portachiavi.
        let settings = AiSettings {
            use_api_key: previous.use_api_key,
            ..settings
        };
        let saved = database.set_ai_settings(settings).map_err(message)?;
        if saved != previous {
            // L'indicizzazione in corso usa le impostazioni precedenti.
            jobs.cancel_indexing();
            // I server integrati non più usati liberano subito la memoria.
            if let Ok(runtime) = builtin_ai_commands::runtime() {
                runtime.stop_idle(Duration::ZERO);
            }
        }
        database.ai_purge_index(&saved).map_err(message)?;
        status(&database, &jobs)
    })
    .await
}

#[tauri::command]
pub async fn set_ai_api_key(app: AppHandle, key: String) -> CommandResult<AiStatus> {
    blocking(app, move |app| {
        let key = key.trim();
        if key.is_empty() || key.len() > MAX_API_KEY_LENGTH || key.chars().any(char::is_control) {
            return Err(greatnote_core::tr!(
                "Chiave API non valida",
                "Invalid API key"
            ));
        }
        crate::secrets::write(KEYRING_SERVICE, KEYRING_USER, key).map_err(keyring_error)?;
        let database = app.state::<Database>();
        let settings = database.ai_settings().map_err(message)?;
        database
            .set_ai_settings(AiSettings {
                use_api_key: true,
                ..settings
            })
            .map_err(message)?;
        status(&database, &app.state::<AiJobs>())
    })
    .await
}

#[tauri::command]
pub async fn delete_ai_api_key(app: AppHandle) -> CommandResult<AiStatus> {
    blocking(app, move |app| {
        crate::secrets::delete(KEYRING_SERVICE, KEYRING_USER).map_err(keyring_error)?;
        let database = app.state::<Database>();
        let settings = database.ai_settings().map_err(message)?;
        database
            .set_ai_settings(AiSettings {
                use_api_key: false,
                ..settings
            })
            .map_err(message)?;
        status(&database, &app.state::<AiJobs>())
    })
    .await
}

#[derive(Debug, Serialize)]
pub struct ConnectionTest {
    pub models: Vec<String>,
    pub local: bool,
    pub host: String,
    /// Solo per Claude Code: eseguibile, versione e stato dell'accesso.
    pub claude_code: Option<ClaudeCodeStatus>,
}

/// Prova la connessione con le impostazioni del modulo (anche non salvate) e
/// l'eventuale chiave digitata ma non ancora salvata: chiede solo l'elenco
/// dei modelli, senza inviare note. La chiave non viene conservata.
#[tauri::command]
pub async fn test_ai_connection(
    app: AppHandle,
    settings: AiSettings,
    api_key: Option<String>,
) -> CommandResult<ConnectionTest> {
    blocking(app, move |app| {
        let stored = app.state::<Database>().ai_settings().map_err(message)?;
        let settings = AiSettings {
            use_api_key: stored.use_api_key,
            ..settings
        }
        .validated()
        .map_err(message)?;
        let endpoint = settings.endpoint().map_err(message)?;
        let (local, host) = (endpoint.is_local(), endpoint.host.clone());
        if settings.provider == ProviderKind::ClaudeCode {
            // Nessuna richiesta al modello: versione e stato dell'accesso.
            let executable = claude_code::locate(&settings.claude_path).map_err(message)?;
            let status = ClaudeCode::new(executable, Duration::from_secs(30))
                .status()
                .map_err(message)?;
            if !status.logged_in {
                return Err(
                    greatnote_core::tr!("Claude Code è installato ma non hai effettuato l'accesso: apri un terminale, esegui `claude` e accedi", "Claude Code is installed but you are not logged in: open a terminal, run `claude`, and log in"),
                );
            }
            return Ok(ConnectionTest {
                models: claude_code::MODEL_ALIASES
                    .iter()
                    .map(|alias| (*alias).to_owned())
                    .collect(),
                local,
                host,
                claude_code: Some(status),
            });
        }
        if settings.provider == ProviderKind::Builtin {
            // Nessun processo avviato: motore presente e modelli scaricati.
            let runtime = builtin_ai_commands::runtime()?;
            if runtime.executable().is_none() {
                return Err(message(AiError::NotConfigured(
                    greatnote_core::tr_str!("il motore AI integrato non è incluso in questa installazione", "the built-in AI engine is not included in this installation"),
                )));
            }
            let models = runtime
                .store()
                .installed()
                .into_iter()
                .map(|model| model.id)
                .collect();
            return Ok(ConnectionTest {
                models,
                local,
                host,
                claude_code: None,
            });
        }
        let typed_key = api_key.and_then(ApiKey::new);
        let models = provider_with_key(&settings, endpoint, typed_key)?
            .list_models()
            .map_err(|error| match error {
                AiError::Unauthorized(_) => greatnote_core::tr!(
                    "{error}. Se il server richiede una chiave (per esempio Open WebUI: Impostazioni › Account › Chiavi API), inseriscila nel campo «Chiave API»", "{error}. If the server requires a key (for example Open WebUI: Settings › Account › API Keys), enter it in the “API key” field"
                ),
                other => message(other),
            })?;
        Ok(ConnectionTest {
            models,
            local,
            host,
            claude_code: None,
        })
    })
    .await
}

#[tauri::command]
pub fn cancel_ai_request(jobs: State<'_, AiJobs>, request_id: String) {
    jobs.cancel(&request_id);
}

// ---------------------------------------------------------------------------
// Chat con le note

#[derive(Debug, Serialize)]
pub struct PreparedContext {
    pub sources: Vec<ContextSource>,
    pub local: bool,
    pub host: String,
    /// Avviso se la ricerca semantica non era disponibile.
    pub warning: Option<String>,
}

/// Primo passo della chat: trova le fonti da inviare. Il frontend le mostra
/// (e per un server remoto chiede conferma) prima di [`ai_chat`].
#[tauri::command]
pub async fn ai_prepare_chat(
    app: AppHandle,
    request_id: String,
    question: String,
    note_id: Option<String>,
) -> CommandResult<PreparedContext> {
    blocking(app, move |app| {
        let jobs = app.state::<AiJobs>();
        let guard = jobs.begin(&request_id)?;
        let database = app.state::<Database>();
        let (settings, provider) = chat_provider(&database)?;
        let question = question.trim();
        if question.is_empty() {
            return Err(greatnote_core::tr!(
                "Scrivi una domanda",
                "Write a question"
            ));
        }
        if question.chars().count() > MAX_QUESTION_CHARS {
            return Err(message(AiError::InputTooLarge(MAX_QUESTION_CHARS)));
        }
        let endpoint = settings.endpoint().map_err(message)?;
        let mut warning = None;
        let sources = if let Some(note_id) = note_id {
            database
                .ai_note_context(&settings, &note_id)
                .map_err(message)?
        } else {
            let semantic = !settings.embedding_model.is_empty()
                && database.ai_index_status(&settings).map_err(message)?.chunks > 0;
            let vector = if semantic {
                match provider.embed(
                    &settings.embedding_model,
                    &[question.to_owned()],
                    &guard.cancel,
                ) {
                    Ok(mut vectors) => vectors.pop(),
                    Err(AiError::Cancelled) => return Err(message(AiError::Cancelled)),
                    Err(error) => {
                        warning = Some(greatnote_core::tr!(
                            "Ricerca semantica non disponibile, uso la ricerca testuale: {error}",
                            "Semantic search unavailable, using text search: {error}"
                        ));
                        None
                    }
                }
            } else {
                None
            };
            // Attività, eventi e promemoria hanno al massimo metà del budget;
            // le note usano il resto.
            let planner = database
                .ai_planner_context(
                    &settings,
                    question,
                    time::now(),
                    &Zone::system(),
                    language(app),
                    (settings.max_context_chars as usize / 2).max(1_000),
                )
                .map_err(message)?;
            let planner_chars: usize = planner.iter().map(|s| s.text.chars().count()).sum();
            let note_settings = AiSettings {
                max_context_chars: settings
                    .max_context_chars
                    .saturating_sub(u32::try_from(planner_chars).unwrap_or(u32::MAX)),
                ..settings.clone()
            };
            let notes = database
                .ai_retrieve(&note_settings, question, vector.as_deref())
                .map_err(message)?;
            // Domande sul calendario: prima gli elementi del periodo.
            let mut sources = if planner.iter().any(|s| s.method == RetrievalMethod::Date) {
                planner.into_iter().chain(notes).collect::<Vec<_>>()
            } else {
                notes.into_iter().chain(planner).collect::<Vec<_>>()
            };
            renumber(&mut sources);
            sources
        };
        Ok(PreparedContext {
            sources,
            local: endpoint.is_local(),
            host: endpoint.host,
            warning,
        })
    })
    .await
}

#[derive(Debug, Serialize)]
pub struct AiAnswer {
    pub text: String,
    /// Fonti effettivamente inviate, numerate come nelle citazioni.
    pub sources: Vec<ContextSource>,
    pub provenance: Provenance,
}

#[tauri::command]
pub async fn ai_chat(
    app: AppHandle,
    request_id: String,
    question: String,
    history: Vec<ChatMessage>,
    sources: Vec<SourceRef>,
    conversation_id: Option<String>,
    on_delta: Channel<String>,
) -> CommandResult<AiAnswer> {
    blocking(app, move |app| {
        if history.len() > MAX_HISTORY_MESSAGES {
            return Err(greatnote_core::tr!(
                "Conversazione troppo lunga: iniziane una nuova",
                "Conversation too long: start a new one"
            ));
        }
        let jobs = app.state::<AiJobs>();
        let guard = jobs.begin(&request_id)?;
        let database = app.state::<Database>();
        let (settings, provider) = chat_provider(&database)?;
        let zone = Zone::system();
        let language = language(app);
        let sources = database
            .ai_resolve_sources(&settings, &sources, &zone, language)
            .map_err(message)?;
        let now = describe_now(time::now(), &zone, language);
        let messages = prompt::chat_messages(language, &history, &question, &sources, Some(&now))
            .map_err(message)?;
        let provenance = provider.provenance(&settings.chat_model);
        let result = provider.chat(
            &settings.chat_model,
            &messages,
            0.3,
            &guard.cancel,
            &mut |delta| {
                let _ = on_delta.send(delta.to_owned());
            },
        );
        remember(
            &database,
            &settings,
            &provenance,
            HistoryKind::Chat,
            conversation_id.as_deref(),
            None,
            &question,
            sources.iter().map(HistorySource::from).collect(),
            result.as_deref(),
        );
        Ok(AiAnswer {
            text: result.map_err(message)?,
            sources,
            provenance,
        })
    })
    .await
}

// ---------------------------------------------------------------------------
// Modifiche e suggerimenti sulla nota

#[derive(Debug, Serialize)]
pub struct AiTextResult {
    pub text: String,
    pub provenance: Provenance,
}

/// Verifica che la nota esista e non sia in un taccuino escluso.
fn ensure_note_allowed(
    database: &Database,
    settings: &AiSettings,
    note_id: &str,
) -> CommandResult<greatnote_core::domain::note::Note> {
    let note = database.get_note(note_id).map_err(message)?;
    if settings.is_excluded(note.notebook_id.as_deref()) {
        return Err(message(AiError::ExcludedNote));
    }
    Ok(note)
}

/// Avanzamento di una modifica AI, inviato mentre è in corso.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum TransformEvent {
    Delta {
        text: String,
    },
    Progress {
        merging: bool,
        current: usize,
        total: usize,
    },
    /// Si ricomincia con parti più piccole: il testo ricevuto va tolto.
    Reset,
}

impl From<LongTextEvent<'_>> for TransformEvent {
    fn from(event: LongTextEvent<'_>) -> Self {
        match event {
            LongTextEvent::Delta(text) => Self::Delta {
                text: text.to_owned(),
            },
            LongTextEvent::Progress {
                step,
                current,
                total,
            } => Self::Progress {
                merging: step == Step::Merge,
                current,
                total,
            },
            LongTextEvent::Reset => Self::Reset,
        }
    }
}

#[tauri::command]
pub async fn ai_transform(
    app: AppHandle,
    request_id: String,
    note_id: Option<String>,
    action: TransformAction,
    text: String,
    on_event: Channel<TransformEvent>,
) -> CommandResult<AiTextResult> {
    blocking(app, move |app| {
        let jobs = app.state::<AiJobs>();
        let guard = jobs.begin(&request_id)?;
        let database = app.state::<Database>();
        let (settings, provider) = chat_provider(&database)?;
        if let Some(note_id) = &note_id {
            ensure_note_allowed(&database, &settings, note_id)?;
        }
        let language = language(app);
        let label = action.label(language);
        let provenance = provider.provenance(&settings.chat_model);
        let result = long_text::Request {
            provider: provider.as_ref(),
            model: &settings.chat_model,
            language,
            cancel: &guard.cancel,
            part_chars: part_chars(&settings),
        }
        .transform(&action, &text, &mut |event| {
            let _ = on_event.send(event.into());
        });
        let excerpt: String = text.trim().chars().take(300).collect();
        remember(
            &database,
            &settings,
            &provenance,
            HistoryKind::Transform,
            None,
            note_id.as_deref(),
            &if excerpt.is_empty() {
                label
            } else {
                format!("{label}: {excerpt}")
            },
            Vec::new(),
            result.as_deref(),
        );
        let text = result.map_err(message)?;
        if text.is_empty() {
            return Err(message(AiError::InvalidResponse(greatnote_core::tr!(
                "il modello ha restituito un testo vuoto",
                "the model returned an empty text"
            ))));
        }
        Ok(AiTextResult { text, provenance })
    })
    .await
}

/// Spiega le differenze tra una revisione e la versione attuale della nota.
/// I testi vengono letti qui dal database: dal frontend arriva solo l'id.
#[tauri::command]
pub async fn ai_compare_revision(
    app: AppHandle,
    request_id: String,
    revision_id: String,
    on_delta: Channel<String>,
) -> CommandResult<AiTextResult> {
    blocking(app, move |app| {
        let jobs = app.state::<AiJobs>();
        let guard = jobs.begin(&request_id)?;
        let database = app.state::<Database>();
        let (settings, provider) = chat_provider(&database)?;
        let revision = database.get_note_revision(&revision_id).map_err(message)?;
        let note = ensure_note_allowed(&database, &settings, &revision.revision.note_id)?;
        let language = language(app);
        let messages = prompt::compare_messages(
            language,
            &revision.revision.title,
            &to_plain_text(&revision.content),
            &note.title,
            &to_plain_text(&note.content),
        )
        .map_err(message)?;
        let provenance = provider.provenance(&settings.chat_model);
        let result = provider.chat(
            &settings.chat_model,
            &messages,
            0.2,
            &guard.cancel,
            &mut |delta| {
                let _ = on_delta.send(delta.to_owned());
            },
        );
        let label = match language {
            Language::It => "Confronta versioni",
            Language::En => "Compare versions",
        };
        remember(
            &database,
            &settings,
            &provenance,
            HistoryKind::Transform,
            None,
            Some(&note.id),
            &format!("{label}: {} ({})", note.title, revision.revision.created_at),
            Vec::new(),
            result.as_deref(),
        );
        let text = result.map_err(message)?;
        if text.is_empty() {
            return Err(message(AiError::InvalidResponse(greatnote_core::tr!(
                "il modello ha restituito un testo vuoto",
                "the model returned an empty text"
            ))));
        }
        Ok(AiTextResult { text, provenance })
    })
    .await
}

#[derive(Debug, Serialize)]
pub struct TagSuggestions {
    pub tags: Vec<String>,
    pub provenance: Provenance,
}

#[tauri::command]
pub async fn ai_suggest_tags(
    app: AppHandle,
    request_id: String,
    note_id: String,
) -> CommandResult<TagSuggestions> {
    blocking(app, move |app| {
        let jobs = app.state::<AiJobs>();
        let guard = jobs.begin(&request_id)?;
        let database = app.state::<Database>();
        let (settings, provider) = chat_provider(&database)?;
        let note = ensure_note_allowed(&database, &settings, &note_id)?;
        let existing: Vec<String> = database
            .list_tags()
            .map_err(message)?
            .into_iter()
            .map(|tag| tag.name)
            .collect();
        let messages = prompt::tag_messages(
            language(app),
            &note.title,
            // Per i tag basta l'inizio di una nota più lunga del contesto.
            &to_plain_text(&note.content)
                .chars()
                .take(part_chars(&settings))
                .collect::<String>(),
            &existing,
        )
        .map_err(message)?;
        let provenance = provider.provenance(&settings.chat_model);
        let result = provider
            .chat(
                &settings.chat_model,
                &messages,
                0.1,
                &guard.cancel,
                &mut |_| {},
            )
            .and_then(|answer| parse_tags(&answer));
        let joined = result.as_ref().map(|tags| tags.join(", "));
        remember(
            &database,
            &settings,
            &provenance,
            HistoryKind::Tags,
            None,
            Some(&note_id),
            &note.title,
            Vec::new(),
            joined.as_deref().map_err(|error| *error),
        );
        Ok(TagSuggestions {
            tags: result.map_err(message)?,
            provenance,
        })
    })
    .await
}

#[derive(Debug, Serialize)]
pub struct TaskSuggestions {
    pub tasks: Vec<SuggestedTask>,
    pub provenance: Provenance,
}

#[tauri::command]
pub async fn ai_extract_tasks(
    app: AppHandle,
    request_id: String,
    note_id: String,
) -> CommandResult<TaskSuggestions> {
    blocking(app, move |app| {
        let jobs = app.state::<AiJobs>();
        let guard = jobs.begin(&request_id)?;
        let database = app.state::<Database>();
        let (settings, provider) = chat_provider(&database)?;
        let note = ensure_note_allowed(&database, &settings, &note_id)?;
        let provenance = provider.provenance(&settings.chat_model);
        let result = long_text::Request {
            provider: provider.as_ref(),
            model: &settings.chat_model,
            language: language(app),
            cancel: &guard.cancel,
            part_chars: part_chars(&settings),
        }
        .extract_tasks(
            &note.title,
            &to_plain_text(&note.content),
            &get_time_context().today,
        );
        let listed = result.as_ref().map(|tasks| {
            tasks
                .iter()
                .map(|task| match &task.due_date {
                    Some(date) => format!("- {} ({date})", task.title),
                    None => format!("- {}", task.title),
                })
                .collect::<Vec<_>>()
                .join("\n")
        });
        remember(
            &database,
            &settings,
            &provenance,
            HistoryKind::Tasks,
            None,
            Some(&note_id),
            &note.title,
            Vec::new(),
            listed.as_deref().map_err(|error| *error),
        );
        Ok(TaskSuggestions {
            tasks: result.map_err(message)?,
            provenance,
        })
    })
    .await
}

/// Converte il Markdown prodotto dall'AI nel formato dei documenti, per
/// mostrarlo formattato e per inserirlo nell'editor quando l'utente applica
/// una proposta. `keep_line_breaks` conserva gli a capo semplici (chat).
#[tauri::command]
pub fn ai_markdown_to_document(
    markdown: String,
    keep_line_breaks: Option<bool>,
) -> CommandResult<Value> {
    if markdown.chars().count() > MAX_MARKDOWN_CHARS {
        return Err(message(AiError::InputTooLarge(MAX_MARKDOWN_CHARS)));
    }
    Ok(markdown_fragment_to_document(
        &markdown,
        keep_line_breaks.unwrap_or(false),
    ))
}

/// Markdown della nota o della selezione da inviare a `ai_transform`, senza
/// testi cifrati né immagini.
#[tauri::command]
pub fn ai_document_to_markdown(document: Value) -> String {
    document_to_ai_markdown(&document)
}

// ---------------------------------------------------------------------------
// Indice semantico

#[derive(Debug, Clone, Serialize)]
pub struct IndexFinished {
    pub report: Option<IndexReport>,
    pub error: Option<String>,
    pub cancelled: bool,
}

/// Esegue un ciclo di indicizzazione nel thread corrente. `None` se ne era
/// già in corso un altro.
fn run_indexing(app: &AppHandle) -> Option<IndexFinished> {
    let jobs = app.state::<AiJobs>();
    let cancel = jobs.begin_indexing()?;
    let database = app.state::<Database>();
    let outcome = (|| -> CommandResult<IndexReport> {
        let settings = database.ai_settings().map_err(message)?;
        let endpoint = settings.ensure_usable().map_err(message)?;
        settings.ensure_embedding_model().map_err(message)?;
        let provider = provider_for(&settings, endpoint)?;
        index_pending_notes(
            &database,
            provider.as_ref(),
            &settings,
            &cancel,
            &mut |progress: IndexProgress| {
                let _ = app.emit(INDEX_PROGRESS_EVENT, progress);
            },
        )
        .map_err(|error| match error {
            AiError::Cancelled => String::new(),
            other => message(other),
        })
    })();
    jobs.end_indexing();
    let finished = match outcome {
        Ok(report) => IndexFinished {
            report: Some(report),
            error: None,
            cancelled: false,
        },
        Err(error) if error.is_empty() => IndexFinished {
            report: None,
            error: None,
            cancelled: true,
        },
        Err(error) => IndexFinished {
            report: None,
            error: Some(error),
            cancelled: false,
        },
    };
    let _ = app.emit(INDEX_FINISHED_EVENT, finished.clone());
    Some(finished)
}

/// Avvia l'indicizzazione in background; l'avanzamento arriva con gli eventi
/// `ai-index-progress` e `ai-index-finished`.
#[tauri::command]
pub fn start_ai_indexing(app: AppHandle, jobs: State<'_, AiJobs>) -> CommandResult<()> {
    if jobs.is_indexing() {
        return Err(greatnote_core::tr!(
            "Indicizzazione già in corso",
            "Indexing already in progress"
        ));
    }
    thread::Builder::new()
        .name("ai-index".to_owned())
        .spawn(move || {
            run_indexing(&app);
        })
        .map_err(message)?;
    Ok(())
}

#[tauri::command]
pub fn cancel_ai_indexing(jobs: State<'_, AiJobs>) {
    jobs.cancel_indexing();
}

#[tauri::command]
pub async fn clear_ai_index(app: AppHandle) -> CommandResult<AiStatus> {
    blocking(app, |app| {
        let jobs = app.state::<AiJobs>();
        jobs.cancel_indexing();
        let database = app.state::<Database>();
        database.ai_clear_index().map_err(message)?;
        status(&database, &jobs)
    })
    .await
}

#[tauri::command]
pub async fn ai_semantic_search(
    app: AppHandle,
    request_id: String,
    query: String,
    limit: u32,
) -> CommandResult<Vec<SemanticResult>> {
    blocking(app, move |app| {
        let jobs = app.state::<AiJobs>();
        let guard = jobs.begin(&request_id)?;
        let database = app.state::<Database>();
        let settings = database.ai_settings().map_err(message)?;
        let endpoint = settings.ensure_usable().map_err(message)?;
        let model = settings
            .ensure_embedding_model()
            .map_err(message)?
            .to_owned();
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        if query.chars().count() > MAX_QUESTION_CHARS {
            return Err(message(AiError::InputTooLarge(MAX_QUESTION_CHARS)));
        }
        let provider = provider_for(&settings, endpoint)?;
        let provenance = provider.provenance(&model);
        let result = provider
            .embed(&model, &[query.to_owned()], &guard.cancel)
            .and_then(|mut vectors| {
                vectors.pop().ok_or_else(|| {
                    AiError::InvalidResponse(greatnote_core::tr!(
                        "il server non ha restituito l'embedding",
                        "the server did not return the embedding"
                    ))
                })
            })
            .and_then(|vector| {
                database
                    .ai_semantic_search(&settings, &vector, limit.clamp(1, 50) as usize)
                    .map_err(AiError::from)
            });
        let summary = result.as_ref().map(|results| {
            results
                .iter()
                .map(|result| format!("- {}", result.note.title))
                .collect::<Vec<_>>()
                .join("\n")
        });
        let sources = result
            .as_ref()
            .map(|results| {
                results
                    .iter()
                    .enumerate()
                    .map(|(index, result)| HistorySource {
                        number: index + 1,
                        kind: SourceKind::Note,
                        note_id: result.note.id.clone(),
                        item_id: String::new(),
                        title: result.note.title.clone(),
                        open: Some(SourceTarget::note(&result.note.id)),
                    })
                    .collect()
            })
            .unwrap_or_default();
        remember(
            &database,
            &settings,
            &provenance,
            HistoryKind::Search,
            None,
            None,
            query,
            sources,
            summary.as_deref().map_err(|error| *error),
        );
        result.map_err(message)
    })
    .await
}

// ---------------------------------------------------------------------------
// Immagini: visualizzazione e lettura del testo

pub const IMAGE_TEXT_PROGRESS_EVENT: &str = "image-text-progress";
pub const IMAGE_TEXT_FINISHED_EVENT: &str = "image-text-finished";

fn data_directory(database: &Database) -> CommandResult<std::path::PathBuf> {
    database
        .data_directory()
        .map(std::path::Path::to_path_buf)
        .map_err(message)
}

/// Byte di un'immagine allegata (verificata con l'hash), per mostrarla nel
/// testo della nota. Solo immagini, mai altri file.
#[tauri::command]
pub async fn read_attachment_image(
    app: AppHandle,
    attachment_id: String,
) -> CommandResult<tauri::ipc::Response> {
    blocking(app, move |app| {
        let database = app.state::<Database>();
        let directory = data_directory(&database)?;
        let image = database
            .image_for_ocr(&attachment_id, &directory)
            .map_err(message)?;
        Ok(tauri::ipc::Response::new(image.bytes))
    })
    .await
}

#[derive(Debug, Serialize)]
pub struct ImageTextCapabilities {
    pub tesseract: Option<TesseractInfo>,
    pub pending_images: u64,
}

#[tauri::command]
pub async fn image_text_capabilities(app: AppHandle) -> CommandResult<ImageTextCapabilities> {
    blocking(app, |app| {
        Ok(ImageTextCapabilities {
            tesseract: tesseract_info(),
            pending_images: app
                .state::<Database>()
                .count_images_without_text()
                .map_err(message)?,
        })
    })
    .await
}

/// Legge il testo di un allegato con il motore scelto: un'immagine con
/// l'OCR; un PDF direttamente, e con l'OCR le sue pagine scansionate.
/// Restituisce l'esito da salvare (o l'annullamento, che non viene salvato)
/// e il nome del motore.
fn read_text_of(
    app: &AppHandle,
    database: &Database,
    settings: &AiSettings,
    attachment_id: &str,
    cancel: &AtomicBool,
) -> CommandResult<(Result<String, AiError>, String)> {
    let directory = data_directory(database)?;
    let attachment = database
        .attachment_for_text(attachment_id, &directory)
        .map_err(message)?;
    if attachment.attachment.mime_type != "application/pdf" {
        return read_image_bytes(
            app,
            settings,
            &attachment.bytes,
            &attachment.attachment.mime_type,
            attachment.notebook_id.as_deref(),
            cancel,
        );
    }
    let content = match pdf_text::read(&attachment.bytes, true) {
        Ok(content) => content,
        Err(error) => {
            return Ok((
                Err(AiError::Ocr(error.to_string())),
                pdf_text::ENGINE.to_owned(),
            ));
        }
    };
    // Pagine scansionate: ognuna con l'OCR, come un'immagine.
    let mut read = std::collections::HashMap::new();
    let mut engine = None;
    for page in content.pages.iter().filter(|page| !page.has_text()) {
        let Some(image) = &page.image else {
            continue;
        };
        if cancel.load(Ordering::Relaxed) {
            return Ok((Err(AiError::Cancelled), pdf_text::ENGINE.to_owned()));
        }
        let (outcome, name) = read_image_bytes(
            app,
            settings,
            &image.bytes,
            image.mime,
            attachment.notebook_id.as_deref(),
            cancel,
        )?;
        match outcome {
            Ok(text) => {
                read.insert(page.number, text);
                engine = Some(name);
            }
            Err(AiError::Cancelled) => {
                return Ok((Err(AiError::Cancelled), pdf_text::ENGINE.to_owned()));
            }
            // Una pagina non letta non ferma le altre; se nessuna si legge
            // l'errore resta sull'allegato.
            Err(error) if read.is_empty() && content.pages.iter().all(|page| !page.has_text()) => {
                return Ok((Err(error), name));
            }
            Err(error) => tracing::warn!(page = page.number, "pagina del PDF non letta: {error}"),
        }
    }
    let text = content.text_with(&|number| read.get(&number).cloned());
    // Pagine scansionate di cui non si è potuta preparare l'immagine: meglio
    // un errore visibile che un PDF «letto» senza testo.
    if text.trim().is_empty()
        && content.pages_without_text() > 0
        && content.pages.iter().all(|page| page.image.is_none())
    {
        return Ok((
            Err(AiError::Ocr(greatnote_core::tr!(
                "le pagine scansionate del PDF sono in un formato immagine non supportato",
                "the scanned pages of the PDF use an unsupported image format"
            ))),
            pdf_text::ENGINE.to_owned(),
        ));
    }
    let engine = match engine {
        Some(name) => format!("{} + {name}", pdf_text::ENGINE),
        None => pdf_text::ENGINE.to_owned(),
    };
    Ok((Ok(text), engine))
}

/// Legge il testo di un'immagine con il motore scelto.
fn read_image_bytes(
    app: &AppHandle,
    settings: &AiSettings,
    bytes: &[u8],
    mime_type: &str,
    notebook_id: Option<&str>,
    cancel: &AtomicBool,
) -> CommandResult<(Result<String, AiError>, String)> {
    let timeout = Duration::from_secs(settings.timeout_seconds.into());
    match settings.ocr_engine {
        OcrEngine::Tesseract => {
            let info = tesseract_info().ok_or_else(|| {
                greatnote_core::tr!("Tesseract non è installato: su Fedora `sudo dnf install tesseract tesseract-langpack-ita`, oppure scegli il modello AI", "Tesseract is not installed: on Fedora run `sudo dnf install tesseract tesseract-langpack-ita`, or choose the AI model")
            })?;
            Ok((
                run_tesseract(&info, bytes, timeout, cancel),
                "Tesseract".to_owned(),
            ))
        }
        OcrEngine::Ai => {
            let endpoint = settings.ensure_usable().map_err(message)?;
            if settings.is_excluded(notebook_id) {
                return Err(message(AiError::ExcludedNote));
            }
            let model = if settings.provider == ProviderKind::ClaudeCode {
                settings.chat_model.clone()
            } else if settings.provider == ProviderKind::Builtin {
                // I modelli integrati per la chat non leggono le immagini.
                if settings.vision_model.is_empty() {
                    return Err(message(AiError::NotConfigured(greatnote_core::tr_str!(
                        "scegli e scarica un modello per le immagini nelle impostazioni AI",
                        "choose and download a model for images in AI settings"
                    ))));
                }
                settings.vision_model.clone()
            } else if !settings.vision_model.is_empty() {
                settings.vision_model.clone()
            } else {
                settings.ensure_chat_model().map_err(message)?.to_owned()
            };
            let provider = provider_for(settings, endpoint)?;
            let (instructions, request) = vision_prompt(language(app));
            // Immagine ridotta (meno token); se il server segnala contesto
            // insufficiente si riprova più piccola.
            let mut outcome = Err(AiError::Ocr(greatnote_core::tr!(
                "nessun tentativo",
                "no attempt"
            )));
            for side in vision_sizes(settings.vision_max_side) {
                let prepared = match prepare_for_vision(bytes, mime_type, side) {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        outcome = Err(error);
                        break;
                    }
                };
                if prepared.bytes.len() > MAX_VISION_IMAGE_BYTES {
                    outcome = Err(AiError::Ocr(greatnote_core::tr!(
                        "immagine oltre 5 MB anche dopo la riduzione",
                        "image over 5 MB even after reduction"
                    )));
                    continue;
                }
                outcome = provider.read_image(
                    &model,
                    instructions,
                    request,
                    &prepared.bytes,
                    prepared.mime,
                    cancel,
                );
                match &outcome {
                    Err(error) if is_context_overflow(error) => continue,
                    _ => break,
                }
            }
            if let Err(error) = &outcome
                && is_context_overflow(error)
            {
                outcome = Err(AiError::Ocr(greatnote_core::tr!(
                    "{error}. Anche ridotta l'immagine non entra nel contesto del modello: aumenta il contesto del server (llama.cpp: -c 8192; Ollama: num_ctx 8192) o abbassa la risoluzione nelle impostazioni AI",
                    "{error}. Even reduced, the image does not fit in the model context: increase the server context (llama.cpp: -c 8192; Ollama: num_ctx 8192) or lower the resolution in AI settings"
                )));
            }
            Ok((outcome, provider.provenance(&model).model))
        }
    }
}

#[tauri::command]
pub async fn read_image_text(
    app: AppHandle,
    request_id: String,
    attachment_id: String,
) -> CommandResult<greatnote_core::domain::note::Attachment> {
    blocking(app, move |app| {
        let jobs = app.state::<AiJobs>();
        let guard = jobs.begin(&request_id)?;
        let database = app.state::<Database>();
        let settings = database.ai_settings().map_err(message)?;
        let (outcome, engine) =
            read_text_of(app, &database, &settings, &attachment_id, &guard.cancel)?;
        match outcome {
            Err(AiError::Cancelled) => Err(message(AiError::Cancelled)),
            outcome => {
                let error = outcome.as_ref().err().map(ToString::to_string);
                database
                    .store_image_text(
                        &attachment_id,
                        outcome
                            .as_deref()
                            .map_err(|_| error.as_deref().unwrap_or_default()),
                        &engine,
                    )
                    .map_err(message)
            }
        }
    })
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct ImageTextFinished {
    pub read: u64,
    pub failed: u64,
    pub skipped: u64,
    pub error: Option<String>,
    pub cancelled: bool,
}

/// Legge il testo di tutte le immagini non ancora lette, in background.
#[tauri::command]
pub fn start_image_text_all(
    app: AppHandle,
    jobs: State<'_, AiJobs>,
    include_failed: bool,
) -> CommandResult<()> {
    let cancel = {
        let mut slot = jobs.image_text.lock().map_err(|_| {
            greatnote_core::tr!(
                "Stato della lettura non disponibile",
                "Reading state unavailable"
            )
        })?;
        if slot.is_some() {
            return Err(greatnote_core::tr!(
                "Lettura delle immagini già in corso",
                "Image reading already in progress"
            ));
        }
        let flag = Arc::new(AtomicBool::new(false));
        *slot = Some(Arc::clone(&flag));
        flag
    };
    thread::Builder::new()
        .name("image-text".to_owned())
        .spawn(move || {
            let database = app.state::<Database>();
            let mut finished = ImageTextFinished {
                read: 0,
                failed: 0,
                skipped: 0,
                error: None,
                cancelled: false,
            };
            let outcome = (|| -> CommandResult<()> {
                let settings = database.ai_settings().map_err(message)?;
                let pending = database
                    .images_without_text(include_failed, 5_000)
                    .map_err(message)?;
                let total = pending.len() as u64;
                for (index, attachment_id) in pending.iter().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        finished.cancelled = true;
                        break;
                    }
                    let _ = app.emit(
                        IMAGE_TEXT_PROGRESS_EVENT,
                        IndexProgress {
                            done: index as u64,
                            total,
                        },
                    );
                    match read_text_of(&app, &database, &settings, attachment_id, &cancel) {
                        Ok((Err(AiError::Cancelled), _)) => {
                            finished.cancelled = true;
                            break;
                        }
                        Ok((outcome, engine)) => {
                            let error = outcome.as_ref().err().map(ToString::to_string);
                            if error.is_some() {
                                finished.failed += 1;
                            } else {
                                finished.read += 1;
                            }
                            database
                                .store_image_text(
                                    attachment_id,
                                    outcome
                                        .as_deref()
                                        .map_err(|_| error.as_deref().unwrap_or_default()),
                                    &engine,
                                )
                                .map_err(message)?;
                        }
                        // Note escluse, immagini troppo grandi, file mancanti.
                        Err(_) => finished.skipped += 1,
                    }
                }
                Ok(())
            })();
            if let Err(error) = outcome {
                finished.error = Some(error);
            }
            if let Ok(mut slot) = app.state::<AiJobs>().image_text.lock() {
                *slot = None;
            }
            let _ = app.emit(IMAGE_TEXT_FINISHED_EVENT, finished);
        })
        .map_err(message)?;
    Ok(())
}

/// Il testo di un allegato è cambiato senza che l'interfaccia lo chiedesse
/// (testo dei PDF letto in background): porta l'id della nota.
pub const ATTACHMENT_TEXT_EVENT: &str = "attachment-text-updated";

static PDF_WORKER_RUNNING: AtomicBool = AtomicBool::new(false);
static PDF_WORKER_AGAIN: AtomicBool = AtomicBool::new(false);

/// Legge in background il testo dei PDF mai letti (appena allegati,
/// importati, arrivati con la sincronizzazione o presenti prima di questa
/// funzione). Solo il testo del PDF, sul dispositivo e senza AI: le pagine
/// scansionate restano da leggere con l'OCR. Se è già in corso, fa un altro
/// giro alla fine.
pub fn spawn_pdf_text_worker(app: &AppHandle) {
    PDF_WORKER_AGAIN.store(true, Ordering::SeqCst);
    if PDF_WORKER_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    let spawned = thread::Builder::new()
        .name("pdf-text-worker".to_owned())
        .spawn(move || {
            while PDF_WORKER_AGAIN.swap(false, Ordering::SeqCst) {
                if let Err(error) = read_pending_pdfs(&app) {
                    tracing::warn!("testo dei PDF non letto: {error}");
                }
            }
            PDF_WORKER_RUNNING.store(false, Ordering::SeqCst);
        });
    if spawned.is_err() {
        PDF_WORKER_RUNNING.store(false, Ordering::SeqCst);
    }
}

fn read_pending_pdfs(app: &AppHandle) -> CommandResult<()> {
    let database = app.state::<Database>();
    let directory = data_directory(&database)?;
    database.reset_empty_pdf_readings().map_err(message)?;
    let pending = database.pdfs_without_text(1_000).map_err(message)?;
    let mut read = 0;
    for attachment_id in pending {
        // File non ancora arrivato o alterato: si riprova a un altro giro.
        let Ok(pdf) = database.attachment_for_text(&attachment_id, &directory) else {
            continue;
        };
        let outcome = pdf_text::read(&pdf.bytes, false).and_then(|content| {
            // Senza pagine non c'è nulla da leggere: non va segnato come letto
            // (sarebbe rimesso in coda da `reset_empty_pdf_readings`).
            if content.pages.is_empty() {
                return Err(pdf_text::PdfError::Unreadable(greatnote_core::tr!(
                    "nessuna pagina",
                    "no pages"
                )));
            }
            let complete = content.pages_without_text() == 0;
            Ok((content.text_with(&|_| None), complete))
        });
        let stored = match &outcome {
            Ok((text, complete)) => {
                database.store_pdf_text_layer(&attachment_id, Ok((text, *complete)))
            }
            Err(error) => database.store_pdf_text_layer(&attachment_id, Err(&error.to_string())),
        };
        match stored {
            Ok(Some(attachment)) => {
                read += 1;
                let _ = app.emit(ATTACHMENT_TEXT_EVENT, attachment.note_id);
            }
            Ok(None) => {}
            Err(error) => tracing::warn!("testo di un PDF non salvato: {error}"),
        }
    }
    if read > 0 {
        tracing::info!(read, "testo dei PDF letto");
    }
    Ok(())
}

#[tauri::command]
pub fn cancel_image_text_all(jobs: State<'_, AiJobs>) {
    if let Ok(slot) = jobs.image_text.lock()
        && let Some(flag) = slot.as_ref()
    {
        flag.store(true, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// Cronologia

#[tauri::command]
pub async fn list_ai_history(
    app: AppHandle,
    query: Option<String>,
    limit: u32,
    offset: u32,
) -> CommandResult<Vec<HistoryEntry>> {
    blocking(app, move |app| {
        app.state::<Database>()
            .ai_history_list(query.as_deref(), limit, offset)
            .map_err(message)
    })
    .await
}

#[tauri::command]
pub async fn get_ai_conversation(
    app: AppHandle,
    conversation_id: String,
) -> CommandResult<Vec<HistoryEntry>> {
    blocking(app, move |app| {
        app.state::<Database>()
            .ai_history_conversation(&conversation_id)
            .map_err(message)
    })
    .await
}

#[tauri::command]
pub async fn delete_ai_history_entry(app: AppHandle, id: String) -> CommandResult<bool> {
    blocking(app, move |app| {
        app.state::<Database>()
            .ai_history_delete(&id)
            .map_err(message)
    })
    .await
}

#[tauri::command]
pub async fn clear_ai_history(app: AppHandle) -> CommandResult<u64> {
    blocking(app, |app| {
        app.state::<Database>().ai_history_clear().map_err(message)
    })
    .await
}

/// Indicizzazione automatica: solo se attivata dall'utente, con AI attiva e
/// modello di embedding scelto. Controlla periodicamente le note modificate.
pub fn spawn_auto_indexer(app: &AppHandle) {
    let app = app.clone();
    let spawned = thread::Builder::new()
        .name("ai-auto-index".to_owned())
        .spawn(move || {
            loop {
                thread::sleep(AUTO_INDEX_INTERVAL);
                let database = app.state::<Database>();
                let Ok(settings) = database.ai_settings() else {
                    continue;
                };
                if !settings.auto_index
                    || settings.ensure_usable().is_err()
                    || settings.embedding_model.is_empty()
                {
                    continue;
                }
                let pending = database
                    .ai_index_status(&settings)
                    .map(|status| status.pending_notes)
                    .unwrap_or(0);
                if pending > 0
                    && let Some(IndexFinished {
                        error: Some(error), ..
                    }) = run_indexing(&app)
                {
                    tracing::warn!("indicizzazione automatica non riuscita: {error}");
                }
            }
        });
    if let Err(error) = spawned {
        tracing::error!("indicizzazione automatica non avviata: {error}");
    }
}

#[cfg(test)]
mod tests {
    /// Prova reale del portachiavi di sistema (Secret Service: GNOME Keyring
    /// o KWallet) con un valore fittizio e un servizio di prova, poi rimosso:
    /// `cargo test -p greatnote-desktop keyring -- --ignored`
    #[test]
    #[ignore = "richiede il portachiavi della sessione desktop"]
    fn system_keyring_round_trip() {
        let entry = keyring::Entry::new("greatnote-test", "prova-portachiavi").expect("entry");
        entry.set_password("valore-fittizio-123").expect("set");
        assert_eq!(entry.get_password().expect("get"), "valore-fittizio-123");
        entry.delete_credential().expect("delete");
        assert!(matches!(entry.get_password(), Err(keyring::Error::NoEntry)));
    }
}

// ---------------------------------------------------------------------------
// Trascrizione delle riunioni (ADR 0035)

/// Avanzamento della trascrizione: tratti fatti su quelli da fare e
/// l'ultimo tratto con testo.
#[derive(Debug, Clone, Serialize)]
pub struct TranscriptionProgress {
    pub done: usize,
    pub total: usize,
    /// `parts`: tratti fatti su quelli da fare; `percent`: percentuale
    /// (Whisper).
    pub unit: &'static str,
    pub segment: Option<greatnote_core::meeting::TranscriptSegment>,
}

/// Modello Whisper scelto per l'audio, se lo è (ADR 0036).
fn whisper_model(
    settings: &AiSettings,
) -> CommandResult<Option<greatnote_core::ai::builtin::catalog::CatalogModel>> {
    if settings.audio_model.is_empty() {
        return Ok(None);
    }
    let runtime = builtin_ai_commands::runtime()?;
    Ok(runtime
        .store()
        .find_with_role(
            &settings.audio_model,
            greatnote_core::ai::builtin::catalog::ModelRole::Audio,
        )
        .filter(|model| model.engine == greatnote_core::ai::builtin::catalog::ModelEngine::Whisper))
}

/// Trascrizione con Whisper sul dispositivo: nessun dato esce, quindi basta
/// che l'AI sia attiva.
fn transcribe_with_whisper(
    app: &AppHandle,
    database: &Database,
    directory: &std::path::Path,
    id: &str,
    model: &greatnote_core::ai::builtin::catalog::CatalogModel,
    cancel: &AtomicBool,
    on_progress: &Channel<TranscriptionProgress>,
) -> CommandResult<Vec<greatnote_core::meeting::TranscriptSegment>> {
    let runtime = builtin_ai_commands::runtime()?;
    let store = runtime.store();
    if !store.is_installed(model) {
        return Err(message(AiError::NotConfigured(greatnote_core::tr_str!(
            "scarica il modello Whisper scelto per l'audio nelle impostazioni AI",
            "download the Whisper model chosen for audio in AI settings"
        ))));
    }
    let vad = model.vad.as_ref().ok_or_else(|| {
        message(AiError::NotConfigured(greatnote_core::tr_str!(
            "modello Whisper senza VAD",
            "Whisper model without VAD"
        )))
    })?;
    let executable = builtin_ai_commands::locate_whisper(app).ok_or_else(|| {
        greatnote_core::tr!(
            "Whisper non è incluso in questa installazione di Greatnote (manca whisper-cli)",
            "Whisper is not included in this Greatnote installation (whisper-cli is missing)"
        )
    })?;
    let threads = greatnote_core::ai::whisper::threads_for(
        thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get),
    );
    let started = std::time::Instant::now();
    let result = greatnote_core::meeting::transcribe_with_whisper(
        database,
        directory,
        id,
        &executable,
        &store.path(&model.model),
        &store.path(vad),
        threads,
        cancel,
        &mut |percent| {
            let _ = on_progress.send(TranscriptionProgress {
                done: usize::from(percent),
                total: 100,
                unit: "percent",
                segment: None,
            });
        },
    );
    match &result {
        Ok(segments) => tracing::info!(
            segments = segments.len(),
            seconds = started.elapsed().as_secs(),
            model = %model.id,
            "registrazione trascritta con Whisper"
        ),
        Err(error) => tracing::warn!("trascrizione con Whisper non riuscita: {error}"),
    }
    result.map_err(message)
}

/// Modello per l'audio secondo il provider: quello scelto per l'audio; con
/// i server compatibili OpenAI, se manca, quello della chat.
fn audio_model(settings: &AiSettings) -> CommandResult<String> {
    match settings.provider {
        ProviderKind::ClaudeCode => Err(message(AiError::NotConfigured(greatnote_core::tr_str!(
            "Claude Code non trascrive l'audio: usa il motore integrato o un server compatibile OpenAI",
            "Claude Code does not transcribe audio: use the built-in engine or an OpenAI-compatible server"
        )))),
        ProviderKind::Builtin if settings.audio_model.is_empty() => {
            Err(message(AiError::NotConfigured(greatnote_core::tr_str!(
                "scegli e scarica un modello per l'audio nelle impostazioni AI",
                "choose and download a model for audio in AI settings"
            ))))
        }
        _ if !settings.audio_model.is_empty() => Ok(settings.audio_model.clone()),
        _ => settings
            .ensure_chat_model()
            .map(str::to_owned)
            .map_err(message),
    }
}

/// Trascrive una registrazione con il provider AI configurato. L'audio non
/// esce dal dispositivo con il motore integrato o un server locale; per un
/// server remoto serve il consenso delle impostazioni AI, e una nota di un
/// taccuino escluso non viene mai trascritta.
#[tauri::command]
pub async fn transcribe_recording(
    app: AppHandle,
    request_id: String,
    id: String,
    on_progress: Channel<TranscriptionProgress>,
) -> CommandResult<Vec<greatnote_core::meeting::TranscriptSegment>> {
    blocking(app, move |app| {
        let jobs = app.state::<AiJobs>();
        let guard = jobs.begin(&request_id)?;
        let database = app.state::<Database>();
        let settings = database.ai_settings().map_err(message)?;
        let directory = data_directory(&database)?;
        // Una registrazione appena fermata si conclude qui: da ora l'audio non
        // cambia e si sincronizza, anche se la trascrizione non riesce.
        let recording =
            greatnote_core::meeting::finish(&database, &directory, &id).map_err(message)?;
        if let Some(note_id) = &recording.note_id
            && let Ok(note) = database.get_note(note_id)
            && settings.is_excluded(note.notebook_id.as_deref())
        {
            return Err(message(AiError::ExcludedNote));
        }
        if let Some(whisper) = whisper_model(&settings)? {
            if !settings.enabled {
                return Err(message(AiError::Disabled));
            }
            return transcribe_with_whisper(
                app,
                &database,
                &directory,
                &id,
                &whisper,
                &guard.cancel,
                &on_progress,
            );
        }
        let endpoint = settings.ensure_usable().map_err(message)?;
        let model = audio_model(&settings)?;
        let provider = provider_for(&settings, endpoint)?;
        let english = language(app) == Language::En;
        let started = std::time::Instant::now();
        let result = greatnote_core::meeting::transcribe(
            &database,
            &directory,
            &id,
            provider.as_ref(),
            &model,
            english,
            &guard.cancel,
            &mut |done, total, segment| {
                let _ = on_progress.send(TranscriptionProgress {
                    done,
                    total,
                    unit: "parts",
                    segment: segment.cloned(),
                });
            },
        );
        match &result {
            Ok(segments) => tracing::info!(
                segments = segments.len(),
                seconds = started.elapsed().as_secs(),
                "registrazione trascritta"
            ),
            Err(error) => tracing::warn!("trascrizione non riuscita: {error}"),
        }
        result.map_err(message)
    })
    .await
}
