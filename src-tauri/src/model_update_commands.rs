//! Aggiornamenti dei modelli del motore AI integrato (ADR 0039).
//!
//! Un controllo in background, al più una volta al giorno e solo con il
//! motore integrato attivo, cerca su Hugging Face nuove versioni dei modelli
//! installati e le invia all'interfaccia con l'evento `ai-model-updates`:
//! l'interfaccia chiede all'utente se installarle. Niente viene scaricato
//! senza conferma. La versione installata resta in uso finché la nuova non è
//! scaricata e verificata.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use greatnote_core::{
    ai::{
        builtin::{
            hub::HubClient,
            updates::{ModelUpdate, find_updates},
        },
        settings::ProviderKind,
    },
    storage::Database,
    time,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::{
    builtin_ai_commands::{ModelDownloads, begin_download_then, runtime},
    data_commands::blocking,
};

type CommandResult<T> = Result<T, String>;

/// Evento con lo stato aggiornato ([`ModelUpdateStatus`]).
pub const UPDATES_EVENT: &str = "ai-model-updates";
/// Primo controllo dopo l'avvio, per non rallentarlo.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(3 * 60);
/// Ogni quanto si valuta se è ora di un nuovo controllo.
const WAKE_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Intervallo minimo tra due controlli automatici.
const CHECK_EVERY_SECONDS: i64 = 24 * 60 * 60;

