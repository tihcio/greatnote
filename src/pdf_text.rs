//! Testo dei PDF allegati, per la ricerca e l'assistente AI (ADR 0038).
//!
//! - I PDF con testo (esportati da un programma) si leggono direttamente,
//!   sul dispositivo e senza AI.
//! - Le pagine senza testo (scansioni) vengono passate all'OCR delle
//!   immagini (Tesseract o il modello con visione), con le stesse regole di
//!   consenso. Una pagina fatta di una sola immagine JPEG la passa così
//!   com'è; una pagina composta da più immagini (sfondo e maschere del
//!   testo, tipica degli scanner che comprimono con MRC) o in CCITT viene
//!   ricomposta (`compose`).
//!
//! Un PDF è un file arbitrario arrivato da fuori. La lettura avviene in un
//! thread a parte, con un tempo massimo; un panic della libreria diventa un
//! errore. Prima della lettura i flussi compressi vengono decompressi con un
//! limite complessivo, contro i file costruiti per esaurire la memoria.

use std::{io::Read, sync::mpsc, thread, time::Duration};

use pdf_extract::{Document, Object, ObjectId, PlainTextOutput};

mod compose;

/// Nome del "motore" salvato sull'allegato per il testo letto dal PDF.
pub const ENGINE: &str = "PDF";
/// Pagine scansionate lette con l'OCR al massimo per un PDF.
pub const MAX_OCR_PAGES: usize = 200;
/// Una pagina con meno caratteri alfanumerici di così è trattata come
/// scansione.
const MIN_PAGE_CHARS: usize = 20;
/// Byte decompressi al massimo nei flussi di un PDF.
const MAX_INFLATED_BYTES: u64 = 256 * 1024 * 1024;
/// Immagini di pagina più grandi non vengono estratte (pixel).
const MAX_IMAGE_PIXELS: u64 = 60_000_000;
/// Tempo massimo per leggere un PDF.
const TIMEOUT: Duration = Duration::from_secs(90);
/// Con le immagini delle pagine da preparare (fino a `MAX_OCR_PAGES`).
const TIMEOUT_WITH_IMAGES: Duration = Duration::from_secs(240);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PdfError {
    #[error("{}", crate::tr!("PDF non leggibile: {0}", "unreadable PDF: {0}", .0))]
    Unreadable(String),
    #[error("{}", crate::tr!("PDF protetto da password", "password-protected PDF"))]
    Protected,
    #[error("{}", crate::tr!("PDF troppo grande da decomprimere", "PDF too large to decompress"))]
    TooLarge,
    #[error("{}", crate::tr!("lettura del PDF troppo lenta, interrotta", "reading the PDF took too long and was stopped"))]
    Timeout,
}

/// Immagine di una pagina scansionata, pronta per l'OCR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageImage {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfPage {
    pub number: u32,
    pub text: String,
    /// Solo per le pagine senza testo, se l'immagine è in un formato
    /// supportato e la lettura delle immagini è stata chiesta.
    pub image: Option<PageImage>,
}

