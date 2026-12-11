//! Elaborazione di testi più lunghi del contesto del modello, per esempio la
//! trascrizione di una riunione (ADR 0041).
//!
//! Il testo viene diviso in parti ai confini dei paragrafi. Le azioni che
//! riscrivono il testo (traduci, correggi…) elaborano ogni parte e le
//! rimettono in ordine; quelle che lo condensano (riassumi, decisioni e
//! azioni…) estraggono un risultato da ogni parte e poi li uniscono. Se il
//! modello rifiuta o tronca una richiesta, si riprova con parti più piccole:
//! nessuna parte viene mai scartata in silenzio.

use std::sync::atomic::AtomicBool;

use super::{
    AiError,
    chunking::split_text,
    prompt::{self, Language, SuggestedTask, TransformAction, parse_tasks},
    provider::{AiProvider, ChatMessage},
    settings::{AiSettings, ProviderKind},
};
use crate::{content::strip_markdown_fence, ocr::is_context_overflow};

/// Testo massimo accettato in tutto: circa otto ore di parlato.
pub const MAX_TOTAL_CHARS: usize = 400_000;
/// Oltre questa misura le parti non crescono: i modelli locali seguono
/// peggio le istruzioni, e la risposta può essere lunga quanto il testo.
const MAX_PART_CHARS: usize = 16_000;
/// Sotto questa misura non si divide ancora: l'errore non dipende dal testo.
const MIN_PART_CHARS: usize = 1_000;
const MAX_MERGE_ROUNDS: usize = 4;
const MAX_LONG_TEXT_TASKS: usize = 60;

