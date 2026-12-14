//! Novità delle versioni, lette dal `CHANGELOG.md` incluso nell'app: dopo
//! un aggiornamento l'interfaccia mostra le note delle versioni nuove, e il
//! menu Aiuto le mostra tutte (ADR 0042).

use rusqlite::OptionalExtension;
use serde::Serialize;

use crate::storage::{Database, StorageError};

/// Lo stesso file da cui la CI prende le note delle release.
const CHANGELOG: &str = include_str!("../CHANGELOG.md");
/// Chiave della tabella `settings`: ultima versione di cui l'utente ha visto
/// le novità.
const SEEN_KEY: &str = "release_notes_seen";
/// Versioni mostrate al massimo dopo un aggiornamento che ne salta molte.
const MAX_UNSEEN: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Release {
    pub version: String,
    /// `AAAA-MM-GG`, o vuoto se manca nel changelog.
    pub date: String,
    /// Note della versione in Markdown.
    pub notes: String,
}

/// Versioni del changelog, dalla più recente; esclude «Non rilasciato».
pub fn releases() -> Vec<Release> {
    parse(CHANGELOG)
}

fn parse(changelog: &str) -> Vec<Release> {
    let mut releases: Vec<Release> = Vec::new();
    let mut current: Option<(Release, Vec<&str>)> = None;
    let mut finish = |entry: Option<(Release, Vec<&str>)>| {
        if let Some((mut release, lines)) = entry {
            release.notes = lines.join("\n").trim().to_owned();
            if !release.notes.is_empty() {
                releases.push(release);
            }
        }
    };
    for line in changelog.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            finish(current.take());
            let mut words = heading.split_whitespace();
            let version = words.next().unwrap_or_default();
            if parse_version(version).is_some() {
                let date = words
                    .find(|word| word.len() == 10 && word.as_bytes()[4] == b'-')
                    .unwrap_or_default();
                current = Some((
                    Release {
                        version: version.to_owned(),
                        date: date.to_owned(),
                        notes: String::new(),
                    },
                    Vec::new(),
                ));
            }
        } else if let Some((_, lines)) = current.as_mut() {
            lines.push(line);
        }
    }
    finish(current);
    releases
}

fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split('.').map(|part| part.parse::<u64>().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

/// Novità da mostrare all'avvio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WhatsNew {
    pub current_version: String,
    /// Versioni installate dopo l'ultima vista, dalla più recente; vuoto se
    /// non c'è nulla da mostrare.
    pub releases: Vec<Release>,
}

impl Database {
    /// Versioni nuove rispetto all'ultima di cui l'utente ha visto le
    /// novità. Alla prima installazione non c'è nulla di nuovo; chi aveva
    /// già delle note viene da una versione che non registrava il dato, e
    /// vede le novità di quella attuale.
    pub fn whats_new(&self, current_version: &str) -> Result<WhatsNew, StorageError> {
        let connection = self.connection()?;
        let seen: Option<String> = connection
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [SEEN_KEY],
                |row| row.get(0),
            )
            .optional()?;
        let existing_library =
            || -> Result<bool, StorageError> {
                Ok(connection
                    .query_row("SELECT EXISTS (SELECT 1 FROM notes)", [], |row| row.get(0))?)
            };
        let current = parse_version(current_version);
        let seen = match seen.as_deref().map(parse_version) {
            Some(Some(seen)) => Some(seen),
            // Valore illeggibile: meglio mostrare la versione attuale.
            Some(None) => None,
            None if existing_library()? => None,
            None => current,
        };
        let releases = releases()
            .into_iter()
            .filter(|release| {
                let version = parse_version(&release.version);
                version <= current && seen.is_none_or(|seen| version > Some(seen))
            })
            .take(if seen.is_some() { MAX_UNSEEN } else { 1 })
            .collect();
        Ok(WhatsNew {
            current_version: current_version.to_owned(),
            releases,
        })
    }

    pub fn mark_whats_new_seen(&self, version: &str) -> Result<(), StorageError> {
        self.connection()?.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value,
                 updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            [SEEN_KEY, version],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_bundled_changelog_has_the_current_version_first() {
        let releases = releases();
        assert_eq!(releases[0].version, env!("CARGO_PKG_VERSION"));
        assert_eq!(releases[0].date.len(), 10);
        assert!(releases.iter().all(|release| !release.notes.is_empty()));
        assert!(releases.iter().any(|release| release.version == "0.1.0"));
        // La sezione delle modifiche non ancora rilasciate non compare.
        assert!(
            releases
                .iter()
                .all(|release| { !release.notes.lines().any(|line| line.starts_with("## ")) })
        );
    }

    #[test]
    fn sections_are_parsed_with_dates_and_without_unreleased_changes() {
        let releases = parse(
            "# Changelog\n\n## Non rilasciato\n\n- in lavorazione\n\n## 1.10.0 — 2027-01-02\n\n### Aggiunto\n\n- uno\n\n## 1.9.0 — 2026-12-30 (non pubblicata)\n\n- due\n\n## 1.8.0\n\n",
        );
        assert_eq!(
            releases,
            vec![
                Release {
                    version: "1.10.0".to_owned(),
                    date: "2027-01-02".to_owned(),
                    notes: "### Aggiunto\n\n- uno".to_owned(),
                },
                Release {
                    version: "1.9.0".to_owned(),
                    date: "2026-12-30".to_owned(),
                    notes: "- due".to_owned(),
                },
            ]
        );
        assert!(parse_version("1.10.0") > parse_version("1.9.0"));
        assert_eq!(parse_version("1.2"), None);
    }

    fn versions(news: &WhatsNew) -> Vec<&str> {
        news.releases
            .iter()
            .map(|release| release.version.as_str())
            .collect()
    }

    #[test]
    fn news_follow_the_last_seen_version_and_persist() {
        let directory = tempfile::tempdir().expect("directory");
        let path = directory.path().join("gna.sqlite3");
        let database = Database::open(&path).expect("database");
        // Prima installazione: niente da mostrare.
        assert!(
            database
                .whats_new("0.2.27")
                .expect("news")
                .releases
                .is_empty()
        );

        database.mark_whats_new_seen("0.2.24").expect("seen");
        drop(database);
        let database = Database::open(&path).expect("reopen");
        assert_eq!(
            versions(&database.whats_new("0.2.27").expect("news")),
            ["0.2.27", "0.2.26", "0.2.25"]
        );
        database.mark_whats_new_seen("0.2.27").expect("seen");
        assert!(
            database
                .whats_new("0.2.27")
                .expect("news")
                .releases
                .is_empty()
        );
        // Tornando a una versione precedente non c'è nulla di nuovo.
        assert!(
            database
                .whats_new("0.2.26")
                .expect("news")
                .releases
                .is_empty()
        );
        // Dopo un lungo periodo senza aggiornare, al massimo dieci versioni.
        database.mark_whats_new_seen("0.0.1").expect("seen");
        assert_eq!(
            database.whats_new("0.2.27").expect("news").releases.len(),
            MAX_UNSEEN
        );
    }

    #[test]
    fn existing_libraries_see_the_current_version_once() {
        let database = Database::in_memory().expect("database");
        database
            .create_note("Nota", &json!({"type": "doc", "content": []}))
            .expect("note");
        assert_eq!(
            versions(&database.whats_new("0.2.26").expect("news")),
            ["0.2.26"]
        );
        database.mark_whats_new_seen("garbage").expect("seen");
        assert_eq!(
            versions(&database.whats_new("0.2.26").expect("news")),
            ["0.2.26"]
        );
    }
}
