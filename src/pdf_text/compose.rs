//! Pagina scansionata ricomposta come la disegna un lettore PDF, per l'OCR.
//!
//! Molti scanner e programmi di compressione (MRC, «mixed raster content»)
//! salvano una pagina come più immagini sovrapposte: uno sfondo a colori
//! (spesso JPEG) e il testo in maschere in bianco e nero (CCITT G4), ognuna
//! nella sua posizione. Nessuna delle immagini, da sola, contiene la pagina:
//! qui vengono disegnate tutte, in scala di grigi, su una tela a 300 dpi.
//!
//! È un rasterizzatore minimo: solo immagini (anche dentro i form XObject)
//! con trasformazioni senza rotazione, e il colore di riempimento per le
//! maschere. Testo vettoriale e tracciati vengono ignorati: le pagine che
//! arrivano qui non hanno testo.

use std::io::Read;

use pdf_extract::{
    Dictionary, Document, Object, ObjectId, Stream,
    content::{Content, Operation},
};

use super::{MAX_IMAGE_PIXELS, PageImage, resolve};

/// Risoluzione della tela: quella consigliata per Tesseract.
const DPI: f64 = 300.0;
/// Pixel massimi della tela (un A4 a 300 dpi ne ha circa 8,7 milioni).
const MAX_CANVAS_PIXELS: f64 = 30_000_000.0;
/// Immagini disegnate al massimo per pagina, form compresi.
const MAX_DRAWS: usize = 2_000;
/// Annidamento massimo dei form XObject.
const MAX_FORM_DEPTH: usize = 4;
/// Byte massimi decompressi per una singola immagine.
const MAX_IMAGE_BYTES: u64 = 128 * 1024 * 1024;

/// Matrice PDF `[a b c d e f]`.
type Matrix = [f64; 6];
const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `m × base`, come l'operatore `cm`.
fn multiply(m: &Matrix, base: &Matrix) -> Matrix {
    [
        m[0] * base[0] + m[1] * base[2],
        m[0] * base[1] + m[1] * base[3],
        m[2] * base[0] + m[3] * base[2],
        m[2] * base[1] + m[3] * base[3],
        m[4] * base[0] + m[5] * base[2] + base[4],
        m[4] * base[1] + m[5] * base[3] + base[5],
    ]
}

/// Pixel decodificati di un'immagine.
enum Pixels {
    /// Grigi a 8 bit, riga per riga dall'alto.
    Gray(Vec<u8>),
    /// Maschera: `true` dove si dipinge con il colore di riempimento.
    Mask(Vec<bool>),
}

struct Decoded {
    width: usize,
    height: usize,
    pixels: Pixels,
}

struct Canvas {
    width: usize,
    height: usize,
    /// Punti PDF → pixel.
    scale: f64,
    /// Angolo in alto a sinistra della pagina, in punti PDF.
    left: f64,
    top: f64,
    pixels: Vec<u8>,
    draws: usize,
    painted: bool,
}

/// Ricompone la pagina; `None` se non c'è nessuna immagine disegnabile.
pub(super) fn render(document: &Document, page_id: ObjectId) -> Option<PageImage> {
    let [x0, y0, x1, y1] = media_box(document, page_id)?;
    let (width_pt, height_pt) = (x1 - x0, y1 - y0);
    if !(width_pt > 1.0 && height_pt > 1.0) {
        return None;
    }
    let mut scale = DPI / 72.0;
    let area = width_pt * height_pt * scale * scale;
    if area > MAX_CANVAS_PIXELS {
        scale *= (MAX_CANVAS_PIXELS / area).sqrt();
    }
    let width = (width_pt * scale).round() as usize;
    let height = (height_pt * scale).round() as usize;
    if width == 0 || height == 0 {
        return None;
    }
    let mut canvas = Canvas {
        width,
        height,
        scale,
        left: x0,
        top: y1,
        pixels: vec![255; width * height],
        draws: 0,
        painted: false,
    };
    let resources = page_resources(document, page_id);
    let content = document.get_page_content(page_id).ok()?;
    let operations = Content::decode(&content).ok()?.operations;
    run(document, &operations, &resources, IDENTITY, &mut canvas, 0);
    if !canvas.painted {
        return None;
    }
    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png);
    image::ImageEncoder::write_image(
        encoder,
        &canvas.pixels,
        u32::try_from(width).ok()?,
        u32::try_from(height).ok()?,
        image::ExtendedColorType::L8,
    )
    .ok()?;
    Some(PageImage {
        bytes: png,
        mime: "image/png",
    })
}

