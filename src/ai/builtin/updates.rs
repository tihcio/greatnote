//! Aggiornamenti dei modelli scaricati (ADR 0039).
//!
//! Ogni file di modello è fissato a una revisione di Hugging Face e al suo
//! SHA-256, quindi non cambia mai da solo. Qui si controlla se il repository
//! di origine ha una revisione più recente in cui lo stesso file ha un
//! contenuto diverso: in quel caso l'aggiornamento viene proposto
//! all'utente, che decide se scaricarlo.
//!
//! - A Hugging Face arrivano solo i nomi dei repository dei modelli
//!   installati, mai dati delle note.
//! - Un file rinominato o tolto nella nuova revisione non ha un successore
//!   sicuro: il modello resta alla versione installata.
//! - La versione installata resta in uso finché la nuova non è scaricata e
//!   verificata; solo dopo i vecchi file vengono eliminati.

use std::collections::{BTreeMap, HashSet};

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use super::{
    catalog::{CatalogModel, ModelFile, ModelRole, ModelSource},
    hub::{HubClient, RepoSnapshot, file_url, local_file_name, parse_file_url},
};
use crate::storage::{Database, StorageError};

/// Chiave della tabella `settings` (preferenze di questo dispositivo).
pub const MODEL_UPDATE_SETTINGS_KEY: &str = "ai.model_updates";
/// Versioni rifiutate ricordate, le più recenti.
const MAX_DISMISSED: usize = 50;

/// Nuova versione disponibile per un modello installato.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelUpdate {
    pub model_id: String,
    pub name: String,
    pub role: ModelRole,
    pub repo: String,
    /// Revisione della nuova versione.
    pub revision: String,
    /// Byte da scaricare (solo i file cambiati).
    pub download_bytes: u64,
    /// Del catalogo curato: la nuova versione non è ancora stata provata con
    /// il motore distribuito con l'app.
    pub curated: bool,
    /// Modello come sarà dopo l'aggiornamento.
    #[serde(skip)]
    pub updated: CatalogModel,
    /// Coppie (file attuale, nuovo file).
    #[serde(skip)]
    pub replaced: Vec<(ModelFile, ModelFile)>,
}

impl ModelUpdate {
    /// Identifica la versione proposta, per ricordare un rifiuto.
    pub fn key(&self) -> String {
        format!("{}@{}", self.model_id, self.revision)
    }
}

/// Aggiornamento di `model`, dati gli stati attuali dei repository
/// (`latest` restituisce `None` se un repository non è stato letto).
pub fn plan_update(
    model: &CatalogModel,
    latest: &dyn Fn(&str) -> Option<RepoSnapshot>,
) -> Option<ModelUpdate> {
    let mut updated = model.clone();
    let mut replaced = Vec::new();
    let mut new_revision: Option<(String, String)> = None;
    let mut files: Vec<&mut ModelFile> = std::iter::once(&mut updated.model)
        .chain(updated.parts.iter_mut())
        .chain(updated.projector.iter_mut())
        .chain(updated.vad.iter_mut())
        .collect();
    for file in &mut files {
        let (repo, revision, path) = parse_file_url(&file.url)?;
        let snapshot = latest(&repo)?;
        if snapshot.revision == revision {
            continue;
        }
        // Il percorso deve esistere ancora: altrimenti nessun successore.
        let current = snapshot.files.iter().find(|entry| entry.path == path)?;
        if current.sha256 == file.sha256 {
            continue;
        }
        let new = ModelFile {
            file_name: local_file_name(&repo, &snapshot.revision, &path),
            url: file_url(&repo, &snapshot.revision, &path),
            size_bytes: current.size_bytes,
            sha256: current.sha256.clone(),
        };
        if !new.is_valid() {
            return None;
        }
        replaced.push(((**file).clone(), new.clone()));
        new_revision.get_or_insert((repo, snapshot.revision.clone()));
        **file = new;
    }
    let (repo, revision) = new_revision?;
    if let ModelSource::HuggingFace {
        repo: source_repo,
        revision: source_revision,
    } = &mut updated.source
        && let Some(snapshot) = latest(source_repo)
    {
        *source_revision = snapshot.revision;
    }
    if !updated.is_valid() {
        return None;
    }
    Some(ModelUpdate {
        model_id: model.id.clone(),
        name: model.name.clone(),
        role: model.role,
        repo,
        revision,
        download_bytes: replaced.iter().map(|(_, new)| new.size_bytes).sum(),
        curated: model.is_curated(),
        updated,
        replaced,
    })
}