/// Caratteri per richiesta. Dipende dal «testo massimo per richiesta» delle
/// impostazioni, da cui il motore integrato ricava il contesto: una parte
/// lascia spazio a una risposta altrettanto lunga.
pub fn part_chars(settings: &AiSettings) -> usize {
    match settings.provider {
        // Contesto molto più ampio e fisso.
        ProviderKind::ClaudeCode => prompt::MAX_TRANSFORM_CHARS,
        _ => (settings.max_context_chars as usize * 3 / 4).min(MAX_PART_CHARS),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Elaborazione della parte `current` di `total`.
    Part,
    /// Unione dei risultati parziali.
    Merge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LongTextEvent<'a> {
    /// Testo del risultato finale, man mano che arriva.
    Delta(&'a str),
    Progress {
        step: Step,
        current: usize,
        total: usize,
    },
    /// Si ricomincia con parti più piccole: il testo già ricevuto non vale.
    Reset,
}

/// Modello e condizioni comuni a tutte le richieste di un'elaborazione.
pub struct Request<'a> {
    pub provider: &'a dyn AiProvider,
    pub model: &'a str,
    pub language: Language,
    pub cancel: &'a AtomicBool,
    pub part_chars: usize,
}

impl Request<'_> {
    fn chat(
        &self,
        messages: &[ChatMessage],
        temperature: f32,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<String, AiError> {
        self.provider
            .chat(self.model, messages, temperature, self.cancel, on_delta)
    }

    /// Esegue `attempt` con parti sempre più piccole finché il modello
    /// riesce a leggerle e a completare le risposte.
    fn shrinking<T>(
        &self,
        text_chars: usize,
        mut attempt: impl FnMut(usize, bool) -> Result<T, AiError>,
    ) -> Result<T, AiError> {
        let mut size = self.part_chars.max(MIN_PART_CHARS);
        let mut retry = false;
        loop {
            match attempt(size, retry) {
                Err(error) if needs_smaller_parts(&error) => {
                    let next = size.min(text_chars) / 2;
                    if next < MIN_PART_CHARS {
                        return Err(error);
                    }
                    tracing::warn!("testo troppo lungo per il modello: parti da {next} caratteri");
                    size = next;
                    retry = true;
                }
                other => return other,
            }
        }
    }

    /// Applica un'azione a un testo di qualunque lunghezza.
    pub fn transform(
        &self,
        action: &TransformAction,
        text: &str,
        on_event: &mut dyn FnMut(LongTextEvent<'_>),
    ) -> Result<String, AiError> {
        let text_chars = checked_length(text)?;
        self.shrinking(text_chars, |size, retry| {
            if retry {
                on_event(LongTextEvent::Reset);
            }
            let parts = split_text(text, size);
            if parts.len() <= 1 {
                let messages = prompt::transform_messages(self.language, action.clone(), text)?;
                return self.chat(&messages, 0.3, &mut |delta| {
                    on_event(LongTextEvent::Delta(delta));
                });
            }
            if action.condenses() {
                self.condense(action, &parts, size, on_event)
            } else {
                self.rewrite(action, &parts, on_event)
            }
        })
        .map(|answer| strip_markdown_fence(&answer).to_owned())
    }

    /// Ogni parte riscritta prende il posto dell'originale, in ordine.
    fn rewrite(
        &self,
        action: &TransformAction,
        parts: &[String],
        on_event: &mut dyn FnMut(LongTextEvent<'_>),
    ) -> Result<String, AiError> {
        let mut output = Vec::with_capacity(parts.len());
        for (index, part) in parts.iter().enumerate() {
            on_event(LongTextEvent::Progress {
                step: Step::Part,
                current: index + 1,
                total: parts.len(),
            });
            if index > 0 {
                on_event(LongTextEvent::Delta("\n\n"));
            }
            let messages =
                prompt::part_messages(self.language, action, part, (index + 1, parts.len()))?;
            let answer = self.chat(&messages, 0.3, &mut |delta| {
                on_event(LongTextEvent::Delta(delta));
            })?;
            let answer = strip_markdown_fence(&answer).trim();
            if answer.is_empty() {
                // Unire le altre farebbe sparire questa parte dalla nota.
                return Err(empty_part(index + 1));
            }
            output.push(answer.to_owned());
        }
        Ok(output.join("\n\n"))
    }

    fn condense(
        &self,
        action: &TransformAction,
        parts: &[String],
        size: usize,
        on_event: &mut dyn FnMut(LongTextEvent<'_>),
    ) -> Result<String, AiError> {
        let mut partials = Vec::with_capacity(parts.len());
        for (index, part) in parts.iter().enumerate() {
            on_event(LongTextEvent::Progress {
                step: Step::Part,
                current: index + 1,
                total: parts.len(),
            });
            let messages =
                prompt::part_messages(self.language, action, part, (index + 1, parts.len()))?;
            let answer = self.chat(&messages, 0.3, &mut |_| {})?;
            let answer = strip_markdown_fence(&answer).trim();
            if answer.is_empty() {
                return Err(empty_part(index + 1));
            }
            partials.push(answer.to_owned());
        }
        // I risultati parziali possono ancora superare una richiesta: si
        // uniscono a gruppi finché ne resta uno.
        for _ in 0..MAX_MERGE_ROUNDS {
            let groups = group_by_size(&partials, size);
            if groups.len() == partials.len() {
                break;
            }
            let last = groups.len() == 1;
            let total = groups.len();
            let mut merged = Vec::with_capacity(total);
            for (index, group) in groups.iter().enumerate() {
                on_event(LongTextEvent::Progress {
                    step: Step::Merge,
                    current: index + 1,
                    total,
                });
                if let [single] = group {
                    merged.push(single.clone());
                    continue;
                }
                let messages = prompt::merge_messages(self.language, action, group)?;
                let answer = self.chat(&messages, 0.3, &mut |delta| {
                    if last {
                        on_event(LongTextEvent::Delta(delta));
                    }
                })?;
                let answer = strip_markdown_fence(&answer).trim();
                merged.push(if answer.is_empty() {
                    group.join("\n\n")
                } else {
                    answer.to_owned()
                });
            }
            partials = merged;
            if last {
                break;
            }
        }
        // Risultati troppo lunghi per essere uniti: meglio tutti, in ordine,
        // che perderne qualcuno.
        Ok(partials.join("\n\n"))
    }

    /// Attività da svolgere in un testo di qualunque lunghezza, senza
    /// doppioni.
    pub fn extract_tasks(
        &self,
        title: &str,
        text: &str,
        today: &str,
    ) -> Result<Vec<SuggestedTask>, AiError> {
        let text_chars = checked_length(text)?;
        self.shrinking(text_chars, |size, _| {
            let mut parts = split_text(text, size);
            if parts.is_empty() {
                // Nota con il solo titolo.
                parts.push(String::new());
            }
            let mut tasks: Vec<SuggestedTask> = Vec::new();
            for part in &parts {
                let messages = prompt::task_messages(self.language, title, part, today)?;
                let ask = || {
                    self.chat(&messages, 0.1, &mut |_| {})
                        .and_then(|answer| parse_tasks(&answer))
                };
                let found = match ask() {
                    // Una risposta malformata su tante parti non deve
                    // annullare tutto il lavoro: si riprova una volta.
                    Err(AiError::InvalidResponse(_)) if parts.len() > 1 => ask()?,
                    other => other?,
                };
                for task in found {
                    let known = tasks
                        .iter()
                        .any(|item| item.title.to_lowercase() == task.title.to_lowercase());
                    if !known && tasks.len() < MAX_LONG_TEXT_TASKS {
                        tasks.push(task);
                    }
                }
            }
            Ok(tasks)
        })
    }
}

fn needs_smaller_parts(error: &AiError) -> bool {
    matches!(error, AiError::TruncatedAnswer) || is_context_overflow(error)
}

fn checked_length(text: &str) -> Result<usize, AiError> {
    let length = text.chars().count();
    if length > MAX_TOTAL_CHARS {
        return Err(AiError::InputTooLarge(MAX_TOTAL_CHARS));
    }
    Ok(length)
}

fn empty_part(number: usize) -> AiError {
    AiError::InvalidResponse(crate::tr!(
        "nessun testo per la parte {number}",
        "no text for part {number}"
    ))
}

/// Gruppi di elementi consecutivi la cui somma sta in `size` caratteri; un
/// elemento più lungo resta da solo.
fn group_by_size(items: &[String], size: usize) -> Vec<&[String]> {
    let mut groups = Vec::new();
    let mut start = 0;
    let mut length = 0;
    for (index, item) in items.iter().enumerate() {
        let chars = item.chars().count();
        if index > start && length + chars > size {
            groups.push(&items[start..index]);
            start = index;
            length = 0;
        }
        length += chars;
    }
    if start < items.len() {
        groups.push(&items[start..]);
    }
    groups
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::ai::provider::Provenance;

    type Reply = dyn Fn(&str, &str) -> Result<String, AiError> + Send + Sync;

    /// Modello finto: riceve istruzioni e testo, registra le richieste.
    struct Fake {
        reply: Box<Reply>,
        requests: Mutex<Vec<String>>,
    }

    impl Fake {
        fn new(
            reply: impl Fn(&str, &str) -> Result<String, AiError> + Send + Sync + 'static,
        ) -> Self {
            Self {
                reply: Box::new(reply),
                requests: Mutex::new(Vec::new()),
            }
        }

        fn count(&self) -> usize {
            self.requests.lock().expect("requests").len()
        }
    }

    impl AiProvider for Fake {
        fn list_models(&self) -> Result<Vec<String>, AiError> {
            Ok(Vec::new())
        }

        fn chat(
            &self,
            _model: &str,
            messages: &[ChatMessage],
            _temperature: f32,
            cancel: &AtomicBool,
            on_delta: &mut dyn FnMut(&str),
        ) -> Result<String, AiError> {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(AiError::Cancelled);
            }
            let user = messages[1].content.clone();
            let text = user
                .split_once("<testo>\n")
                .and_then(|(_, rest)| rest.strip_suffix("\n</testo>"))
                .expect("testo")
                .to_owned();
            self.requests.lock().expect("requests").push(user);
            let answer = (self.reply)(&messages[0].content, &text)?;
            on_delta(&answer);
            Ok(answer)
        }

        fn embed(
            &self,
            _model: &str,
            _inputs: &[String],
            _cancel: &AtomicBool,
        ) -> Result<Vec<Vec<f32>>, AiError> {
            Ok(Vec::new())
        }

        fn provenance(&self, model: &str) -> Provenance {
            Provenance {
                host: "finto".to_owned(),
                model: model.to_owned(),
                local: true,
            }
        }
    }

    fn meeting(paragraphs: usize) -> String {
        (0..paragraphs)
            .map(|index| format!("**[{index}]** {}", "parole della riunione ".repeat(8)))
            .map(|paragraph| paragraph.trim().to_owned())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    fn request<'a>(provider: &'a Fake, cancel: &'a AtomicBool, part_chars: usize) -> Request<'a> {
        Request {
            provider,
            model: "m",
            language: Language::It,
            cancel,
            part_chars,
        }
    }

    #[test]
    fn rewriting_a_long_text_keeps_every_part_in_order() {
        let fake = Fake::new(|_, text| Ok(format!("```markdown\n{text}\n```")));
        let cancel = AtomicBool::new(false);
        let text = meeting(60);
        let mut progress = Vec::new();
        let result = request(&fake, &cancel, 2_000)
            .transform(&TransformAction::Proofread, &text, &mut |event| {
                if let LongTextEvent::Progress { current, total, .. } = event {
                    progress.push((current, total));
                }
            })
            .expect("transform");
        assert_eq!(result, text);
        assert!(fake.count() > 4);
        assert_eq!(progress.len(), fake.count());
        assert_eq!(progress.last(), Some(&(fake.count(), fake.count())));
    }

    #[test]
    fn condensing_merges_partial_results_and_streams_only_the_last_answer() {
        let fake = Fake::new(|system, text| {
            Ok(if system.contains("risultati parziali") {
                assert!(text.contains("parziale"));
                "finale".to_owned()
            } else {
                "parziale".to_owned()
            })
        });
        let cancel = AtomicBool::new(false);
        let mut streamed = String::new();
        let mut merges = 0;
        let result = request(&fake, &cancel, 2_000)
            .transform(
                &TransformAction::ExtractActions,
                &meeting(60),
                &mut |event| match event {
                    LongTextEvent::Delta(delta) => streamed.push_str(delta),
                    LongTextEvent::Progress {
                        step: Step::Merge, ..
                    } => merges += 1,
                    _ => {}
                },
            )
            .expect("transform");
        assert_eq!(result, "finale");
        assert_eq!(streamed, "finale");
        assert_eq!(merges, 1);
    }

    #[test]
    fn results_too_long_to_merge_are_all_kept() {
        // Ogni risultato parziale riempie da solo una richiesta.
        let fake = Fake::new(|_, text| Ok(text.to_owned()));
        let cancel = AtomicBool::new(false);
        let text = meeting(40);
        let result = request(&fake, &cancel, 2_000)
            .transform(&TransformAction::Table, &text, &mut |_| {})
            .expect("transform");
        for index in 0..40 {
            assert!(result.contains(&format!("**[{index}]**")), "{index}");
        }
    }

    #[test]
    fn overflow_and_truncation_retry_with_smaller_parts() {
        for truncated in [false, true] {
            let fake = Fake::new(move |_, text| {
                if text.chars().count() <= 1_500 {
                    Ok(text.to_owned())
                } else if truncated {
                    Err(AiError::TruncatedAnswer)
                } else {
                    Err(AiError::Http {
                        status: 400,
                        message: "exceeds the available context size".to_owned(),
                    })
                }
            });
            let cancel = AtomicBool::new(false);
            let text = meeting(40);
            let mut resets = 0;
            let result = request(&fake, &cancel, 5_000)
                .transform(&TransformAction::CleanUp, &text, &mut |event| {
                    if event == LongTextEvent::Reset {
                        resets += 1;
                    }
                })
                .expect("transform");
            assert_eq!(result, text);
            assert_eq!(resets, 2);
        }
        // Se non basta, l'errore arriva all'utente.
        let fake = Fake::new(|_, _| Err(AiError::TruncatedAnswer));
        let cancel = AtomicBool::new(false);
        assert!(matches!(
            request(&fake, &cancel, 5_000).transform(
                &TransformAction::Expand,
                &meeting(40),
                &mut |_| {}
            ),
            Err(AiError::TruncatedAnswer)
        ));
    }

    #[test]
    fn short_texts_use_one_request_and_limits_still_apply() {
        let fake = Fake::new(|_, text| Ok(text.to_owned()));
        let cancel = AtomicBool::new(false);
        let short = request(&fake, &cancel, 2_000);
        short
            .transform(&TransformAction::Summarize, "Ciao", &mut |_| {})
            .expect("transform");
        assert_eq!(fake.count(), 1);
        assert!(matches!(
            short.transform(
                &TransformAction::Summarize,
                &"x".repeat(MAX_TOTAL_CHARS + 1),
                &mut |_| {}
            ),
            Err(AiError::InputTooLarge(MAX_TOTAL_CHARS))
        ));
        let cancelled = AtomicBool::new(true);
        assert!(matches!(
            request(&fake, &cancelled, 2_000).transform(
                &TransformAction::Summarize,
                &meeting(60),
                &mut |_| {}
            ),
            Err(AiError::Cancelled)
        ));
    }

    #[test]
    fn tasks_at_the_end_of_a_long_meeting_are_found_once() {
        let fake = Fake::new(|_, text| {
            Ok(if text.contains("inviare il verbale") {
                r#"[{"title":"Inviare il verbale","due_date":null},{"title":"Chiamare Anna"}]"#
            } else {
                r#"[{"title":"chiamare anna","due_date":null}]"#
            }
            .to_owned())
        });
        let cancel = AtomicBool::new(false);
        let text = format!("{}\n\nAnna deve inviare il verbale.", meeting(300));
        assert!(text.chars().count() > prompt::MAX_TRANSFORM_CHARS);
        let tasks = request(&fake, &cancel, 9_000)
            .extract_tasks("Riunione", &text, "2026-12-11")
            .expect("tasks");
        let titles: Vec<&str> = tasks.iter().map(|task| task.title.as_str()).collect();
        assert_eq!(titles, ["chiamare anna", "Inviare il verbale"]);
    }

    #[test]
    fn part_size_follows_the_settings() {
        let mut settings = AiSettings {
            max_context_chars: 12_000,
            ..AiSettings::default()
        };
        assert_eq!(part_chars(&settings), 9_000);
        settings.max_context_chars = 60_000;
        assert_eq!(part_chars(&settings), MAX_PART_CHARS);
        settings.provider = ProviderKind::ClaudeCode;
        assert_eq!(part_chars(&settings), prompt::MAX_TRANSFORM_CHARS);
    }
}