/// MediaBox della pagina, anche ereditata dall'albero delle pagine.
fn media_box(document: &Document, page_id: ObjectId) -> Option<[f64; 4]> {
    let mut current = document.get_dictionary(page_id).ok()?;
    for _ in 0..32 {
        if let Ok(object) = current.get(b"MediaBox") {
            let values = resolve(document, object).as_array().ok()?;
            let numbers: Vec<f64> = values
                .iter()
                .filter_map(|value| resolve(document, value).as_float().ok())
                .map(f64::from)
                .collect();
            let [a, b, c, d] = numbers.as_slice() else {
                return None;
            };
            return Some([a.min(*c), b.min(*d), a.max(*c), b.max(*d)]);
        }
        let parent = current.get(b"Parent").ok()?.as_reference().ok()?;
        current = document.get_dictionary(parent).ok()?;
    }
    None
}

/// Dizionari delle risorse della pagina, dal più vicino.
fn page_resources(document: &Document, page_id: ObjectId) -> Vec<&Dictionary> {
    let Ok((direct, inherited)) = document.get_page_resources(page_id) else {
        return Vec::new();
    };
    let mut resources: Vec<&Dictionary> = direct.into_iter().collect();
    resources.extend(
        inherited
            .into_iter()
            .filter_map(|id| document.get_dictionary(id).ok()),
    );
    resources
}

fn xobject<'a>(
    document: &'a Document,
    resources: &[&'a Dictionary],
    name: &[u8],
) -> Option<&'a Stream> {
    resources.iter().find_map(|resource| {
        let xobjects = resolve(document, resource.get(b"XObject").ok()?)
            .as_dict()
            .ok()?;
        resolve(document, xobjects.get(name).ok()?).as_stream().ok()
    })
}

fn numbers(operands: &[Object]) -> Vec<f64> {
    operands
        .iter()
        .filter_map(|operand| operand.as_float().ok())
        .map(f64::from)
        .collect()
}