/// Aggiornamenti dei modelli indicati. Ogni repository viene letto una sola
/// volta; un repository non raggiungibile viene saltato (e registrato nel
/// log), senza fermare gli altri.
pub fn find_updates(client: &HubClient, models: &[CatalogModel]) -> Vec<ModelUpdate> {
    let mut snapshots: BTreeMap<String, Option<RepoSnapshot>> = BTreeMap::new();
    for model in models {
        for file in model.files() {
            if let Some((repo, _, _)) = parse_file_url(&file.url)
                && !snapshots.contains_key(&repo)
            {
                let snapshot = client
                    .snapshot(&repo)
                    .inspect_err(|error| {
                        tracing::info!("aggiornamenti di {repo} non controllati: {error}");
                    })
                    .ok();
                snapshots.insert(repo, snapshot);
            }
        }
    }
    let latest = |repo: &str| snapshots.get(repo).cloned().flatten();
    let updates = models
        .iter()
        .filter_map(|model| plan_update(model, &latest))
        .collect();
    deduplicate(updates)
}

/// Le versioni dei file del catalogo curato valgono per tutti i modelli che
/// li usano: un aggiornamento contenuto in un altro (stessi file, per
/// esempio la chat dentro la visione con lo stesso modello) non viene
/// proposto due volte.
fn deduplicate(updates: Vec<ModelUpdate>) -> Vec<ModelUpdate> {
    let sets: Vec<HashSet<&str>> = updates
        .iter()
        .map(|update| {
            update
                .replaced
                .iter()
                .map(|(old, _)| old.sha256.as_str())
                .collect()
        })
        .collect();
    let keep: Vec<bool> = updates
        .iter()
        .enumerate()
        .map(|(index, update)| {
            !update.curated
                || !updates.iter().enumerate().any(|(other, candidate)| {
                    other != index
                        && candidate.curated
                        && sets[index].is_subset(&sets[other])
                        && (sets[index] != sets[other] || other < index)
                })
        })
        .collect();
    updates
        .into_iter()
        .zip(keep)
        .filter_map(|(update, keep)| keep.then_some(update))
        .collect()
}

/// Preferenze degli aggiornamenti dei modelli.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelUpdateSettings {
    /// Controlla in background, al più una volta al giorno, con il motore
    /// integrato attivo.
    pub check_automatically: bool,
    /// Ultimo controllo (UTC, RFC 3339).
    pub last_check_at: Option<String>,
    /// Versioni per cui l'utente ha risposto «Non ora» (`id@revisione`):
    /// non vengono più chieste, restano installabili dalle impostazioni.
    pub dismissed: Vec<String>,
}

impl Default for ModelUpdateSettings {
    fn default() -> Self {
        Self {
            check_automatically: true,
            last_check_at: None,
            dismissed: Vec::new(),
        }
    }
}

impl ModelUpdateSettings {
    pub fn dismiss(&mut self, key: String) {
        self.dismissed.retain(|existing| existing != &key);
        self.dismissed.push(key);
        let excess = self.dismissed.len().saturating_sub(MAX_DISMISSED);
        self.dismissed.drain(..excess);
    }

    pub fn is_dismissed(&self, update: &ModelUpdate) -> bool {
        self.dismissed.contains(&update.key())
    }
}