impl PdfPage {
    /// La pagina ha un testo vero (non è una scansione).
    pub fn has_text(&self) -> bool {
        self.text.chars().filter(|c| c.is_alphanumeric()).count() >= MIN_PAGE_CHARS
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfContent {
    pub pages: Vec<PdfPage>,
}

impl PdfContent {
    /// Pagine senza testo: da leggere con l'OCR per avere tutto il PDF.
    pub fn pages_without_text(&self) -> usize {
        self.pages.iter().filter(|page| !page.has_text()).count()
    }

    /// Testo del PDF, pagina per pagina; `ocr` dà il testo letto delle
    /// pagine senza testo (per numero di pagina).
    pub fn text_with(&self, ocr: &dyn Fn(u32) -> Option<String>) -> String {
        self.pages
            .iter()
            .filter_map(|page| {
                let text = if page.has_text() {
                    Some(page.text.trim().to_owned())
                } else {
                    ocr(page.number)
                }?;
                (!text.trim().is_empty()).then_some(text)
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

/// Legge un PDF: il testo di ogni pagina e, se `with_images`, l'immagine
/// delle pagine senza testo (al massimo [`MAX_OCR_PAGES`]).
pub fn read(bytes: &[u8], with_images: bool) -> Result<PdfContent, PdfError> {
    let bytes = bytes.to_vec();
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("pdf-text".to_owned())
        .spawn(move || {
            let outcome = std::panic::catch_unwind(|| read_now(&bytes, with_images))
                .unwrap_or_else(|_| {
                    Err(PdfError::Unreadable(crate::tr!(
                        "struttura non valida",
                        "invalid structure"
                    )))
                });
            let _ = sender.send(outcome);
        })
        .map_err(|error| PdfError::Unreadable(error.to_string()))?;
    // Allo scadere il thread resta da solo fino alla fine: niente risultato.
    receiver
        .recv_timeout(if with_images {
            TIMEOUT_WITH_IMAGES
        } else {
            TIMEOUT
        })
        .unwrap_or(Err(PdfError::Timeout))
}

fn read_now(bytes: &[u8], with_images: bool) -> Result<PdfContent, PdfError> {
    if !bytes.starts_with(b"%PDF-") {
        return Err(PdfError::Unreadable(crate::tr!(
            "non è un PDF",
            "not a PDF"
        )));
    }
    check_inflated_size(bytes, MAX_INFLATED_BYTES)?;
    let mut document =
        Document::load_mem(bytes).map_err(|error| PdfError::Unreadable(error.to_string()))?;
    if document.is_encrypted() {
        // Molti PDF sono cifrati solo per i permessi, con la password di
        // apertura vuota.
        document.decrypt("").map_err(|_| PdfError::Protected)?;
    }
    let mut pages = Vec::new();
    let mut images_left = MAX_OCR_PAGES;
    for (number, page_id) in document.get_pages() {
        let mut text = String::new();
        {
            let mut output = PlainTextOutput::new(&mut text);
            // Una pagina illeggibile non ferma le altre.
            if pdf_extract::output_doc_page(&document, &mut output, number).is_err() {
                text.clear();
            }
        }
        let mut page = PdfPage {
            number,
            text,
            image: None,
        };
        if with_images && !page.has_text() && images_left > 0 {
            page.image = if image_count(&document, page_id) == 1 {
                page_image(&document, page_id).or_else(|| compose::render(&document, page_id))
            } else {
                compose::render(&document, page_id).or_else(|| page_image(&document, page_id))
            };
            if page.image.is_some() {
                images_left -= 1;
            }
        }
        pages.push(page);
    }
    Ok(PdfContent { pages })
}

/// Decompressione di prova di tutti i flussi del file, con un limite
/// complessivo: un PDF che si gonfia oltre il limite non viene letto.
/// Copre anche i flussi di oggetti, che la libreria decomprime già al
/// caricamento. I flussi di un PDF cifrato non si decomprimono così e non
/// sono contati.
fn check_inflated_size(bytes: &[u8], limit: u64) -> Result<(), PdfError> {
    let mut total: u64 = 0;
    let mut position = 0;
    while let Some(start) = find(&bytes[position..], b"stream") {
        let mut begin = position + start + b"stream".len();
        // `endstream` contiene `stream`: si salta.
        if bytes[..position + start].ends_with(b"end") {
            position = begin;
            continue;
        }
        if bytes.get(begin) == Some(&b'\r') {
            begin += 1;
        }
        if bytes.get(begin) == Some(&b'\n') {
            begin += 1;
        }
        let end = find(&bytes[begin..], b"endstream").map_or(bytes.len(), |end| begin + end);
        let data = &bytes[begin..end];
        // Intestazione zlib (FlateDecode): CMF 0x78.
        if data.first() == Some(&0x78) {
            let budget = limit - total;
            let mut decoder = flate2::read::ZlibDecoder::new(data).take(budget + 1);
            let mut sink = [0u8; 64 * 1024];
            loop {
                match decoder.read(&mut sink) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        total += read as u64;
                        if total > limit {
                            return Err(PdfError::TooLarge);
                        }
                    }
                }
            }
        }
        position = end;
    }
    Ok(())
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Immagini tra le risorse della pagina (anche non disegnate).
fn image_count(document: &Document, page_id: ObjectId) -> usize {
    let Ok((direct, inherited)) = document.get_page_resources(page_id) else {
        return 0;
    };
    direct
        .into_iter()
        .chain(
            inherited
                .into_iter()
                .filter_map(|id| document.get_dictionary(id).ok()),
        )
        .filter_map(|resource| {
            resource
                .get(b"XObject")
                .ok()
                .and_then(|object| resolve(document, object).as_dict().ok())
        })
        .flat_map(|xobjects| xobjects.iter())
        .filter(|(_, value)| {
            resolve(document, value).as_stream().is_ok_and(|stream| {
                stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image")
            })
        })
        .count()
}

/// Immagine più grande della pagina, se in un formato supportato: JPEG
/// (copiato così com'è) o pixel non compressi o Flate, 8 bit, grigi o RGB.
fn page_image(document: &Document, page_id: ObjectId) -> Option<PageImage> {
    let (direct, inherited) = document.get_page_resources(page_id).ok()?;
    let mut resources: Vec<&pdf_extract::Dictionary> = direct.into_iter().collect();
    resources.extend(
        inherited
            .into_iter()
            .filter_map(|id| document.get_dictionary(id).ok()),
    );
    let mut best: Option<(u64, PageImage)> = None;
    for resource in resources {
        let Some(xobjects) = resource
            .get(b"XObject")
            .ok()
            .and_then(|object| resolve(document, object).as_dict().ok())
        else {
            continue;
        };
        for (_, value) in xobjects.iter() {
            let Ok(stream) = resolve(document, value).as_stream() else {
                continue;
            };
            let dict = &stream.dict;
            if dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Image") {
                continue;
            }
            let number = |key: &[u8]| {
                dict.get(key)
                    .and_then(Object::as_i64)
                    .ok()
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|value| *value > 0)
            };
            let (Some(width), Some(height)) = (number(b"Width"), number(b"Height")) else {
                continue;
            };
            let pixels = u64::from(width) * u64::from(height);
            if pixels > MAX_IMAGE_PIXELS || best.as_ref().is_some_and(|(area, _)| *area >= pixels) {
                continue;
            }
            let filters: Vec<&[u8]> = stream.filters().unwrap_or_default();
            let image = match filters.as_slice() {
                [b"DCTDecode"] => Some(PageImage {
                    bytes: stream.content.clone(),
                    mime: "image/jpeg",
                }),
                [] | [b"FlateDecode"] => {
                    raw_image(document, stream, width, height, !filters.is_empty())
                }
                // CCITT, JBIG2, JPEG 2000: non supportati.
                _ => None,
            };
            if let Some(image) = image {
                best = Some((pixels, image));
            }
        }
    }
    best.map(|(_, image)| image)
}

fn resolve<'a>(document: &'a Document, object: &'a Object) -> &'a Object {
    match object {
        Object::Reference(id) => document.get_object(*id).unwrap_or(object),
        other => other,
    }
}

/// Pixel 8 bit in scala di grigi o RGB, eventualmente compressi con Flate
/// senza predittore, convertiti in PNG.
fn raw_image(
    document: &Document,
    stream: &pdf_extract::Stream,
    width: u32,
    height: u32,
    compressed: bool,
) -> Option<PageImage> {
    let dict = &stream.dict;
    if dict.get(b"BitsPerComponent").and_then(Object::as_i64).ok() != Some(8) {
        return None;
    }
    let predictor = dict
        .get(b"DecodeParms")
        .ok()
        .and_then(|params| resolve(document, params).as_dict().ok())
        .and_then(|params| params.get(b"Predictor").and_then(Object::as_i64).ok())
        .unwrap_or(1);
    if predictor > 1 {
        return None;
    }
    let channels: u64 = match dict
        .get(b"ColorSpace")
        .ok()
        .map(|space| resolve(document, space))
        .and_then(|space| space.as_name().ok())
    {
        Some(b"DeviceGray") => 1,
        Some(b"DeviceRGB") => 3,
        _ => return None,
    };
    let expected = u64::from(width) * u64::from(height) * channels;
    let pixels = if compressed {
        let mut output = Vec::new();
        flate2::read::ZlibDecoder::new(stream.content.as_slice())
            .take(expected)
            .read_to_end(&mut output)
            .ok()?;
        output
    } else {
        stream.content.clone()
    };
    if pixels.len() as u64 != expected {
        return None;
    }
    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png);
    let color = if channels == 1 {
        image::ExtendedColorType::L8
    } else {
        image::ExtendedColorType::Rgb8
    };
    image::ImageEncoder::write_image(encoder, &pixels, width, height, color).ok()?;
    Some(PageImage {
        bytes: png,
        mime: "image/png",
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write;

    use super::*;

    /// PDF minimale scritto a mano: una pagina per elemento, ciascuna con il
    /// suo testo (Helvetica) o, se `None`, con un'immagine grigia 8×8 al
    /// posto del testo.
    pub(crate) fn pdf(pages: &[Option<&str>]) -> Vec<u8> {
        let mut objects: Vec<Vec<u8>> = Vec::new();
        // 1: catalogo, 2: albero delle pagine, 3: font.
        objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
        objects.push(Vec::new());
        objects.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
        let mut kids = Vec::new();
        for page in pages {
            let page_id = objects.len() + 1;
            let content_id = page_id + 1;
            let image_id = page_id + 2;
            kids.push(format!("{page_id} 0 R"));
            let (content, resources) = match page {
                Some(text) => (
                    format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET"),
                    "/Font << /F1 3 0 R >>".to_owned(),
                ),
                None => (
                    "q 200 0 0 200 72 500 cm /Im1 Do Q".to_owned(),
                    format!("/XObject << /Im1 {image_id} 0 R >>"),
                ),
            };
            objects.push(
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << {resources} >> /Contents {content_id} 0 R >>"
                )
                .into_bytes(),
            );
            objects.push(
                format!(
                    "<< /Length {} >>\nstream\n{content}\nendstream",
                    content.len()
                )
                .into_bytes(),
            );
            let pixels: Vec<u8> = (0..64).map(|i| (i * 4) as u8).collect();
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(&pixels).expect("deflate");
            let compressed = encoder.finish().expect("deflate");
            let mut image = format!(
                "<< /Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
                compressed.len()
            )
            .into_bytes();
            image.extend_from_slice(&compressed);
            image.extend_from_slice(b"\nendstream");
            objects.push(image);
        }
        objects[1] = format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        )
        .into_bytes();
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            out.extend_from_slice(object);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    /// PDF di una pagina con il contenuto e le immagini dati: `(nome,
    /// voci del dizionario, dati del flusso)`.
    pub(crate) fn document(
        media_box: &str,
        content: &str,
        images: &[(&str, &str, Vec<u8>)],
    ) -> Vec<u8> {
        let mut objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        ];
        let names: Vec<String> = images
            .iter()
            .enumerate()
            .map(|(index, (name, _, _))| format!("/{name} {} 0 R", index + 5))
            .collect();
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox {media_box} /Resources << /XObject << {} >> >> /Contents 4 0 R >>",
                names.join(" ")
            )
            .into_bytes(),
        );
        objects.push(
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            )
            .into_bytes(),
        );
        for (_, entries, data) in images {
            let mut object = format!(
                "<< /Type /XObject /Subtype /Image {entries} /Length {} >>\nstream\n",
                data.len()
            )
            .into_bytes();
            object.extend_from_slice(data);
            object.extend_from_slice(b"\nendstream");
            objects.push(object);
        }
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            out.extend_from_slice(object);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    #[test]
    fn text_pages_are_read_and_scanned_pages_give_their_image() {
        let bytes = pdf(&[
            Some("Fattura numero 42 del fornitore Rossi"),
            None,
            Some("Totale da pagare entro trenta giorni"),
        ]);
        let content = read(&bytes, true).expect("read");
        assert_eq!(content.pages.len(), 3);
        assert!(content.pages[0].text.contains("Fattura numero 42"));
        assert!(content.pages[0].has_text() && content.pages[0].image.is_none());
        assert!(!content.pages[1].has_text());
        let image = content.pages[1].image.as_ref().expect("image");
        assert_eq!(image.mime, "image/png");
        let decoded = image::load_from_memory(&image.bytes).expect("png");
        assert_eq!((decoded.width(), decoded.height()), (8, 8));
        assert_eq!(content.pages_without_text(), 1);

        let text = content.text_with(&|page| (page == 2).then(|| "Timbro e firma".to_owned()));
        assert!(text.contains("Fattura numero 42"));
        assert!(text.contains("Timbro e firma"));
        assert!(text.find("Timbro").expect("ocr") < text.find("Totale").expect("page 3"));
        // Senza OCR la pagina scansionata manca, le altre restano.
        let partial = content.text_with(&|_| None);
        assert!(!partial.contains("Timbro") && partial.contains("Totale"));

        // Senza immagini richieste: solo il testo.
        let text_only = read(&bytes, false).expect("read");
        assert!(text_only.pages.iter().all(|page| page.image.is_none()));
    }

    #[test]
    fn hostile_or_broken_files_become_errors() {
        assert!(matches!(
            read(b"non un pdf", false),
            Err(PdfError::Unreadable(_))
        ));
        // Intestazione giusta, struttura assente: errore, nessun panic.
        assert!(
            read(
                b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF",
                false
            )
            .is_err()
        );
        let mut truncated = pdf(&[Some("Testo abbastanza lungo per contare")]);
        truncated.truncate(truncated.len() / 2);
        let _ = read(&truncated, true);

        // Flusso che si gonfia oltre il limite.
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        encoder
            .write_all(&vec![0u8; 4 * 1024 * 1024])
            .expect("deflate");
        let bomb = encoder.finish().expect("deflate");
        let mut file = b"%PDF-1.4\n1 0 obj\n<< /Length 1 >>\nstream\n".to_vec();
        file.extend_from_slice(&bomb);
        file.extend_from_slice(b"\nendstream\nendobj\n");
        assert_eq!(
            check_inflated_size(&file, 1024 * 1024),
            Err(PdfError::TooLarge)
        );
        assert_eq!(check_inflated_size(&file, 8 * 1024 * 1024), Ok(()));
    }
}