/// Grigio (0–255) dei componenti di un colore di riempimento.
fn fill_gray(components: &[f64]) -> Option<u8> {
    let gray = match components {
        [gray] => *gray,
        [r, g, b] => 0.299 * r + 0.587 * g + 0.114 * b,
        [c, m, y, k] => 1.0 - (0.3 * c + 0.59 * m + 0.11 * y + k).min(1.0),
        _ => return None,
    };
    Some((gray.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn run(
    document: &Document,
    operations: &[Operation],
    resources: &[&Dictionary],
    start: Matrix,
    canvas: &mut Canvas,
    depth: usize,
) {
    let mut ctm = start;
    let mut fill = 0u8;
    let mut stack: Vec<(Matrix, u8)> = Vec::new();
    for operation in operations {
        if canvas.draws >= MAX_DRAWS {
            return;
        }
        let operands = numbers(&operation.operands);
        match operation.operator.as_str() {
            "q" => stack.push((ctm, fill)),
            "Q" => {
                if let Some((matrix, color)) = stack.pop() {
                    ctm = matrix;
                    fill = color;
                }
            }
            "cm" => {
                if let [a, b, c, d, e, f] = operands.as_slice() {
                    ctm = multiply(&[*a, *b, *c, *d, *e, *f], &ctm);
                }
            }
            "g" | "rg" | "k" | "sc" | "scn" => {
                if let Some(gray) = fill_gray(&operands) {
                    fill = gray;
                }
            }
            "Do" => {
                let Some(name) = operation.operands.first().and_then(|o| o.as_name().ok()) else {
                    continue;
                };
                let Some(stream) = xobject(document, resources, name) else {
                    continue;
                };
                match stream.dict.get(b"Subtype").and_then(Object::as_name).ok() {
                    Some(b"Image") => {
                        canvas.draws += 1;
                        if let Some(decoded) = decode(document, stream) {
                            draw(canvas, &decoded, &ctm, fill);
                        }
                    }
                    Some(b"Form") if depth < MAX_FORM_DEPTH => {
                        canvas.draws += 1;
                        form(document, stream, resources, &ctm, canvas, depth);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn form(
    document: &Document,
    stream: &Stream,
    parent: &[&Dictionary],
    ctm: &Matrix,
    canvas: &mut Canvas,
    depth: usize,
) {
    let matrix = stream
        .dict
        .get(b"Matrix")
        .ok()
        .and_then(|object| resolve(document, object).as_array().ok())
        .map(|values| numbers(values))
        .and_then(|values| <[f64; 6]>::try_from(values).ok())
        .unwrap_or(IDENTITY);
    let own = stream
        .dict
        .get(b"Resources")
        .ok()
        .and_then(|object| resolve(document, object).as_dict().ok());
    let resources: Vec<&Dictionary> = match own {
        Some(dict) => std::iter::once(dict)
            .chain(parent.iter().copied())
            .collect(),
        None => parent.to_vec(),
    };
    // I flussi sono già passati per il controllo della decompressione.
    let Ok(content) = stream.decompressed_content() else {
        return;
    };
    let Ok(decoded) = Content::decode(&content) else {
        return;
    };
    let start = multiply(&matrix, ctm);
    run(
        document,
        &decoded.operations,
        &resources,
        start,
        canvas,
        depth + 1,
    );
}

/// Disegna l'immagine nel quadrato unitario trasformato da `ctm`. Le
/// trasformazioni con rotazione o inclinazione vengono saltate.
fn draw(canvas: &mut Canvas, image: &Decoded, ctm: &Matrix, fill: u8) {
    let [a, b, c, d, e, f] = *ctm;
    let size = a.abs().max(d.abs());
    if size < 1e-9 || b.abs() > size * 1e-6 || c.abs() > size * 1e-6 || a == 0.0 || d == 0.0 {
        return;
    }
    let to_x = |x: f64| (x - canvas.left) * canvas.scale;
    let to_y = |y: f64| (canvas.top - y) * canvas.scale;
    let (xa, xb) = (to_x(e), to_x(e + a));
    let (ya, yb) = (to_y(f), to_y(f + d));
    let clamp = |value: f64, max: usize| value.max(0.0).min(max as f64);
    let x_start = clamp(xa.min(xb).round(), canvas.width) as usize;
    let x_end = clamp(xa.max(xb).round(), canvas.width) as usize;
    let y_start = clamp(ya.min(yb).round(), canvas.height) as usize;
    let y_end = clamp(ya.max(yb).round(), canvas.height) as usize;
    if x_start >= x_end || y_start >= y_end {
        return;
    }
    // Colonna dell'immagine per ogni colonna della tela.
    let columns: Vec<usize> = (x_start..x_end)
        .map(|x| {
            let point = canvas.left + (x as f64 + 0.5) / canvas.scale;
            let u = (point - e) / a;
            ((u * image.width as f64) as usize).min(image.width - 1)
        })
        .collect();
    for y in y_start..y_end {
        let point = canvas.top - (y as f64 + 0.5) / canvas.scale;
        let v = (point - f) / d;
        // La prima riga dell'immagine è in alto (v = 1).
        let row = (((1.0 - v) * image.height as f64).max(0.0) as usize).min(image.height - 1);
        let source = row * image.width;
        let target = y * canvas.width;
        for (offset, column) in columns.iter().enumerate() {
            let pixel = &mut canvas.pixels[target + x_start + offset];
            match &image.pixels {
                Pixels::Gray(gray) => *pixel = gray[source + column],
                Pixels::Mask(mask) => {
                    if mask[source + column] {
                        *pixel = fill;
                    }
                }
            }
        }
    }
    canvas.painted = true;
}

fn dimension(dict: &Dictionary, key: &[u8]) -> Option<usize> {
    dict.get(key)
        .and_then(Object::as_i64)
        .ok()
        .and_then(|value| usize::try_from(value).ok())
        .filter(|value| *value > 0)
}

/// Parametri del filtro finale (`DecodeParms` può essere un elenco).
fn last_params<'a>(document: &'a Document, dict: &'a Dictionary) -> Option<&'a Dictionary> {
    let params = resolve(document, dict.get(b"DecodeParms").ok()?);
    match params {
        Object::Array(items) => resolve(document, items.last()?).as_dict().ok(),
        other => other.as_dict().ok(),
    }
}

fn inflate(data: &[u8], limit: u64) -> Option<Vec<u8>> {
    let mut output = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .take(limit)
        .read_to_end(&mut output)
        .ok()?;
    Some(output)
}

/// Componenti di colore dello spazio, per le immagini non maschera.
fn components(document: &Document, dict: &Dictionary) -> Option<usize> {
    let space = resolve(document, dict.get(b"ColorSpace").ok()?);
    let name = match space {
        Object::Name(name) => name.as_slice(),
        Object::Array(items) => {
            let family = resolve(document, items.first()?).as_name().ok()?;
            if family == b"ICCBased" {
                let profile = resolve(document, items.get(1)?).as_stream().ok()?;
                return dimension(&profile.dict, b"N").filter(|n| *n == 1 || *n == 3);
            }
            family
        }
        _ => return None,
    };
    match name {
        b"DeviceGray" | b"CalGray" | b"G" => Some(1),
        b"DeviceRGB" | b"CalRGB" | b"RGB" => Some(3),
        _ => None,
    }
}

fn decode(document: &Document, stream: &Stream) -> Option<Decoded> {
    let dict = &stream.dict;
    let width = dimension(dict, b"Width")?;
    let height = dimension(dict, b"Height")?;
    if (width as u64) * (height as u64) > MAX_IMAGE_PIXELS {
        return None;
    }
    let mask = dict
        .get(b"ImageMask")
        .and_then(Object::as_bool)
        .unwrap_or(false);
    // Con /Decode [1 0] il significato dei campioni si inverte.
    let inverted = dict
        .get(b"Decode")
        .ok()
        .and_then(|object| resolve(document, object).as_array().ok())
        .and_then(|values| values.first())
        .and_then(|value| value.as_float().ok())
        .is_some_and(|first| first > 0.5);
    let filters: Vec<&[u8]> = stream.filters().unwrap_or_default();
    let (last, leading) = match filters.split_last() {
        Some((last, leading)) => (Some(*last), leading),
        None => (None, &[][..]),
    };
    // Filtri Flate prima di quello finale (per esempio Flate + DCT).
    let mut data = std::borrow::Cow::Borrowed(stream.content.as_slice());
    for filter in leading {
        if *filter != b"FlateDecode" {
            return None;
        }
        data = std::borrow::Cow::Owned(inflate(&data, MAX_IMAGE_BYTES)?);
    }
    let bits: usize = if mask {
        1
    } else {
        dimension(dict, b"BitsPerComponent").unwrap_or(8)
    };
    match last {
        Some(b"DCTDecode") if !mask => {
            let image =
                image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg).ok()?;
            let gray = image.to_luma8();
            let (w, h) = (gray.width() as usize, gray.height() as usize);
            if w == 0 || h == 0 {
                return None;
            }
            Some(Decoded {
                width: w,
                height: h,
                pixels: Pixels::Gray(gray.into_raw()),
            })
        }
        Some(b"CCITTFaxDecode") => {
            let samples = ccitt(document, dict, &data, width, height)?;
            Some(from_bits(samples, width, height, mask, inverted))
        }
        None | Some(b"FlateDecode") => {
            let channels = if mask { 1 } else { components(document, dict)? };
            let predictor = last_params(document, dict)
                .and_then(|params| params.get(b"Predictor").and_then(Object::as_i64).ok())
                .unwrap_or(1);
            if predictor > 1 || !(bits == 1 && channels == 1 || bits == 8) {
                return None;
            }
            let stride = (width * channels * bits).div_ceil(8);
            let expected = stride * height;
            let raw = if last.is_some() {
                inflate(&data, expected as u64)?
            } else {
                data.into_owned()
            };
            if raw.len() < expected {
                return None;
            }
            if bits == 1 {
                let samples = (0..height)
                    .flat_map(|row| {
                        let line = &raw[row * stride..(row + 1) * stride];
                        (0..width).map(move |x| (line[x / 8] >> (7 - x % 8)) & 1 == 1)
                    })
                    .collect();
                return Some(from_bits(samples, width, height, mask, inverted));
            }
            let gray = if channels == 1 {
                raw[..expected].to_vec()
            } else {
                raw[..expected]
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|[r, g, b]| {
                        (0.299 * f64::from(*r) + 0.587 * f64::from(*g) + 0.114 * f64::from(*b))
                            .round() as u8
                    })
                    .collect()
            };
            Some(Decoded {
                width,
                height,
                pixels: Pixels::Gray(gray),
            })
        }
        // JBIG2, JPEG 2000 e altri: non supportati.
        _ => None,
    }
}

/// Campioni a 1 bit (`true` = 1) in maschera o grigi.
fn from_bits(
    samples: Vec<bool>,
    width: usize,
    height: usize,
    mask: bool,
    inverted: bool,
) -> Decoded {
    let pixels = if mask {
        // Maschera: si dipinge dove il campione vale 0 (1 con /Decode [1 0]).
        Pixels::Mask(samples.into_iter().map(|bit| bit == inverted).collect())
    } else {
        // Grigio: 0 nero, 1 bianco (al contrario con /Decode [1 0]).
        Pixels::Gray(
            samples
                .into_iter()
                .map(|bit| if bit != inverted { 255 } else { 0 })
                .collect(),
        )
    };
    Decoded {
        width,
        height,
        pixels,
    }
}

/// Decodifica CCITT gruppo 3 (1D) o 4; campioni a 1 bit come nel PDF.
fn ccitt(
    document: &Document,
    dict: &Dictionary,
    data: &[u8],
    width: usize,
    height: usize,
) -> Option<Vec<bool>> {
    let params = last_params(document, dict);
    let get = |key: &[u8]| params.and_then(|params| params.get(key).ok());
    let k = get(b"K").and_then(|value| value.as_i64().ok()).unwrap_or(0);
    let columns = get(b"Columns")
        .and_then(|value| value.as_i64().ok())
        .unwrap_or(1728);
    let rows = get(b"Rows")
        .and_then(|value| value.as_i64().ok())
        .unwrap_or(height as i64);
    let black_is_1 = get(b"BlackIs1")
        .and_then(|value| value.as_bool().ok())
        .unwrap_or(false);
    let columns = u16::try_from(columns).ok().filter(|value| *value > 0)?;
    let rows = u16::try_from(rows).ok().filter(|value| *value > 0)?;
    if usize::from(columns) != width {
        return None;
    }
    let mut samples = Vec::with_capacity(width * height);
    let mut lines = 0usize;
    let mut line = |transitions: &[u16]| {
        if lines >= height {
            return;
        }
        lines += 1;
        samples.extend(fax::decoder::pels(transitions, columns).map(|color| {
            // Nero è 0, salvo /BlackIs1 true.
            (color == fax::Color::Black) == black_is_1
        }));
    };
    let decoded = if k < 0 {
        fax::decoder::decode_g4(data.iter().copied(), columns, Some(rows), &mut line)
    } else if k == 0 {
        fax::decoder::decode_g3(data.iter().copied(), &mut line)
    } else {
        // Gruppo 3 bidimensionale: non supportato.
        None
    };
    // Una decodifica interrotta lascia comunque le righe lette.
    if decoded.is_none() && lines == 0 {
        return None;
    }
    // Righe mancanti: bianche.
    let white = !black_is_1;
    samples.resize(width * height, white);
    Some(samples)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::super::{read, tests::document};

    fn deflate(data: &[u8]) -> Vec<u8> {
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).expect("deflate");
        encoder.finish().expect("deflate")
    }

    /// Maschera CCITT G4 `size`×`size` tutta nera.
    fn g4_black(size: u16) -> Vec<u8> {
        let mut encoder = fax::encoder::Encoder::new(fax::VecWriter::new());
        for _ in 0..size {
            encoder
                .encode_line(
                    std::iter::repeat_n(fax::Color::Black, usize::from(size)),
                    size,
                )
                .expect("line");
        }
        encoder.finish().expect("g4").finish()
    }

    #[test]
    fn layered_scans_are_composed_like_a_viewer_draws_them() {
        // Sfondo grigio chiaro: JPEG compresso anche con Flate, come negli
        // scanner che usano MRC.
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(8, 8, image::Luma([200])))
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .expect("jpeg");
        let background = deflate(&jpeg);
        let mask = g4_black(16);
        // Riga 1-bit grezza come seconda maschera: metà sinistra dipinta.
        let half = deflate(&[0x0f; 4]);
        let bytes = document(
            "[0 0 72 72]",
            "q 72 0 0 72 0 0 cm /Bg Do Q \
             q 0 0 0 rg 36 0 0 36 0 36 cm /Text Do Q \
             q 0.5 g 36 0 0 36 36 0 cm /Half Do Q",
            &[
                (
                    "Bg",
                    "/Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter [/FlateDecode /DCTDecode]",
                    background,
                ),
                (
                    "Text",
                    "/Width 16 /Height 16 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 16 /Rows 16 >>",
                    mask,
                ),
                (
                    "Half",
                    "/Width 8 /Height 4 /ImageMask true /Filter /FlateDecode",
                    half,
                ),
            ],
        );
        let content = read(&bytes, true).expect("read");
        let page = content.pages[0].image.as_ref().expect("composed");
        assert_eq!(page.mime, "image/png");
        let image = image::load_from_memory(&page.bytes)
            .expect("png")
            .to_luma8();
        // Un pollice a 300 dpi.
        assert_eq!((image.width(), image.height()), (300, 300));
        let at = |x: u32, y: u32| i32::from(image.get_pixel(x, y)[0]);
        assert_eq!(at(75, 75), 0, "maschera CCITT in alto a sinistra");
        assert!((at(75, 225) - 200).abs() <= 4, "sfondo: {}", at(75, 225));
        // Maschera grezza in basso a destra: bit 0 (sinistra) dipinto con
        // il grigio 0.5, bit 1 (destra) trasparente.
        assert_eq!(at(170, 225), 128);
        assert!(
            (at(280, 225) - 200).abs() <= 4,
            "trasparente: {}",
            at(280, 225)
        );
    }

    #[test]
    fn unsupported_images_and_rotations_give_no_page() {
        let mask = g4_black(16);
        let bytes = document(
            "[0 0 72 72]",
            // Ruotata di 90°: saltata; JBIG2: non supportato.
            "q 0 36 -36 0 36 0 cm /A Do Q q 36 0 0 36 0 0 cm /B Do Q",
            &[
                (
                    "A",
                    "/Width 16 /Height 16 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 16 /Rows 16 >>",
                    mask,
                ),
                (
                    "B",
                    "/Width 16 /Height 16 /ImageMask true /Filter /JBIG2Decode",
                    vec![0; 8],
                ),
            ],
        );
        let content = read(&bytes, true).expect("read");
        assert!(content.pages[0].image.is_none());
        assert_eq!(content.pages_without_text(), 1);
    }
}