impl Database {
    pub fn model_update_settings(&self) -> Result<ModelUpdateSettings, StorageError> {
        let stored: Option<String> = self
            .connection()?
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [MODEL_UPDATE_SETTINGS_KEY],
                |row| row.get(0),
            )
            .optional()?;
        Ok(stored
            .and_then(|value| serde_json::from_str(&value).ok())
            .unwrap_or_default())
    }

    pub fn set_model_update_settings(
        &self,
        settings: &ModelUpdateSettings,
    ) -> Result<(), StorageError> {
        let value = serde_json::to_string(settings)?;
        self.connection()?.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value,
                 updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            [MODEL_UPDATE_SETTINGS_KEY, value.as_str()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::*;
    use crate::{
        ai::builtin::{
            catalog::{self, hub_model_id},
            hub::TreeFile,
            store::ModelStore,
        },
        backup::private_directory,
    };

    const NEW_REVISION: &str = "1111111111111111111111111111111111111111";

    fn sha(seed: u8) -> String {
        format!("{seed:02x}").repeat(32)
    }

    /// Stato di un repository in cui i file indicati hanno un nuovo
    /// contenuto e gli altri sono rimasti uguali.
    fn snapshot_for(model: &CatalogModel, changed: &[&str], revision: &str) -> RepoSnapshot {
        RepoSnapshot {
            revision: revision.to_owned(),
            files: model
                .files()
                .filter_map(|file| {
                    let (_, _, path) = parse_file_url(&file.url)?;
                    let changed = changed.contains(&path.as_str());
                    Some(TreeFile {
                        sha256: if changed {
                            sha(0xab)
                        } else {
                            file.sha256.clone()
                        },
                        size_bytes: if changed { 4096 } else { file.size_bytes },
                        path,
                    })
                })
                .collect(),
        }
    }

    fn fake_install(store: &ModelStore, file: &ModelFile) {
        private_directory(store.directory()).expect("private");
        File::create(store.path(file))
            .and_then(|handle| handle.set_len(file.size_bytes))
            .expect("sparse file");
    }

    #[test]
    fn urls_are_parsed_only_when_pinned_and_safe() {
        let model = catalog::find("gemma-4-e4b").expect("model");
        let (repo, revision, path) = parse_file_url(&model.model.url).expect("parsed");
        assert_eq!(repo, "ggml-org/gemma-4-E4B-it-GGUF");
        assert_eq!(revision, "a69f018d7678a2b9f5e705f8903d6fb29b9b25dc");
        assert_eq!(path, "gemma-4-E4B-it-Q4_0.gguf");
        for url in [
            "https://huggingface.co/a/b/resolve/main/x.gguf",
            "https://huggingface.co/a/b/blob/a69f018d7678a2b9f5e705f8903d6fb29b9b25dc/x.gguf",
            "https://huggingface.co/a/b/resolve/a69f018d7678a2b9f5e705f8903d6fb29b9b25dc/../x.gguf",
            "https://example.com/a/b/resolve/a69f018d7678a2b9f5e705f8903d6fb29b9b25dc/x.gguf",
        ] {
            assert!(parse_file_url(url).is_none(), "{url}");
        }
        // Tutti i file del catalogo curato sono controllabili.
        for model in catalog::curated() {
            for file in model.files() {
                assert!(parse_file_url(&file.url).is_some(), "{}", file.url);
            }
        }
    }

    #[test]
    fn only_changed_files_with_a_successor_make_an_update() {
        let model = catalog::find("gemma-4-e2b-vision").expect("model");
        let (repo, old_revision, _) = parse_file_url(&model.model.url).expect("url");

        // Stessa revisione, oppure nuova revisione con gli stessi file.
        let same = snapshot_for(model, &[], &old_revision);
        assert!(plan_update(model, &|_| Some(same.clone())).is_none());
        let readme_only = snapshot_for(model, &[], NEW_REVISION);
        assert!(plan_update(model, &|_| Some(readme_only.clone())).is_none());
        // Repository non letto: nessuna proposta.
        assert!(plan_update(model, &|_| None).is_none());

        // Cambia solo il modello: il proiettore resta quello installato.
        let changed = snapshot_for(model, &["gemma-4-E2B-it-Q4_0.gguf"], NEW_REVISION);
        let update =
            plan_update(model, &|name| (name == repo).then(|| changed.clone())).expect("update");
        assert_eq!(update.revision, NEW_REVISION);
        assert_eq!(update.download_bytes, 4096);
        assert!(update.curated);
        assert_eq!(update.replaced.len(), 1);
        let (old, new) = &update.replaced[0];
        assert_eq!(old, &model.model);
        assert_ne!(new.file_name, old.file_name, "mai sopra il file in uso");
        assert!(new.url.contains(NEW_REVISION));
        assert_eq!(update.updated.model, *new);
        assert_eq!(update.updated.projector, model.projector);

        // File tolto nella nuova revisione: nessun successore sicuro.
        let mut renamed = changed.clone();
        renamed.files.retain(|file| !file.path.starts_with("gemma"));
        assert!(plan_update(model, &|_| Some(renamed.clone())).is_none());
    }

    #[test]
    fn curated_updates_replace_the_file_for_every_model_and_survive_reopening() {
        let directory = tempfile::tempdir().expect("directory");
        let store = ModelStore::new(directory.path().join("models"));
        let chat = catalog::find("gemma-4-e2b").expect("chat").clone();
        let vision = catalog::find("gemma-4-e2b-vision").expect("vision").clone();
        fake_install(&store, &chat.model);
        fake_install(&store, vision.projector.as_ref().expect("projector"));

        let snapshot = snapshot_for(&vision, &["gemma-4-E2B-it-Q4_0.gguf"], NEW_REVISION);
        let updates = {
            let latest = |_: &str| Some(snapshot.clone());
            deduplicate(
                [&chat, &vision]
                    .into_iter()
                    .filter_map(|model| plan_update(model, &latest))
                    .collect(),
            )
        };
        assert_eq!(updates.len(), 1, "stesso file: una sola proposta");
        let update = &updates[0];

        // Prima del download l'aggiornamento non si applica.
        assert!(
            store
                .apply_update(&update.updated, &update.replaced)
                .is_err()
        );
        let new = update.replaced[0].1.clone();
        fake_install(&store, &new);
        let obsolete = store
            .apply_update(&update.updated, &update.replaced)
            .expect("apply");
        assert_eq!(obsolete, vec![chat.model.clone()]);
        store.remove_files(&obsolete).expect("remove");

        let reopened = ModelStore::new(directory.path().join("models"));
        for id in ["gemma-4-e2b", "gemma-4-e2b-vision", "gemma-4-e2b-audio"] {
            let model = reopened.find(id).expect("model");
            assert_eq!(model.model, new, "{id}");
            assert!(reopened.is_installed(&model) || id != "gemma-4-e2b");
        }
        assert!(!reopened.path(&chat.model).exists());

        // Un secondo aggiornamento sostituisce il primo, legato sempre al
        // file del catalogo.
        let second_revision = "2222222222222222222222222222222222222222";
        let current = reopened.find("gemma-4-e2b").expect("chat");
        let mut snapshot = snapshot_for(&current, &[], second_revision);
        snapshot.files[0].sha256 = sha(0xcd);
        let second = plan_update(&current, &|_| Some(snapshot.clone())).expect("second");
        fake_install(&reopened, &second.replaced[0].1);
        let obsolete = reopened
            .apply_update(&second.updated, &second.replaced)
            .expect("apply second");
        assert_eq!(obsolete, vec![new]);
        let overrides = reopened.curated_overrides();
        assert_eq!(overrides.len(), 1);
        assert_eq!(overrides[0].original_sha256, chat.model.sha256);
        assert_eq!(overrides[0].file.sha256, sha(0xcd));

        // Eliminando la visione resta la versione usata dalla chat
        // installata; eliminando anche la chat si torna al catalogo.
        let installed = reopened.installed();
        let vision = reopened.find("gemma-4-e2b-vision").expect("vision");
        reopened
            .forget_overrides(&vision, &installed)
            .expect("forget");
        assert_eq!(reopened.curated_overrides().len(), 1);
        let chat_now = reopened.find("gemma-4-e2b").expect("chat");
        reopened.forget_overrides(&chat_now, &[]).expect("forget");
        assert!(reopened.curated_overrides().is_empty());
        assert_eq!(
            reopened.find("gemma-4-e2b").expect("chat").model,
            chat.model
        );
    }

    #[test]
    fn overrides_of_files_no_longer_in_the_catalog_are_pruned() {
        let directory = tempfile::tempdir().expect("directory");
        let store = ModelStore::new(directory.path().to_path_buf());
        let chat = catalog::find("gemma-4-e4b").expect("chat");
        let snapshot = snapshot_for(chat, &["gemma-4-E4B-it-Q4_0.gguf"], NEW_REVISION);
        let update = plan_update(chat, &|_| Some(snapshot.clone())).expect("update");
        let new = update.replaced[0].1.clone();
        fake_install(&store, &new);
        store
            .apply_update(&update.updated, &update.replaced)
            .expect("apply");
        assert!(store.prune_overrides().expect("prune").is_empty());

        // Una voce che sostituisce un file non più nel catalogo (l'app è
        // stata aggiornata) viene tolta e il suo file eliminato.
        let path = directory.path().join("curated-updates.json");
        let text = std::fs::read_to_string(&path).expect("read");
        std::fs::write(&path, text.replace(&chat.model.sha256, &sha(0x01))).expect("write");
        assert!(store.curated_overrides().is_empty());
        assert_eq!(store.find("gemma-4-e4b").expect("chat").model, chat.model);
        let obsolete = store.prune_overrides().expect("prune");
        assert_eq!(obsolete, vec![new]);
    }

    #[test]
    fn hub_models_are_registered_at_the_new_revision() {
        let directory = tempfile::tempdir().expect("directory");
        let store = ModelStore::new(directory.path().to_path_buf());
        let repo = "autore/repo-GGUF";
        let revision = "6938c58e698502037401a5f19f6905f2fb2f7dee";
        let path = "repo-Q4_K_M.gguf";
        let model = CatalogModel {
            id: hub_model_id(ModelRole::Chat, repo, "repo-Q4_K_M"),
            role: ModelRole::Chat,
            name: "repo · Q4_K_M".to_owned(),
            license: "apache-2.0".to_owned(),
            memory_gb: 1.0,
            recommended: false,
            model: ModelFile {
                file_name: local_file_name(repo, revision, path),
                url: file_url(repo, revision, path),
                size_bytes: 2048,
                sha256: sha(0x10),
            },
            parts: Vec::new(),
            projector: None,
            source: ModelSource::HuggingFace {
                repo: repo.to_owned(),
                revision: revision.to_owned(),
            },
            engine: Default::default(),
            vad: None,
        };
        store.register(&model).expect("register");
        fake_install(&store, &model.model);

        let snapshot = snapshot_for(&model, &[path], NEW_REVISION);
        let update = plan_update(&model, &|_| Some(snapshot.clone())).expect("update");
        assert!(!update.curated);
        assert_eq!(
            update.updated.source,
            ModelSource::HuggingFace {
                repo: repo.to_owned(),
                revision: NEW_REVISION.to_owned()
            }
        );
        fake_install(&store, &update.replaced[0].1);
        let obsolete = store
            .apply_update(&update.updated, &update.replaced)
            .expect("apply");
        assert_eq!(obsolete, vec![model.model.clone()]);
        let registered = store.find(&model.id).expect("registered");
        assert_eq!(registered, update.updated);
        assert!(store.is_installed(&registered));
    }

    /// Controllo reale su Hugging Face: `cargo test -- --ignored live_hub`.
    #[test]
    #[ignore = "richiede la rete"]
    fn live_hub_check_of_the_curated_catalog() {
        let models: Vec<CatalogModel> = catalog::curated().to_vec();
        for update in find_updates(&HubClient::new(), &models) {
            println!(
                "{} → {} ({} byte, {} file)",
                update.model_id,
                update.revision,
                update.download_bytes,
                update.replaced.len()
            );
            assert!(update.updated.is_valid());
        }
    }

    #[test]
    fn settings_default_to_automatic_checks_and_remember_dismissals() {
        let directory = tempfile::tempdir().expect("directory");
        let path = directory.path().join("gna.sqlite3");
        let database = Database::open(&path).expect("database");
        let mut settings = database.model_update_settings().expect("settings");
        assert!(settings.check_automatically);
        for index in 0..(MAX_DISMISSED + 5) {
            settings.dismiss(format!("modello@{index}"));
        }
        settings.dismiss("modello@3".to_owned());
        assert_eq!(settings.dismissed.len(), MAX_DISMISSED);
        assert_eq!(
            settings.dismissed.last().map(String::as_str),
            Some("modello@3")
        );
        settings.check_automatically = false;
        database.set_model_update_settings(&settings).expect("save");
        drop(database);
        let reopened = Database::open(&path).expect("reopen");
        assert_eq!(
            reopened.model_update_settings().expect("settings"),
            settings
        );
    }
}