/// Aggiornamenti trovati dall'ultimo controllo.
#[derive(Default)]
pub struct ModelUpdates {
    found: Mutex<Vec<ModelUpdate>>,
    checking: AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelUpdateInfo {
    #[serde(flatten)]
    pub update: ModelUpdate,
    /// L'utente ha risposto «Non ora» a questa versione.
    pub dismissed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelUpdateStatus {
    pub check_automatically: bool,
    pub last_check_at: Option<String>,
    pub checking: bool,
    pub updates: Vec<ModelUpdateInfo>,
}

fn status(app: &AppHandle) -> CommandResult<ModelUpdateStatus> {
    let settings = app
        .state::<Database>()
        .model_update_settings()
        .map_err(|error| error.to_string())?;
    let state = app.state::<ModelUpdates>();
    let found = state
        .found
        .lock()
        .map(|found| found.clone())
        .unwrap_or_default();
    Ok(ModelUpdateStatus {
        check_automatically: settings.check_automatically,
        last_check_at: settings.last_check_at.clone(),
        checking: state.checking.load(Ordering::Relaxed),
        updates: found
            .into_iter()
            .map(|update| ModelUpdateInfo {
                dismissed: settings.is_dismissed(&update),
                update,
            })
            .collect(),
    })
}

fn emit_status(app: &AppHandle) {
    match status(app) {
        Ok(status) => {
            let _ = app.emit(UPDATES_EVENT, status);
        }
        Err(error) => tracing::warn!("stato degli aggiornamenti dei modelli: {error}"),
    }
}

/// Controlla i modelli installati e conserva gli aggiornamenti trovati. Un
/// controllo già in corso non viene ripetuto.
fn run_check(app: &AppHandle) -> CommandResult<()> {
    let state = app.state::<ModelUpdates>();
    if state.checking.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    emit_status(app);
    let result = check(app);
    state.checking.store(false, Ordering::Release);
    emit_status(app);
    result
}

fn check(app: &AppHandle) -> CommandResult<()> {
    let runtime = runtime()?;
    let store = runtime.store();
    // Versioni sostituite da un aggiornamento dell'app: file da liberare.
    match store.prune_overrides() {
        Ok(obsolete) if !obsolete.is_empty() => {
            runtime.stop_all();
            if let Err(error) = store.remove_files(&obsolete) {
                tracing::warn!("file di modelli superati non eliminati: {error}");
            }
        }
        Ok(_) => {}
        Err(error) => tracing::warn!("aggiornamenti dei modelli non riletti: {error}"),
    }
    let downloads = app.state::<ModelDownloads>();
    let installed: Vec<_> = store
        .installed()
        .into_iter()
        .filter(|model| !downloads.is_active(&model.id))
        .collect();
    let updates = if installed.is_empty() {
        Vec::new()
    } else {
        find_updates(&HubClient::new(), &installed)
    };
    tracing::info!(
        "aggiornamenti dei modelli: {} su {} modelli installati",
        updates.len(),
        installed.len()
    );
    if let Ok(mut found) = app.state::<ModelUpdates>().found.lock() {
        *found = updates;
    }
    let database = app.state::<Database>();
    let mut settings = database
        .model_update_settings()
        .map_err(|error| error.to_string())?;
    settings.last_check_at = Some(time::format_utc(time::now()));
    database
        .set_model_update_settings(&settings)
        .map_err(|error| error.to_string())
}

/// È ora di un controllo automatico: attivo nelle preferenze, AI attiva con
/// il motore integrato e nessun controllo nelle ultime 24 ore.
fn automatic_check_due(app: &AppHandle) -> bool {
    let database = app.state::<Database>();
    let Ok(settings) = database.model_update_settings() else {
        return false;
    };
    let builtin = database
        .ai_settings()
        .is_ok_and(|ai| ai.enabled && ai.provider == ProviderKind::Builtin);
    let recent = settings
        .last_check_at
        .as_deref()
        .and_then(|value| time::parse_utc(value).ok())
        .is_some_and(|last| time::now().as_second() - last.as_second() < CHECK_EVERY_SECONDS);
    settings.check_automatically && builtin && !recent
}

/// Avvia il controllo periodico in background.
pub fn spawn_model_update_checker(app: &AppHandle) {
    let app = app.clone();
    let spawned = thread::Builder::new()
        .name("ai-model-updates".to_owned())
        .spawn(move || {
            thread::sleep(FIRST_CHECK_DELAY);
            loop {
                if automatic_check_due(&app)
                    && let Err(error) = run_check(&app)
                {
                    tracing::info!("controllo degli aggiornamenti dei modelli: {error}");
                }
                thread::sleep(WAKE_INTERVAL);
            }
        });
    if let Err(error) = spawned {
        tracing::error!("controllo degli aggiornamenti dei modelli non avviato: {error}");
    }
}

#[tauri::command]
pub async fn get_model_updates(app: AppHandle) -> CommandResult<ModelUpdateStatus> {
    blocking(app, status).await
}

/// Controllo richiesto dall'utente, anche con quello automatico spento.
#[tauri::command]
pub async fn check_model_updates(app: AppHandle) -> CommandResult<ModelUpdateStatus> {
    blocking(app, |app| {
        run_check(app)?;
        status(app)
    })
    .await
}

#[tauri::command]
pub async fn set_model_update_check(
    app: AppHandle,
    enabled: bool,
) -> CommandResult<ModelUpdateStatus> {
    blocking(app, move |app| {
        let database = app.state::<Database>();
        let mut settings = database
            .model_update_settings()
            .map_err(|error| error.to_string())?;
        settings.check_automatically = enabled;
        database
            .set_model_update_settings(&settings)
            .map_err(|error| error.to_string())?;
        status(app)
    })
    .await
}

/// «Non ora»: questa versione non viene più proposta automaticamente, ma
/// resta installabile dalle impostazioni.
#[tauri::command]
pub async fn dismiss_model_update(
    app: AppHandle,
    model_id: String,
) -> CommandResult<ModelUpdateStatus> {
    blocking(app, move |app| {
        let key = app
            .state::<ModelUpdates>()
            .found
            .lock()
            .ok()
            .and_then(|found| {
                found
                    .iter()
                    .find(|update| update.model_id == model_id)
                    .map(ModelUpdate::key)
            });
        if let Some(key) = key {
            let database = app.state::<Database>();
            let mut settings = database
                .model_update_settings()
                .map_err(|error| error.to_string())?;
            settings.dismiss(key);
            database
                .set_model_update_settings(&settings)
                .map_err(|error| error.to_string())?;
        }
        let status = status(app)?;
        let _ = app.emit(UPDATES_EVENT, status.clone());
        Ok(status)
    })
    .await
}

/// Scarica la nuova versione accanto a quella installata; a download
/// verificato la registra, ferma i server che usano i vecchi file e li
/// elimina. Avanzamento ed esito arrivano con gli eventi dei download.
#[tauri::command]
pub async fn install_model_update(app: AppHandle, model_id: String) -> CommandResult<()> {
    blocking(app, move |app| {
        let update = app
            .state::<ModelUpdates>()
            .found
            .lock()
            .ok()
            .and_then(|found| {
                found
                    .iter()
                    .find(|update| update.model_id == model_id)
                    .cloned()
            })
            .ok_or_else(|| {
                greatnote_core::tr!(
                    "Aggiornamento non più disponibile: controlla di nuovo",
                    "Update no longer available: check again"
                )
            })?;
        // Il modello installato deve essere ancora quello controllato.
        let current = runtime()?.store().find(&update.model_id);
        let unchanged = current.as_ref().is_some_and(|model| {
            update
                .replaced
                .iter()
                .all(|(old, _)| model.files().any(|file| file == old))
        });
        if !unchanged {
            return Err(greatnote_core::tr!(
                "Il modello è cambiato dall'ultimo controllo: controlla di nuovo",
                "The model changed since the last check: check again"
            ));
        }
        let model = update.updated.clone();
        let after: crate::builtin_ai_commands::AfterDownload = Box::new(move |app| {
            let runtime = runtime()?;
            let obsolete = runtime
                .store()
                .apply_update(&update.updated, &update.replaced)
                .map_err(|error| error.to_string())?;
            // Su Windows un file aperto da un server non si può eliminare.
            runtime.stop_all();
            if let Err(error) = runtime.store().remove_files(&obsolete) {
                tracing::warn!("file della versione precedente non eliminati: {error}");
            }
            // Le versioni dei file curati valgono per tutti i modelli che li
            // usano: le proposte sugli stessi file sono superate.
            if let Ok(mut found) = app.state::<ModelUpdates>().found.lock() {
                found.retain(|other| {
                    let shares_curated_file = other.curated
                        && update.curated
                        && other.replaced.iter().any(|(old, _)| {
                            update
                                .replaced
                                .iter()
                                .any(|(done, _)| done.sha256 == old.sha256)
                        });
                    other.model_id != update.model_id && !shares_curated_file
                });
            }
            tracing::info!(
                "modello {} aggiornato alla revisione {}",
                update.model_id,
                update.revision
            );
            emit_status(app);
            Ok(())
        });
        begin_download_then(app, model, Some(after))
    })
    .await
}
