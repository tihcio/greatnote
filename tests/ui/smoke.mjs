// Test dell'interfaccia con backend simulato (npm run test:ui).
//
// Avvia Vite su una porta dedicata, apre frontend/test-harness.html in
// Firefox headless (WebDriver BiDi, nessun browser scaricato) ed esegue i
// flussi principali: menu, editor, dialog, viste, schede e finestra nota.
// Fallisce se un passaggio non riesce o se la pagina registra errori.
// Gli screenshot finiscono in target/ui-smoke/.
//
// Variabili: FIREFOX (percorso dell'eseguibile, predefinito /usr/bin/firefox).

import { mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import puppeteer from "puppeteer-core";
import { createServer } from "vite";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const output = resolve(root, "target/ui-smoke");
const port = 1435;
const harness = `http://127.0.0.1:${port}/test-harness.html`;
mkdirSync(output, { recursive: true });

const server = await createServer({
  configFile: resolve(root, "frontend/vite.config.ts"),
  server: { port, strictPort: true, host: "127.0.0.1" },
  logLevel: "error",
});
await server.listen();

const browser = await puppeteer.launch({
  browser: "firefox",
  executablePath: process.env.FIREFOX ?? "/usr/bin/firefox",
  headless: true,
  // L'avvio può essere lento su alcune macchine (sonda dell'accelerazione
  // video): la decodifica hardware è disattivata e il limite è più ampio.
  timeout: 120_000,
  env: { ...process.env, LIBVA_DRIVER_NAME: "none" },
  extraPrefsFirefox: {
    "intl.accept_languages": "it-IT, it",
    "intl.locale.requested": "it-IT",
    "media.hardware-video-decoding.enabled": false,
    "media.ffmpeg.vaapi.enabled": false,
    "gfx.webrender.software": true,
  },
});

const failures = [];
const errors = [];
const page = await browser.newPage();
await page.setViewport({ width: 1400, height: 900 });
page.on("pageerror", (error) => errors.push(`pageerror: ${error.message}`));
page.on("console", (message) => {
  if (message.type() === "error") errors.push(`console: ${message.text()}`);
});

const pause = (ms) => new Promise((done) => setTimeout(done, ms));
const keys = async (...combo) => {
  for (const key of combo) await page.keyboard.down(key);
  for (const key of [...combo].reverse()) await page.keyboard.up(key);
};
const clickText = async (selector, text) => {
  for (const handle of await page.$$(selector)) {
    const value = await handle.evaluate((element) => element.textContent?.trim() ?? "");
    if (value.includes(text)) {
      await handle.click();
      return;
    }
  }
  throw new Error(`elemento non trovato: ${selector} «${text}»`);
};
const hover = async (selector, text) => {
  for (const handle of await page.$$(selector)) {
    if ((await handle.evaluate((element) => element.textContent ?? "")).includes(text)) {
      await handle.hover();
      await pause(250);
      return;
    }
  }
  throw new Error(`elemento non trovato: ${selector} «${text}»`);
};
/** Trascina con il mouse il primo elemento sul secondo, a piccoli passi. */
const dragTo = async (fromSelector, toSelector) => {
  const from = await page.$(fromSelector);
  const to = await page.$(toSelector);
  if (!from || !to) throw new Error(`elemento non trovato: ${from ? toSelector : fromSelector}`);
  await to.evaluate((element) => element.scrollIntoView({ block: "center" }));
  const a = await from.boundingBox();
  const b = await to.boundingBox();
  await page.mouse.move(a.x + a.width / 2, a.y + a.height / 2);
  await page.mouse.down();
  await page.mouse.move(a.x + a.width / 2 + 10, a.y + a.height / 2 + 4, { steps: 3 });
  await page.mouse.move(b.x + b.width / 2, b.y + b.height / 2, { steps: 12 });
  await pause(150);
  await page.screenshot({ path: `${output}/trascinamento-in-corso.png` });
  await page.mouse.up();
  await pause(500);
};
const expectVisible = async (selector) => {
  if (!(await page.$(selector))) throw new Error(`atteso ${selector}`);
};
const step = async (name, action) => {
  try {
    await action();
    await pause(300);
    await page.screenshot({ path: `${output}/${name}.png` });
    const frame = await page.$eval(".app-frame", (element) => element.className).catch(() => "-");
    console.log(`ok   ${name}   [${frame}]`);
  } catch (error) {
    failures.push(`${name}: ${error.message}`);
    console.log(`FAIL ${name}: ${error.message}`);
    await page.screenshot({ path: `${output}/${name}-errore.png` }).catch(() => undefined);
    await page.keyboard.press("Escape").catch(() => undefined);
  }
};
const countAll = (selector) => page.$$eval(selector, (elements) => elements.length);
const openNote = async () => {
  await clickText(".navigation-item", "Tutte le note");
  await pause(300);
  await page.click(".note-list-item");
  await pause(400);
};

try {
  await page.goto(harness, { waitUntil: "load" });
  await pause(1200);

  await step("home", async () => expectVisible(".home-grid"));
  await step("sezioni-barra-laterale-comprimibili", async () => {
    const sections = ["navigation", "recent", "spaces", "notebooks", "tags"];
    for (const section of sections) {
      const toggle = await page.$(`[data-sidebar-section="${section}"]`);
      if (!toggle) throw new Error(`intestazione non trovata: ${section}`);
      const content = await page.$(`#sidebar-section-${section}`);
      if (!content) throw new Error(`contenuto non trovato: ${section}`);
      await toggle.click();
      const collapsed = await toggle.evaluate((button) => button.getAttribute("aria-expanded") === "false");
      const hidden = await content.evaluate((element) => element.hidden);
      if (!collapsed || !hidden) throw new Error(`sezione non compressa: ${section}`);
      if (section === "navigation") {
        await pause(400);
        const saved = await page.evaluate(() => window.__UI_PREFERENCES__?.collapsedSidebarSections ?? []);
        if (!saved.includes("navigation")) throw new Error(`stato non salvato: ${JSON.stringify(saved)}`);
      }
      await toggle.click();
      const expanded = await toggle.evaluate((button) => button.getAttribute("aria-expanded") === "true");
      const visible = await content.evaluate((element) => !element.hidden);
      if (!expanded || !visible) throw new Error(`sezione non espansa: ${section}`);
    }
  });
  await step("menu-file", async () => {
    await clickText(".menu-bar-item", "File");
    await expectVisible(".menu-list");
  });
  await step("nuova-nota-da-pagina-web", async () => {
    await page.keyboard.press("Escape");
    await page.evaluate(() => {
      window.__CLIPBOARD__ = "https://example.com/articolo";
      window.__SMOKE_LOG__.length = 0;
    });
    await clickText(".menu-bar-item", "File");
    await clickText(".menu-item", "Nuova nota da pagina web");
    await pause(300);
    // L'indirizzo negli appunti viene proposto.
    const proposed = await page.$eval(".planner-dialog input", (input) => input.value);
    if (proposed !== "https://example.com/articolo") throw new Error(`indirizzo proposto: ${proposed}`);
    await clickText(".planner-dialog .dialog-submit-button", "Importa");
    await pause(300);
    const log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    if (!log.includes("web_page:https://example.com/articolo")) throw new Error(`pagina non richiesta: ${log}`);
  });
  await step("menu-visualizza-tema", async () => {
    await page.keyboard.press("Escape");
    await clickText(".menu-bar-item", "Visualizza");
    await hover(".menu-item", "Tema");
    await clickText(".menu-item", "Scuro");
    const theme = await page.evaluate(() => document.documentElement.dataset.theme);
    if (theme !== "dark") throw new Error(`tema non applicato: ${theme}`);
  });
  await step("apri-nota", async () => {
    await openNote();
    await expectVisible(".note-editor");
    await expectVisible(".editor-toolbar");
  });
  await step("esporta-pdf-senza-stampa", async () => {
    await page.evaluate(() => {
      window.__SMOKE_LOG__.length = 0;
    });
    await clickText(".menu-bar-item", "File");
    await clickText(".menu-item", "Esporta nota come PDF");
    await pause(200);
    const log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    if (!log.includes("export_note_pdf")) throw new Error("export_note_pdf non chiamato");
    if (log.includes("print_window")) throw new Error("l'esportazione PDF apre ancora la stampa");
  });
  await step("titolo-aggiornato-nella-lista", async () => {
    const listTitle = () =>
      page.$eval(".note-list-item.active .note-item-title", (element) => element.textContent ?? "");
    await page.click(".title-input");
    await page.keyboard.press("End");
    await page.keyboard.type(" bis");
    await pause(1100);
    if (!(await listTitle()).endsWith(" bis")) {
      throw new Error(`la lista mostra ancora il titolo vecchio: «${await listTitle()}»`);
    }
    // Titolo originale ripristinato per i passi successivi.
    for (let index = 0; index < 4; index += 1) await page.keyboard.press("Backspace");
    await pause(1100);
    if ((await listTitle()).endsWith(" bis")) throw new Error("titolo non ripristinato");
  });
  await step("tag-nella-barra-in-basso", async () => {
    await page.click(".tag-input");
    await page.keyboard.type("imp");
    await pause(200);
    await expectVisible(".tag-suggestion.highlighted");
    await page.keyboard.press("Enter");
    await page.keyboard.type("nuovo-tag");
    await page.keyboard.press("Enter");
    await pause(300);
    const chips = await page.$$eval(".tag-chip", (items) => items.map((item) => item.textContent?.trim()));
    if (chips.join(",") !== "importante,nuovo-tag") throw new Error(`tag mostrati: ${chips}`);
    await page.click('.tag-chip-remove[aria-label="Togli il tag importante"]');
    await pause(200);
    const left = await page.$$eval(".tag-chip", (items) => items.length);
    if (left !== 1) throw new Error(`tag rimasti: ${left}`);
  });
  await step("recenti-stabili", async () => {
    const order = () =>
      page.$$eval(".recent-note .organization-name", (items) => items.map((item) => item.textContent?.trim()));
    const before = await order();
    if (before.length < 2) throw new Error(`recenti: ${before}`);
    // La nota più in basso, aperta, deve restare al suo posto.
    await clickText(".recent-note", before[before.length - 1]);
    await pause(600);
    const after = await order();
    if (after.join("|") !== before.join("|")) throw new Error(`ordine cambiato: ${before} → ${after}`);
    // I passaggi successivi lavorano sulla prima nota.
    await clickText(".recent-note", before[0]);
    await pause(500);
  });
  await step("immagine-nel-testo-e-ocr", async () => {
    await clickText(".attachment-image-actions .text-button", "Inserisci nel testo");
    await pause(500);
    const loaded = await page.$eval(".note-editor .note-image img", (image) => image.src.startsWith("blob:") && image.naturalWidth > 0);
    if (!loaded) throw new Error("immagine non caricata nel testo");
    await clickText(".attachment-image-actions .text-button", "Leggi il testo");
    await pause(300);
    await clickText(".attachment-ocr-text summary", "Testo letto");
    const text = await page.$eval(".attachment-ocr-text pre", (element) => element.textContent);
    if (text !== "Totale 37,50") throw new Error(`testo letto: ${text}`);
  });
  await step("testo-del-pdf", async () => {
    const pdfRow = async () => {
      for (const row of await page.$$(".attachment-list li")) {
        if ((await row.evaluate((element) => element.textContent ?? "")).includes("contratto.pdf")) return row;
      }
      throw new Error("PDF non elencato");
    };
    let row = await pdfRow();
    const labels = await row.$$eval(".attachment-image-actions .text-button", (buttons) => buttons.map((button) => button.textContent));
    if (labels.join("|") !== "Leggi le pagine scansionate") throw new Error(`azioni del PDF: ${labels}`);
    const summary = await row.$eval(".attachment-ocr-text summary", (element) => element.textContent);
    if (!summary.includes("pagine scansionate non ancora")) throw new Error(`riepilogo del PDF: ${summary}`);
    await (await row.$(".attachment-image-actions .text-button")).click();
    await pause(300);
    row = await pdfRow();
    const read = await row.$eval(".attachment-ocr-text summary", (element) => element.textContent);
    if (!read.includes("PDF + modello-finto")) throw new Error(`dopo la lettura: ${read}`);
    const button = await row.$eval(".attachment-image-actions .text-button", (element) => element.textContent);
    if (button !== "Rileggi il testo") throw new Error(`pulsante dopo la lettura: ${button}`);
  });
  await step("aggiornamento-modello-ai", async () => {
    const update = {
      model_id: "gemma-4-e2b-vision", name: "Gemma 4 E2B", role: "vision", repo: "ggml-org/gemma-4-E2B-it-GGUF",
      revision: "2a8538c2e2d4687953a86c422c7c623cfd022880", download_bytes: 557368096, curated: true, dismissed: false,
    };
    const status = { check_automatically: true, last_check_at: null, checking: false, updates: [update] };
    await page.evaluate(() => (window.__SMOKE_LOG__.length = 0));
    await page.evaluate((payload) => window.__EMIT__("ai-model-updates", payload), status);
    await expectVisible(".confirm-dialog");
    const text = await page.$eval(".confirm-dialog", (element) => element.textContent ?? "");
    for (const expected of ["Nuova versione di un modello AI", "Gemma 4 E2B", "non è ancora stata provata", "Non ora"]) {
      if (!text.includes(expected)) throw new Error(`richiesta di aggiornamento senza «${expected}»: ${text}`);
    }
    await clickText(".confirm-dialog button", "Non ora");
    await pause(200);
    const log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    if (!log.includes("dismiss:gemma-4-e2b-vision")) throw new Error(`«Non ora» non registrato: ${log}`);
    // La stessa versione non viene chiesta di nuovo.
    await page.evaluate((payload) => window.__EMIT__("ai-model-updates", payload), status);
    await pause(200);
    if (await page.$(".confirm-dialog")) throw new Error("richiesta ripetuta per la stessa versione");
  });
  await step("immagine-ridimensiona-e-annota", async () => {
    const frameWidth = () => page.$eval(".note-editor .note-image-frame", (frame) => Math.round(frame.getBoundingClientRect().width));
    await page.hover(".note-editor .note-image-frame");
    await clickText(".note-image-tools button", "Piccola");
    await pause(200);
    if ((await frameWidth()) !== 240) throw new Error(`larghezza dopo Piccola: ${await frameWidth()}`);
    await page.hover(".note-editor .note-image-frame");
    const handle = await (await page.$(".note-image-resize")).boundingBox();
    await page.mouse.move(handle.x + handle.width / 2, handle.y + handle.height / 2);
    await page.mouse.down();
    await page.mouse.move(handle.x + 110, handle.y + 10, { steps: 6 });
    await page.mouse.up();
    await pause(200);
    const resized = await frameWidth();
    if (resized < 330 || resized > 370) throw new Error(`larghezza dopo il trascinamento: ${resized}`);

    await page.hover(".note-editor .note-image-frame");
    await clickText(".note-image-tools button", "Annota");
    await pause(500);
    await expectVisible(".annotator .annotator-surface");
    const area = await (await page.$(".annotator-surface")).boundingBox();
    await page.mouse.move(area.x + area.width * 0.2, area.y + area.height * 0.3);
    await page.mouse.down();
    for (const step of [0.3, 0.4, 0.5, 0.6]) {
      await page.mouse.move(area.x + area.width * step, area.y + area.height * (0.3 + step / 4), { steps: 3 });
    }
    await page.mouse.up();
    await page.click('.annotator-tool[aria-label^="Testo"]');
    await page.mouse.click(area.x + area.width * 0.6, area.y + area.height * 0.2);
    await pause(200);
    // Si scrive solo quando il campo della nota ha davvero il focus.
    await page.waitForFunction(() => document.activeElement?.classList.contains("annotator-text-input"), { timeout: 3000 });
    await page.keyboard.type("Scadenza");
    await page.keyboard.press("Enter");
    await pause(200);
    await clickText(".annotator .dialog-submit-button", "Salva annotazioni");
    await pause(400);
    if (await page.$(".annotator")) throw new Error("editor delle annotazioni ancora aperto");
    const overlay = await page.$eval(".note-editor .note-image-annotations", (svg) => ({
      paths: svg.querySelectorAll("path").length,
      text: svg.textContent,
    }));
    if (overlay.paths < 1 || !overlay.text.includes("Scadenza")) throw new Error(`annotazioni nella nota: ${JSON.stringify(overlay)}`);
  });
  await step("colonne-ridimensionabili", async () => {
    const widths = () =>
      page.evaluate(() => ({
        sidebar: Math.round(document.querySelector(".sidebar").getBoundingClientRect().width),
        list: Math.round(document.querySelector(".note-list-panel").getBoundingClientRect().width),
      }));
    const drag = async (selector, dx) => {
      const box = await (await page.$(selector)).boundingBox();
      await page.mouse.move(box.x + box.width / 2, box.y + 200);
      await page.mouse.down();
      await page.mouse.move(box.x + box.width / 2 + dx, box.y + 200, { steps: 8 });
      await page.mouse.up();
      await pause(300);
    };
    const before = await widths();
    await drag(".column-resizer.sidebar-edge", 60);
    await drag(".column-resizer.list-edge", 120);
    const after = await widths();
    if (Math.abs(after.sidebar - before.sidebar - 60) > 3) throw new Error(`barra laterale: ${JSON.stringify([before, after])}`);
    if (Math.abs(after.list - before.list - 120) > 3) throw new Error(`elenco: ${JSON.stringify([before, after])}`);
    const saved = await page.evaluate(() => window.__SMOKE_LOG__.filter((entry) => entry === "set_ui_preferences").length);
    if (saved === 0) throw new Error("larghezze non salvate");
    // Doppio clic: larghezze predefinite.
    for (const selector of [".column-resizer.list-edge", ".column-resizer.sidebar-edge"]) {
      const box = await (await page.$(selector)).boundingBox();
      await page.mouse.click(box.x + box.width / 2, box.y + 200, { count: 2 });
      await pause(300);
    }
    const reset = await widths();
    if (Math.abs(reset.sidebar - before.sidebar) > 3 || Math.abs(reset.list - before.list) > 3) {
      throw new Error(`ripristino: ${JSON.stringify([before, reset])}`);
    }
    await page.mouse.move(1100, 100);
    await pause(200);
    for (const selector of [".column-resizer.sidebar-edge", ".column-resizer.list-edge"]) {
      const resizer = await page.$(selector);
      const idle = await resizer.evaluate((element) => {
        const style = getComputedStyle(element, "::after");
        return { left: style.left, opacity: style.opacity };
      });
      if (idle.opacity !== "0") throw new Error(`${selector}: indicatore visibile senza hover (${idle.opacity})`);
      await resizer.hover();
      await pause(200);
      const hovered = await resizer.evaluate((element) => {
        const style = getComputedStyle(element, "::after");
        return { left: style.left, opacity: style.opacity };
      });
      if (hovered.left !== idle.left) throw new Error(`${selector}: indicatore spostato al passaggio del mouse (${idle.left} → ${hovered.left})`);
      if (Number(hovered.opacity) < 0.65) throw new Error(`${selector}: indicatore non evidenziato (${hovered.opacity})`);
      await page.mouse.move(1100, 100);
      await pause(200);
    }
  });
  await step("menu-nota", async () => {
    await clickText(".menu-bar-item", "Nota");
    await expectVisible(".menu-list");
  });
  await step("inserisci", async () => {
    await page.keyboard.press("Escape");
    await page.click(".toolbar-dropdown");
    await expectVisible(".toolbar-menu .menu-list");
  });
  await step("allineamento-rientro-apice", async () => {
    await page.keyboard.press("Escape");
    const more = async (label) => {
      await page.click('.toolbar-dropdown[aria-label="Altro"]');
      await pause(150);
      await clickText(".menu-item", label);
      await pause(150);
    };
    const count = (selector) => page.$$eval(selector, (elements) => elements.length);
    // Senza le classi, che cambiano con la selezione (es. immagine selezionata).
    const editorHtml = () =>
      page.$eval(".note-editor", (element) => element.innerHTML.replace(/ class="[^"]*"/g, ""));
    const initialHtml = await editorHtml();
    await page.click(".note-editor p");
    await more("Allinea al centro");
    await more("Aumenta rientro");
    if ((await count('.note-editor [style*="text-align: center"][style*="margin-left: 2em"]')) !== 1) {
      throw new Error("paragrafo non centrato o non rientrato");
    }
    // Apice trovato con il campo di ricerca del menu, senza mouse.
    await page.click('.toolbar-dropdown[aria-label="Altro"]');
    await pause(150);
    await page.keyboard.type("tabella");
    await pause(150);
    if ((await count(".toolbar-menu-popup .menu-item")) !== 0) {
      throw new Error("le voci di un sottomenu disattivato non vanno proposte");
    }
    await expectVisible(".toolbar-menu-empty");
    for (let index = 0; index < 7; index += 1) await page.keyboard.press("Backspace");
    await page.keyboard.type("apic");
    await pause(150);
    if ((await count(".toolbar-menu-popup .menu-item")) !== 1) throw new Error("ricerca nel menu non filtrata");
    await page.keyboard.press("Enter");
    await pause(150);
    await page.keyboard.type("2");
    if ((await count(".note-editor sup")) !== 1) throw new Error("apice non applicato");
    await more("Pedice");
    await page.keyboard.type("3");
    if ((await count(".note-editor sub")) !== 1) throw new Error("pedice non applicato");
    if ((await count(".note-editor sup")) !== 1) throw new Error("apice e pedice sovrapposti");
    await expectVisible('.toolbar-button[aria-label="Link…"]');
    // L'allineamento vale anche per il testo nelle celle di una tabella.
    await page.keyboard.press("Enter");
    await page.click(".toolbar-dropdown");
    await pause(150);
    await clickText(".menu-item", "Tabella");
    await pause(200);
    // Il dialog propone 3×3: Invio la inserisce.
    await expectVisible(".table-size-dialog");
    await page.keyboard.press("Enter");
    await pause(200);
    await page.click(".note-editor td");
    await more("Allinea a destra");
    if ((await count('.note-editor td [style*="text-align: right"]')) !== 1) {
      throw new Error("testo della cella non allineato");
    }
    // Ctrl+A in una cella seleziona tutta la tabella (3×3), non la nota.
    await keys("Control", "KeyA");
    await pause(150);
    if ((await count(".note-editor .selectedCell")) !== 9) {
      throw new Error(`celle selezionate: ${await count(".note-editor .selectedCell")}`);
    }
    await more("Allinea al centro");
    if ((await count('.note-editor table [style*="text-align: center"]')) !== 9) {
      throw new Error("allineamento non applicato a tutte le celle selezionate");
    }
    await page.click(".note-editor td");
    await page.click('.toolbar-dropdown[aria-label="Altro"]');
    await pause(150);
    await page.keyboard.type("elimina tab");
    await pause(150);
    await page.keyboard.press("Enter");
    await pause(150);
    if ((await count(".note-editor table")) !== 0) throw new Error("tabella non eliminata dalla ricerca");
    // Tabella 2×4 scelta sulla griglia del dialog.
    await page.click(".toolbar-dropdown");
    await pause(150);
    await clickText(".menu-item", "Tabella");
    await pause(200);
    await page.hover('.table-size-cell[data-cell="2x4"]');
    const summary = await page.$eval(".table-size-summary", (element) => element.textContent ?? "");
    if (!summary.includes("2 righe × 4 colonne")) throw new Error(`riepilogo: ${summary}`);
    await page.screenshot({ path: `${output}/tabella-dialog.png` });
    await page.click('.table-size-cell[data-cell="2x4"]');
    await pause(200);
    const shape = () =>
      page.$eval(".note-editor table", (table) => [...table.rows].map((row) => row.cells.length).join(","));
    if ((await shape()) !== "4,4") throw new Error(`tabella 2×4: ${await shape()}`);
    // Barra della tabella: aggiunge una riga sotto e toglie una colonna.
    await page.click(".note-editor table td");
    await expectVisible(".table-toolbar");
    await page.click('.table-toolbar-button[aria-label="Inserisci riga sotto"]');
    await page.click('.table-toolbar-button[aria-label="Elimina colonna"]');
    await pause(150);
    if ((await shape()) !== "3,3,3") throw new Error(`dopo la barra: ${await shape()}`);
    // Menu contestuale: i comandi della tabella sono in cima.
    const cell = await page.$(".note-editor table td");
    const cellBox = await cell.boundingBox();
    await page.mouse.click(cellBox.x + 10, cellBox.y + cellBox.height / 2, { button: "right" });
    await pause(300);
    const first = await page.$eval(".context-menu-layer .menu-item", (element) => element.textContent ?? "");
    if (!first.includes("Inserisci riga sopra")) throw new Error(`prima voce: ${first}`);
    await clickText(".context-menu-layer .menu-item", "Elimina riga");
    await pause(150);
    if ((await shape()) !== "3,3") throw new Error(`dopo il menu: ${await shape()}`);
    // Ctrl+A seleziona le celle; «Unisci celle» le fonde in una.
    await page.click(".note-editor table td");
    await keys("Control", "KeyA");
    await page.screenshot({ path: `${output}/tabella-barra.png` });
    await page.click('.table-toolbar-button[aria-label="Unisci celle"]');
    await pause(150);
    if ((await shape()) !== "1,0") throw new Error(`dopo l'unione: ${await shape()}`);
    await page.click('.table-toolbar-button[aria-label="Dividi cella"]');
    await pause(150);
    if ((await shape()) !== "3,3") throw new Error(`dopo la divisione: ${await shape()}`);
    await page.click('.table-toolbar-button[aria-label="Elimina tabella"]');
    await pause(150);
    if ((await count(".note-editor table")) !== 0) throw new Error("tabella non eliminata dalla barra");
    if (await page.$(".table-toolbar")) throw new Error("barra della tabella ancora visibile");
    await page.click(".note-editor p");
    // «Rimuovi formattazione» su tutta la nota toglie allineamento e rientro.
    await keys("Control", "KeyA");
    await more("Rimuovi formattazione");
    if ((await count('.note-editor [style*="text-align"], .note-editor [style*="margin-left"]')) !== 0) {
      throw new Error("allineamento o rientro non rimossi");
    }
    // La nota torna com'era per i passi successivi; menu aperto nello screenshot.
    for (let index = 0; index < 60 && (await editorHtml()) !== initialHtml; index += 1) {
      await keys("Control", "KeyZ");
    }
    if ((await editorHtml()) !== initialHtml) {
      throw new Error(`nota non ripristinata con Annulla:\n${initialHtml}\n---\n${await editorHtml()}`);
    }
    await page.click(".note-editor p");
    await page.click('.toolbar-dropdown[aria-label="Altro"]');
  });
  await step("comandi-rapidi", async () => {
    await page.keyboard.press("Escape");
    await page.click(".note-editor");
    await page.keyboard.press("End");
    await page.keyboard.press("Enter");
    await page.keyboard.type("/");
    await pause(300);
    await expectVisible(".slash-menu");
    await page.keyboard.press("Escape");
  });
  await step("testo-cifrato", async () => {
    await page.click(".note-editor");
    await page.keyboard.press("End");
    await page.keyboard.press("Enter");
    await page.keyboard.type("PIN 4321");
    await keys("Shift", "Home");
    await keys("Control", "Shift", "KeyX");
    await pause(300);
    const initial = await page.$eval(".secret-dialog textarea", (area) => area.value);
    if (initial !== "PIN 4321") throw new Error(`testo selezionato non proposto: «${initial}»`);
    await expectVisible(".secret-dialog .checkbox-field input:checked");
    const fields = await page.$$(".secret-dialog input[type=password]");
    await fields[0].type("password segreta");
    await fields[1].type("password segreta");
    await page.screenshot({ path: `${output}/testo-cifrato-crea.png` });
    await page.click(".secret-dialog .dialog-submit-button");
    await pause(500);
    if (await page.$(".secret-dialog")) throw new Error("dialog di cifratura ancora aperto");
    const text = await page.$eval(".note-editor", (editor) => editor.textContent ?? "");
    if (text.includes("PIN 4321")) throw new Error("il testo in chiaro è rimasto nella nota");
    await expectVisible(".note-editor .note-secret");
    const log = await page.evaluate(() => window.__SMOKE_LOG__.join(" "));
    // La nota con il testo cifrato viene salvata prima di eliminare la cronologia.
    const saved = log.lastIndexOf("update_note");
    const cleared = log.lastIndexOf("delete_note_revisions");
    if (cleared < 0 || saved < 0 || saved > cleared) throw new Error("cronologia non eliminata dopo il salvataggio");

    await page.click(".note-editor .note-secret-button");
    await pause(300);
    const password = await page.$(".secret-dialog input[type=password]");
    await password.type("sbagliata");
    await page.click(".secret-dialog .dialog-submit-button");
    await pause(300);
    const error = await page.$eval(".secret-dialog .dialog-error", (element) => element.textContent ?? "");
    if (!error.includes("Password errata")) throw new Error(`errore inatteso: «${error}»`);
    await password.click({ count: 3 });
    await page.keyboard.press("Backspace");
    await password.type("password segreta");
    await page.click(".secret-dialog .dialog-submit-button");
    await pause(300);
    const revealed = await page.$eval(".secret-dialog textarea", (area) => area.value);
    if (revealed !== "PIN 4321") throw new Error(`testo decifrato inatteso: «${revealed}»`);
    await page.screenshot({ path: `${output}/testo-cifrato-aperto.png` });
    await page.keyboard.press("Escape");
    await pause(200);
    if (await page.$(".secret-dialog")) throw new Error("dialog non chiuso con Esc");
  });
  await step("trova-sostituisci", async () => {
    await keys("Control", "KeyH");
    await page.keyboard.type("giorno");
    await pause(200);
    await expectVisible(".search-match.current");
  });
  await step("menu-contestuale", async () => {
    await page.keyboard.press("Escape");
    const item = await page.$(".note-list-item");
    const box = await item.boundingBox();
    await page.mouse.click(box.x + 40, box.y + 20, { button: "right" });
    await pause(400);
    await expectVisible(".context-menu-layer .menu-list");
  });
  // Tasto destro nei vari moduli: menu dell'app, mai quello della webview.
  const rightClick = async (selector, text) => {
    await page.keyboard.press("Escape");
    await pause(150);
    for (const handle of await page.$$(selector)) {
      const value = await handle.evaluate((element) => element.textContent ?? "");
      if (text === undefined || value.includes(text)) {
        const box = await handle.boundingBox();
        await page.mouse.click(box.x + Math.min(30, box.width / 2), box.y + box.height / 2, { button: "right" });
        await pause(300);
        return;
      }
    }
    throw new Error(`elemento non trovato: ${selector} «${text}»`);
  };
  const menuLabels = () =>
    page.$$eval(".context-menu-layer .menu-item", (items) => items.map((item) => item.textContent?.trim() ?? ""));
  const expectMenu = async (...labels) => {
    const found = await menuLabels();
    for (const label of labels) {
      if (!found.some((entry) => entry.includes(label))) throw new Error(`voce «${label}» assente: ${found.join(" | ")}`);
    }
  };
  await step("tasto-destro-cestino", async () => {
    await rightClick(".navigation-item", "Cestino");
    await expectMenu("Apri", "Apri in una nuova scheda", "Svuota cestino");
  });
  await step("tasto-destro-taccuino", async () => {
    await rightClick(".organization-entry .navigation-item", "Progetti");
    await expectMenu("Nuova nota in questo taccuino", "Rinomina", "Elimina");
  });
  await step("tasto-destro-tag-e-sezione", async () => {
    await rightClick(".sidebar-section-heading", "TAG");
    await expectMenu("Crea tag", "Comprimi");
  });
  await step("tasto-destro-scheda", async () => {
    await rightClick(".tab");
    await expectMenu("Nuova scheda", "Duplica scheda", "Chiudi le altre schede");
  });
  await step("tasto-destro-editor", async () => {
    await rightClick(".note-editor p");
    await expectMenu("Taglia", "Copia", "Incolla", "Seleziona tutto", "Testo cifrato", "Trova e sostituisci");
    // Una voce esegue l'azione e chiude il menu.
    await clickText(".context-menu-layer .menu-item", "Seleziona tutto");
    await pause(200);
    if (await page.$(".context-menu-layer")) throw new Error("menu non chiuso dopo l'azione");
    const selected = await page.evaluate(() => window.getSelection()?.toString().length ?? 0);
    if (selected === 0) throw new Error("Seleziona tutto non ha selezionato il testo");
  });
  await step("tasto-destro-campo-di-testo", async () => {
    await rightClick(".search-field input");
    await expectMenu("Taglia", "Copia", "Incolla", "Seleziona tutto");
    await page.keyboard.press("Escape");
  });
  await step("info-nota", async () => {
    await page.keyboard.press("Escape");
    await keys("Control", "Shift", "KeyI");
    await expectVisible(".info-grid");
  });
  await step("modifica-tag", async () => {
    await page.keyboard.press("Escape");
    await clickText(".menu-bar-item", "Nota");
    await clickText(".menu-item", "Modifica tag");
    await expectVisible(".picker-list");
  });
  await step("sposta-in", async () => {
    await page.keyboard.press("Escape");
    await clickText(".menu-bar-item", "Nota");
    await clickText(".menu-item", "Sposta in");
    await expectVisible(".picker-list");
  });
  // Uno spazio senza taccuini: la nota non può stare direttamente nello
  // spazio, quindi il selettore crea lì un taccuino e ci sposta la nota.
  await step("sposta-in-spazio-vuoto", async () => {
    await clickText(".picker-create", "Personale");
    await pause(300);
    await page.keyboard.type("Viaggi");
    await page.keyboard.press("Enter");
    await pause(500);
    const breadcrumb = await page.$eval(".breadcrumb-notebook", (element) => element.textContent ?? "");
    if (!breadcrumb.includes("Viaggi")) throw new Error(`nota non spostata: «${breadcrumb}»`);
  });
  // Trascinamento dall'elenco alla barra laterale: su un taccuino sposta
  // subito, su uno spazio apre la scelta del taccuino di quello spazio.
  await step("trascina-su-taccuino", async () => {
    await dragTo(".note-list-item.active", '[data-drop="notebook:nb-1"]');
    const breadcrumb = await page.$eval(".breadcrumb-notebook", (element) => element.textContent ?? "");
    if (!breadcrumb.includes("Progetti")) throw new Error(`nota non spostata: «${breadcrumb}»`);
  });
  await step("trascina-su-spazio", async () => {
    await dragTo(".note-list-item.active", '[data-drop="space:sp-2"]');
    await expectVisible(".picker-list");
    const groups = await page.$$eval(".picker-group-heading", (items) => items.map((item) => item.textContent));
    if (groups.length !== 1 || groups[0] !== "Personale") throw new Error(`gruppi: ${groups.join(", ")}`);
    await page.screenshot({ path: `${output}/trascina-su-spazio-dialog.png` });
    await page.keyboard.press("Escape");
  });
  await step("trascina-su-senza-taccuino", async () => {
    await dragTo(".note-list-item.active", '[data-drop="unfiled:"]');
    const breadcrumb = await page.$eval(".breadcrumb-notebook", (element) => element.textContent ?? "");
    if (!breadcrumb.includes("Senza taccuino") && !breadcrumb.includes("Nessun taccuino")) {
      throw new Error(`nota ancora in un taccuino: «${breadcrumb}»`);
    }
  });
  await step("vai-a", async () => {
    await page.keyboard.press("Escape");
    await keys("Control", "KeyQ");
    await page.keyboard.type("spesa");
    await pause(300);
    await expectVisible(".switcher-item");
  });
  await step("impostazioni", async () => {
    await page.keyboard.press("Escape");
    await keys("Control", "Comma");
    await expectVisible(".settings-layout");
  });
  await step("nuova-attivita", async () => {
    await page.keyboard.press("Escape");
    await keys("Alt", "KeyT");
    await pause(400);
    await expectVisible(".task-form");
  });
  await step("attivita-ricorrente", async () => {
    await page.type(".task-form input[maxlength='512']", "Bollette");
    await clickText(".task-form .chip", "Ogni settimana");
    await pause(200);
    await expectVisible(".task-form .repeat-options");
    await page.focus(".task-form .repeat-interval input");
    await page.keyboard.press("ArrowUp");
    await clickText(".task-form .repeat-days .chip", "lun");
    await page.click(".task-form .dialog-submit-button");
    await pause(400);
    const log = await page.evaluate(() => window.__SMOKE_LOG__.filter((entry) => entry.startsWith("create_task:")));
    const input = JSON.parse(log[log.length - 1].slice("create_task:".length));
    if (!input.due_date) throw new Error("scadenza non impostata per la serie");
    const rule = input.recurrence;
    if (rule?.frequency !== "weekly" || rule.interval !== 2 || rule.weekdays?.[0] !== 1) {
      throw new Error(`regola inattesa: ${JSON.stringify(rule)}`);
    }
  });
  await step("schede-e-indietro", async () => {
    await page.keyboard.press("Escape");
    await keys("Alt", "Shift", "KeyT");
    await pause(300);
    const tabs = await page.$$(".tab");
    if (tabs.length < 2) throw new Error("nuova scheda non creata");
    await clickText(".navigation-item", "Modelli");
    await pause(300);
    await page.click('.tab-nav-button[aria-label="Indietro"]');
    await pause(300);
  });
  for (const view of ["Modelli", "File", "Calendario", "Promemoria", "Cestino"]) {
    await step(`vista-${view.toLowerCase()}`, async () => clickText(".navigation-item", view));
  }
  // Dal Cestino ai Modelli: la nota creata dal modello non deve aprirsi in
  // sola lettura come se fosse nel cestino, nemmeno tornando indietro e avanti.
  await step("modello-dal-cestino", async () => {
    await clickText(".navigation-item", "Modelli");
    await pause(300);
    await clickText(".subtle-action.primary-action", "Usa");
    await pause(500);
    const editable = async (where) => {
      const value = await page.$eval(".ProseMirror", (element) => element.getAttribute("contenteditable"));
      if (value !== "true") throw new Error(`nota in sola lettura (${where})`);
    };
    await editable("dopo Usa");
    const selected = await page.$$eval(".navigation-item[aria-current]", (items) =>
      items.map((item) => item.textContent?.trim() ?? ""),
    );
    if (!selected.some((label) => label.includes("Tutte le note"))) throw new Error(`vista selezionata: ${selected}`);
    await page.click('.tab-nav-button[aria-label="Indietro"]');
    await pause(300);
    await page.click('.tab-nav-button[aria-label="Avanti"]');
    await pause(400);
    await editable("dopo Indietro e Avanti");
  });
  await step("concentrazione", async () => {
    await openNote();
    await clickText(".menu-bar-item", "Nota");
    await hover(".menu-item", "Vista della nota");
    await clickText(".menu-item", "Concentrazione");
    await expectVisible(".app-frame.layout-focus");
  });
  await step("ripristina-barra-laterale", async () => {
    await page.click(".sidebar-toggle");
    await pause(300);
    if (await page.$(".app-frame.layout-focus")) throw new Error("ancora in concentrazione");
    const visible = await page.$eval(".sidebar", (element) => getComputedStyle(element).visibility);
    if (visible !== "visible") throw new Error("barra laterale nascosta");
    // Concentrazione e poi un'altra sezione: si torna alla vista normale.
    await clickText(".menu-bar-item", "Nota");
    await hover(".menu-item", "Vista della nota");
    await clickText(".menu-item", "Editor ampliato");
    await clickText(".navigation-item", "Home");
    await pause(300);
    if (await page.$(".app-frame.layout-expanded")) throw new Error("vista ampliata rimasta fuori dalle note");
  });
  await step("scorciatoie", async () => {
    await keys("Control", "Slash");
    await expectVisible(".shortcuts-dialog");
  });
  await step("assistente-chat", async () => {
    await page.keyboard.press("Escape");
    await clickText(".navigation-item", "Assistente AI");
    await page.click(".ai-composer textarea");
    await page.keyboard.type("Quali decisioni abbiamo preso?");
    await page.keyboard.press("Enter");
    await pause(400);
    await expectVisible(".ai-answer .ai-citation");
    await expectVisible(".ai-sources");
  });
  await step("assistente-fonte-attivita", async () => {
    const labels = await page.$$eval(".ai-source-method", (items) => items.map((item) => item.textContent));
    if (!labels.some((label) => label?.includes("attività · per data"))) throw new Error(`etichette: ${labels}`);
    const citations = await page.$$(".ai-answer .ai-citation");
    if (citations.length !== 2) throw new Error(`citazioni: ${citations.length}`);
    await citations[1].click();
    await pause(400);
    await expectVisible("#tasks-title");
    // L'attività citata si apre nel suo dialog.
    await expectVisible('[role="dialog"]');
    await page.keyboard.press("Escape");
    await pause(200);
    await clickText(".navigation-item", "Assistente AI");
    await pause(200);
  });
  await step("assistente-ricerca", async () => {
    await clickText(".segment", "Cerca per significato");
    await page.type('input[type="search"]', "decisioni prese");
    await page.keyboard.press("Enter");
    await pause(300);
    await expectVisible(".ai-result-item");
  });
  await step("assistente-cronologia", async () => {
    await clickText(".segment", "Cronologia");
    await pause(300);
    const prompts = await page.$$eval(".ai-history-prompt", (items) => items.map((item) => item.textContent));
    if (prompts.length !== 2) throw new Error(`voci: ${prompts}`);
    await clickText(".ai-history-summary", "Quali decisioni");
    await clickText(".data-action", "Riprendi la conversazione");
    await pause(300);
    const question = await page.$eval(".ai-question", (element) => element.textContent);
    if (question !== "Quali decisioni abbiamo preso?") throw new Error(`conversazione: ${question}`);
    await expectVisible(".ai-answer .ai-citation");
  });
  await step("ai-modifica-con-anteprima", async () => {
    await openNote();
    await page.click('.toolbar-dropdown[aria-label="Funzioni AI"]');
    await clickText(".menu-item", "Correggi grammatica");
    await pause(400);
    await expectVisible(".ai-result-dialog .ai-output");
    const proposed = await page.$eval(".ai-result-dialog .ai-output", (element) => element.textContent);
    await clickText(".segment", "Originale");
    const original = await page.$eval(".ai-original", (element) => element.textContent);
    if (!original || original === proposed) throw new Error("la vista Originale non mostra il testo di partenza");
    await clickText(".segment", "Confronta");
    await expectVisible(".ai-diff ins");
    await clickText(".dialog-submit-button", "Sostituisci");
    await pause(400);
    const text = await page.$eval(".note-editor", (element) => element.textContent ?? "");
    if (!text.includes("decisioni corrette")) throw new Error(`risultato non applicato: ${text}`);
  });
  await step("ai-richiesta-libera-tabella", async () => {
    await page.click('.toolbar-dropdown[aria-label="Funzioni AI"]');
    await clickText(".menu-item", "Richiesta libera");
    await expectVisible(".ai-instruction-examples");
    await page.click(".planner-dialog textarea");
    await page.keyboard.type("Tabella con voce e importo");
    await page.keyboard.press("Enter");
    await pause(400);
    const action = await page.evaluate(() => window.__AI_ACTION__);
    if (action.kind !== "custom" || action.instruction !== "Tabella con voce e importo") {
      throw new Error(`richiesta inviata: ${JSON.stringify(action)}`);
    }
    // L'anteprima è formattata, non in Markdown grezzo.
    await expectVisible(".ai-result-dialog .ai-rich table th");
    await clickText(".dialog-submit-button", "Sostituisci");
    await pause(400);
    if ((await countAll(".note-editor table tr")) !== 3) throw new Error("tabella non inserita nella nota");
    if ((await countAll(".note-editor h2")) !== 1) throw new Error("titolo del risultato perso");
  });
  await step("ai-tabella-sulle-celle-selezionate", async () => {
    // Le celle selezionate valgono come l'intera tabella.
    await page.click(".note-editor table td");
    await keys("Control", "a");
    await page.click('.toolbar-dropdown[aria-label="Funzioni AI"]');
    await clickText(".menu-item", "Crea tabella");
    await pause(400);
    const sent = await page.evaluate(() => window.__AI_DOCUMENT__.content.map((node) => node.type).join(","));
    if (sent !== "table") throw new Error(`contenuto inviato: ${sent}`);
    await clickText(".dialog-submit-button", "Sostituisci la selezione");
    await pause(400);
    if ((await countAll(".note-editor table")) !== 1) throw new Error("tabella duplicata o annidata");
  });
  await step("ai-selezione-nella-riga", async () => {
    await clickText(".note-list-item", "Lista della spesa");
    await pause(400);
    await page.click(".note-editor p");
    // Seleziona «Pane» dal DOM: i tasti rapidi possono saltarne una lettera.
    await page.evaluate(() => {
      const text = document.querySelector(".note-editor p").firstChild;
      window.getSelection().setBaseAndExtent(text, 0, text, 4);
    });
    await pause(200);
    await page.click('.toolbar-dropdown[aria-label="Funzioni AI"]');
    await clickText(".menu-item", "Correggi grammatica");
    await pause(400);
    await clickText(".dialog-submit-button", "Sostituisci la selezione");
    await pause(400);
    const paragraphs = await page.$$eval(".note-editor p", (items) => items.map((item) => item.textContent));
    if (paragraphs[0] !== "Ordine del giorno e decisioni corrette. latte uova") {
      throw new Error(`paragrafo spezzato: ${JSON.stringify(paragraphs)}`);
    }
    await openNote();
  });
  await step("ai-testo-lungo-a-parti", async () => {
    await clickText(".note-list-item", "Lista della spesa");
    await pause(300);
    // Un testo lungo quanto una riunione, oltre una sola richiesta.
    await page.evaluate(() => {
      window.__AI_LONG_TEXT__ = "Intervento della riunione.\n\n".repeat(400);
    });
    await page.click('.toolbar-dropdown[aria-label="Funzioni AI"]');
    await clickText(".menu-item", "Richiesta libera");
    await pause(300);
    await expectVisible(".ai-long-text-choice");
    await page.click(".planner-dialog textarea");
    await page.keyboard.type("Elenca le decisioni");
    await page.keyboard.press("Enter");
    await pause(400);
    const progress = await page.$eval(".ai-part-progress", (element) => element.textContent);
    if (progress !== "Elaborazione della parte 1 di 2…") throw new Error(`avanzamento: ${progress}`);
    await pause(800);
    if (!(await page.evaluate(() => window.__AI_ACTION__.combine))) throw new Error("risultato unico non richiesto");
    if (await page.$(".ai-part-progress")) throw new Error("avanzamento ancora visibile");
    await clickText(".planner-dialog .dialog-cancel-button", "Scarta");
    await page.evaluate(() => delete window.__AI_LONG_TEXT__);
    await openNote();
  });
  await step("assistente-tabella-in-nota", async () => {
    await clickText(".navigation-item", "Assistente AI");
    await page.click(".ai-composer textarea");
    await page.keyboard.type("Fammi una tabella delle cose da fare");
    await page.keyboard.press("Enter");
    await pause(500);
    await expectVisible(".ai-answer .ai-rich td .ai-citation");
    const buttons = await page.$$(".ai-answer .ai-inline-actions .data-action");
    await buttons[buttons.length - 2].click();
    await pause(600);
    await expectVisible(".note-editor table th");
    const text = await page.$eval(".note-editor", (element) => element.textContent ?? "");
    if (!text.includes("Fonti: [2] Inviare il verbale")) throw new Error(`fonti assenti: ${text}`);
    await openNote();
  });
  await step("ai-suggerisci-tag", async () => {
    await clickText(".menu-bar-item", "Strumenti");
    await hover(".menu-item", "AI sulla nota");
    await clickText(".menu-item", "Suggerisci tag");
    await pause(400);
    await expectVisible(".ai-suggestions");
    await clickText(".dialog-submit-button", "Aggiungi i tag scelti");
    await pause(300);
    if (await page.$(".ai-suggestions")) throw new Error("dialog dei tag ancora aperto");
  });
  await step("cronologia-confronta-versioni", async () => {
    await clickText(".menu-bar-item", "Nota");
    await clickText(".menu-item", "Informazioni");
    await pause(300);
    await clickText(".organization-dialog-actions .dialog-cancel-button", "Cronologia");
    await pause(400);
    await clickText(".history-dialog .segment", "Differenze");
    await expectVisible(".history-preview .ai-diff ins");
    await clickText(".history-dialog .segment", "Spiegazione AI");
    await clickText(".history-preview .text-button", "Spiega le differenze");
    await pause(400);
    const text = await page.$eval(".history-ai-output", (element) => element.textContent ?? "");
    if (!text.includes("decisioni corrette")) throw new Error(`spiegazione assente: ${text}`);
    await expectVisible(".history-dialog .ai-provenance");
    await clickText(".history-dialog .dialog-cancel-button", "Chiudi");
    await pause(200);
    if (await page.$(".history-dialog")) throw new Error("cronologia ancora aperta");
  });
  await step("calendario-eventi-nella-cella", async () => {
    await clickText(".navigation-item", "Calendario");
    await pause(400);
    const overflow = await page.evaluate(() => {
      const problems = [];
      for (const item of document.querySelectorAll(".calendar-grid .calendar-item")) {
        const day = item.closest(".calendar-day").getBoundingClientRect();
        const box = item.getBoundingClientRect();
        if (box.left < day.left - 1 || box.right > day.right + 1) problems.push(item.textContent);
      }
      const grid = document.querySelector(".calendar-grid");
      if (grid.scrollWidth > grid.clientWidth + 1) problems.push(`griglia ${grid.scrollWidth} > ${grid.clientWidth}`);
      // Un giorno con più eventi allunga la settimana invece di sovrapporsi
      // a quella successiva.
      const weeks = [...document.querySelectorAll(".calendar-week")];
      weeks.forEach((week, index) => {
        const bottom = Math.max(...[...week.children].map((day) => day.getBoundingClientRect().bottom));
        const next = weeks[index + 1]?.getBoundingClientRect().top ?? Infinity;
        if (bottom > next + 1) problems.push(`settimana ${index + 1} sovrapposta di ${Math.round(bottom - next)}px`);
      });
      return problems;
    });
    if (overflow.length > 0) throw new Error(`eventi fuori dalla cella: ${overflow.join(" | ")}`);
  });
  await step("calendario-griglia-oraria", async () => {
    await clickText(".calendar-controls .segment", "Settimana");
    await pause(300);
    if ((await page.$$(".time-grid-column")).length !== 7) throw new Error("la settimana non ha 7 colonne");
    // Gli eventi con orario restano dentro la colonna del loro giorno.
    const outside = await page.evaluate(() =>
      [...document.querySelectorAll(".time-grid-event")]
        .filter((item) => {
          const column = item.closest(".time-grid-column").getBoundingClientRect();
          const box = item.getBoundingClientRect();
          return box.left < column.left - 1 || box.right > column.right + 1;
        })
        .map((item) => item.textContent),
    );
    if (outside.length > 0) throw new Error(`eventi fuori dalla colonna: ${outside.join(" | ")}`);
    await page.screenshot({ path: `${output}/calendario-settimana.png` });
    await clickText(".calendar-controls .segment", "Giorno");
    await pause(300);
    if ((await page.$$(".time-grid-column")).length !== 1) throw new Error("la vista giorno non ha una colonna");
    // Clic su uno spazio vuoto alle 10:40 circa: evento proposto 10:30-11:00.
    const point = await page.$eval(".time-grid-column", (column) => {
      const box = column.getBoundingClientRect();
      const hour = box.height / 24;
      // Lontano dal bordo destro, dove può comparire la barra di scorrimento.
      return { x: box.left + box.width * 0.6, y: box.top + hour * (10 + 40 / 60) };
    });
    await page.mouse.click(point.x, point.y);
    await pause(300);
    const times = await page.$$eval(".planner-dialog .datetime-field", (fields) =>
      fields.map((field) => [...field.querySelectorAll("select")].map((select) => select.value).join(":")),
    );
    if (times.join(" ") !== "10:30 11:00") throw new Error(`orari proposti: ${times.join(" ")}`);
    await page.keyboard.press("Escape");
    await pause(200);
    await clickText(".calendar-controls .segment", "Mese");
    await pause(300);
    await expectVisible(".calendar-grid.month");
  });
  await step("calendario-esterno", async () => {
    await clickText(".navigation-item", "Calendario");
    await pause(400);
    const color = await page.$eval(".calendar-item.external", (element) => element.style.getPropertyValue("--event-color"));
    if (color !== "#d50000") throw new Error(`colore del calendario non applicato: ${color}`);
    await clickText(".calendar-item.external", "Standup");
    await pause(300);
    if (!(await page.$eval(".event-fields", (element) => element.disabled))) throw new Error("occorrenza ricorrente modificabile");
    await expectVisible(".external-event-origin");
    await clickText(".organization-dialog-actions .dialog-cancel-button", "Chiudi");
    await pause(200);
    await clickText(".calendar-item.external", "Dentista");
    await pause(300);
    const input = await page.$(".planner-dialog .dialog-field input");
    await input.click();
    await keys("Control", "KeyA");
    await input.type("Dentista spostato");
    await clickText(".dialog-submit-button", "Salva");
    await pause(300);
    const updates = await page.evaluate(() => window.__EXTERNAL_UPDATES__ ?? []);
    if (updates.length !== 1 || updates[0].id !== "ext-1" || updates[0].input.title !== "Dentista spostato")
      throw new Error(`modifica non inviata al fornitore: ${JSON.stringify(updates)}`);
    // Nuovo evento: si può scegliere il calendario Google.
    await clickText(".calendar-controls .primary-action", "Nuovo evento");
    await pause(300);
    const options = await page.$$eval(".planner-dialog select option", (items) => items.map((item) => item.textContent));
    if (!options.some((text) => text.includes("anna@example.com"))) throw new Error(`calendari: ${options}`);
    await page.keyboard.press("Escape");
  });
  await step("calendario-evento-ricorrente", async () => {
    await page.keyboard.press("Escape");
    await clickText(".navigation-item", "Calendario");
    await pause(400);
    await clickText(".calendar-controls .segment", "Settimana");
    await pause(300);
    // L'occorrenza ha il simbolo della ripetizione.
    await expectVisible(".time-grid-event .event-repeat");
    await clickText(".time-grid-event", "Palestra");
    await pause(300);
    const weekly = await page.$$eval(".planner-dialog .chip", (chips) =>
      chips.filter((chip) => chip.getAttribute("aria-pressed") === "true").map((chip) => chip.textContent),
    );
    if (!weekly.includes("Ogni settimana")) throw new Error(`ripetizione mostrata: ${weekly}`);
    // Eliminare un'occorrenza chiede cosa eliminare.
    await page.evaluate(() => {
      window.__SMOKE_LOG__.length = 0;
    });
    await clickText(".planner-dialog .dialog-cancel-button", "Sposta nel cestino");
    await expectVisible(".occurrence-scope");
    await clickText(".occurrence-scope button", "Solo questa occorrenza");
    await pause(300);
    let log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    if (!log.includes("skip_event_occurrence")) throw new Error(`occorrenza non tolta: ${log}`);
    if (log.includes("move_item_to_trash")) throw new Error("serie spostata nel cestino");
    // Nuovo evento ricorrente.
    await clickText(".calendar-controls .primary-action", "Nuovo evento");
    await pause(300);
    await page.type(".planner-dialog input[maxlength='512']", "Corso di inglese");
    await clickText(".planner-dialog .chip", "Ogni settimana");
    await page.screenshot({ path: `${output}/evento-ricorrente.png` });
    await clickText(".planner-dialog .dialog-submit-button", "Salva");
    await pause(300);
    log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    if (!log.includes('create_event:{"frequency":"weekly"')) throw new Error(`regola non inviata: ${log}`);
    await clickText(".calendar-controls .segment", "Mese");
    await pause(200);
  });
  await step("impostazioni-calendari-esterni", async () => {
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Integrazioni");
    await pause(300);
    await expectVisible(".calendar-account");
    const text = await page.$eval(".calendar-integrations", (element) => element.textContent ?? "");
    if (!text.includes("anna@example.com") || !text.includes("sola lettura")) throw new Error("account non mostrato");
    const disabled = await page.$$eval(".calendar-integrations .data-action.primary", (buttons) =>
      buttons.map((button) => [button.textContent, button.disabled]),
    );
    if (!disabled.some(([label, off]) => label.includes("Outlook") && off)) throw new Error("Microsoft senza ID attivo");
    await clickText(".calendar-account-calendars .checkbox-field", "Festività");
    await pause(200);
    await page.keyboard.press("Escape");
  });
  await step("calendari-registrazione-inclusa", async () => {
    await page.evaluate(() => (window.__CALENDAR_BUILTIN__ = true));
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Integrazioni");
    await pause(300);
    const advancedOpen = await page.$eval(".calendar-advanced", (element) => element.open);
    if (advancedOpen) throw new Error("opzioni avanzate aperte con la registrazione inclusa");
    const buttons = await page.$$eval(".calendar-integrations .data-action.primary", (items) =>
      items.map((button) => [button.textContent, button.disabled]),
    );
    if (buttons.some(([, off]) => off)) throw new Error(`pulsanti disattivati: ${JSON.stringify(buttons)}`);
    await page.evaluate(() => (window.__CALENDAR_BUILTIN__ = false));
    await page.keyboard.press("Escape");
  });
  await step("calendari-ical", async () => {
    await clickText(".navigation-item", "Calendario");
    await pause(400);
    const color = await page.$$eval(".calendar-item.external", (items) =>
      items.filter((item) => item.textContent.includes("Partita")).map((item) => item.style.getPropertyValue("--event-color")),
    );
    if (color[0] !== "#43a047") throw new Error(`colore iCal: ${color}`);
    await clickText(".calendar-item.external", "Partita");
    await pause(300);
    const dialog = await page.$eval(".planner-dialog", (element) => element.textContent ?? "");
    if (!dialog.includes("Calcio") || !dialog.includes("sola lettura")) throw new Error("origine iCal non mostrata");
    if (!(await page.$eval(".event-fields", (element) => element.disabled))) throw new Error("evento iCal modificabile");
    await clickText(".organization-dialog-actions .dialog-cancel-button", "Chiudi");
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Integrazioni");
    await pause(300);
    const url = await page.$(".ics-add input[type=url]");
    await url.type("http://example.com/calendario.ics");
    await clickText(".ics-add .data-action.primary", "Aggiungi calendario");
    await pause(300);
    await expectVisible(".ics-subscriptions .dialog-error");
    await url.click();
    await keys("Control", "KeyA");
    await url.type("https://calendar.google.com/calendar/ical/it.italian%23holiday%40group.v.calendar.google.com/public/basic.ics");
    await clickText(".ics-add .data-action.primary", "Aggiungi calendario");
    await pause(300);
    const text = await page.$eval(".ics-subscriptions", (element) => element.textContent ?? "");
    if (!text.includes("Festività") || !text.includes("12 eventi")) throw new Error(`abbonamento non aggiunto: ${text}`);
    await page.click('.planner-dialog button[aria-label="Chiudi"]');
    await pause(200);
  });
  await step("calendari-nascosti-senza-registrazione", async () => {
    await page.evaluate(() => (window.__CALENDAR_NONE__ = true));
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Integrazioni");
    await pause(300);
    if (await page.$(".calendar-integrations, .calendar-advanced")) throw new Error("sezione calendari mostrata senza registrazioni");
    await expectVisible(".integration-snippet");
    await page.evaluate(() => (window.__CALENDAR_NONE__ = false));
    await page.keyboard.press("Escape");
  });
  await step("sincronizzazione", async () => {
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Sincronizzazione");
    await pause(300);
    // Prima configurazione: Dropbox proposto per primo.
    const selected = await page.$eval(".sync-transport .segment.selected", (element) => element.textContent ?? "");
    if (selected !== "Dropbox") throw new Error(`destinazione iniziale: ${selected}`);
    await clickText(".sync-transport .segment", "Cartella sincronizzata");
    await pause(200);
    await clickText(".sync-settings .data-action", "Scegli");
    await pause(200);
    const folder = await page.$eval(".sync-folder-row:not(.sync-name-row) input", (element) => element.value);
    if (folder !== "/home/test/Nextcloud") throw new Error(`cartella: ${folder}`);
    // Senza nome si usa il nome host, mostrato come suggerimento.
    const hint = await page.$eval(".sync-settings", (element) => element.textContent ?? "");
    if (!hint.includes("«postazione-prova»")) throw new Error(`nome automatico non indicato: ${hint}`);
    const name = await page.$('.sync-settings input[placeholder="postazione-prova"]');
    await name.type("Fisso");
    await clickText(".sync-settings .data-action.primary", "Attiva");
    await pause(200);
    await expectVisible(".confirm-dialog");
    await clickText(".confirm-dialog .dialog-submit-button", "Attiva");
    await pause(400);
    const text = await page.$eval(".sync-settings", (element) => element.textContent ?? "");
    for (const expected of ["Ultima sincronizzazione", "Portatile", "Modifiche contemporanee", "Riunione di lunedì"]) {
      if (!text.includes(expected)) throw new Error(`manca «${expected}»: ${text}`);
    }
    await clickText(".sync-conflicts .text-button", "Ho controllato");
    await pause(300);
    if (await page.$(".sync-conflicts")) throw new Error("conflitto non chiuso");
    // Un dispositivo non più usato si toglie dall'elenco.
    await clickText(".sync-devices .text-button", "Rimuovi dall'elenco");
    await pause(200);
    await clickText(".confirm-dialog .dialog-submit-button", "Rimuovi dall'elenco");
    await pause(300);
    const devices = await page.$eval(".sync-devices", (element) => element.textContent ?? "");
    if (devices.includes("Portatile") || !devices.includes("Questo dispositivo")) throw new Error(`elenco: ${devices}`);
    await page.click('.planner-dialog button[aria-label="Chiudi"]');
    await pause(300);
    await openNote();
    await pause(300);
    const indicator = await page.$eval(".sync-indicator", (element) => element.textContent ?? "").catch(() => "");
    if (!indicator.includes("Sincronizzato")) throw new Error(`indicatore: ${indicator}`);
  });
  await step("sincronizzazione-cifrata", async () => {
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Sincronizzazione");
    await pause(300);
    await clickText(".sync-settings .data-action", "Cifra la sincronizzazione");
    await pause(200);
    const fields = await page.$$(".sync-passphrase-form input[type=password]");
    if (fields.length !== 2) throw new Error(`campi passphrase: ${fields.length}`);
    await fields[0].type("corta");
    await pause(100);
    const hint = await page.$eval(".sync-passphrase-form", (element) => element.textContent ?? "");
    if (!hint.includes("Almeno 12 caratteri")) throw new Error(`avviso lunghezza: ${hint}`);
    await fields[0].type(" ma ora abbastanza");
    await fields[1].type("corta ma ora abbastanza");
    await pause(100);
    await clickText(".sync-passphrase-form .data-action.primary", "Cifra");
    await pause(300);
    let text = await page.$eval(".sync-settings", (element) => element.textContent ?? "");
    if (!text.includes("La libreria è cifrata")) throw new Error(`stato cifratura: ${text}`);
    let log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    if (!log.includes("sync_encrypt:23")) throw new Error(`passphrase non inviata: ${log}`);
    // Su un altro dispositivo: la libreria chiede la passphrase.
    await page.click('.planner-dialog button[aria-label="Chiudi"]');
    await pause(200);
    await page.evaluate(() => window.__setSyncView({ encrypted: false, passphrase_required: true,
      settings: { enabled: true, transport: "folder", folder: "/home/test/Nextcloud", dropbox_account: "", device_name: "Fisso", encrypted: false },
      last_error: "La libreria di sincronizzazione è cifrata" }));
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Sincronizzazione");
    await pause(300);
    await expectVisible(".sync-settings .ai-remote-warning[role=alert]");
    const unlock = await page.$$(".sync-passphrase-form input[type=password]");
    if (unlock.length !== 1) throw new Error(`campi sblocco: ${unlock.length}`);
    await unlock[0].type("passphrase sbagliata");
    await clickText(".sync-passphrase-form .data-action.primary", "Sblocca");
    await pause(300);
    text = await page.$eval(".sync-settings", (element) => element.textContent ?? "");
    if (!text.includes("Passphrase errata")) throw new Error(`errore non mostrato: ${text}`);
    await unlock[0].click();
    await page.keyboard.down("Control");
    await page.keyboard.press("a");
    await page.keyboard.up("Control");
    await page.keyboard.press("Backspace");
    await unlock[0].type("passphrase giusta e lunga");
    await clickText(".sync-passphrase-form .data-action.primary", "Sblocca");
    await pause(300);
    text = await page.$eval(".sync-settings", (element) => element.textContent ?? "");
    if (!text.includes("Libreria sbloccata")) throw new Error(`sblocco: ${text}`);
    await clickText(".sync-settings .data-action", "Cambia passphrase");
    await pause(200);
    const change = await page.$$(".sync-passphrase-form input[type=password]");
    await change[0].type("nuova passphrase lunga");
    await change[1].type("nuova passphrase lunga");
    await clickText(".sync-passphrase-form .data-action.primary", "Cambia passphrase");
    await pause(300);
    log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    if (!log.includes("sync_change:22")) throw new Error(`cambio passphrase: ${log}`);
    await page.click('.planner-dialog button[aria-label="Chiudi"]');
    await pause(200);
  });
  await step("sincronizzazione-avanzamento", async () => {
    // Sincronizzazione in corso, nella fase di invio.
    await page.evaluate(() => window.__setSyncView({ running: true, progress: { phase: "sending", done: 1, total: 4 } }));
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Sincronizzazione");
    await pause(300);
    const text = await page.$eval(".sync-progress", (element) => element.textContent ?? "");
    if (!text.includes("Invio le modifiche: 2 di 4")) throw new Error(`avanzamento: ${text}`);
    const max = await page.$eval(".sync-progress progress", (element) => element.max);
    if (max !== 4) throw new Error(`barra: ${max}`);
    await page.click('.planner-dialog button[aria-label="Chiudi"]');
    await pause(300);
    const sidebar = await page.evaluate(() => document.body.textContent ?? "");
    if (!sidebar.includes("Invio le modifiche: 2 di 4")) throw new Error("avanzamento non mostrato nella barra laterale");
    await page.evaluate(() => window.__setSyncView({ running: false, progress: null }));
  });
  await step("sincronizzazione-dropbox", async () => {
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Sincronizzazione");
    await pause(300);
    await clickText(".sync-transport .segment", "Dropbox");
    await clickText(".sync-settings .data-action.primary", "Collega Dropbox");
    await pause(200);
    await clickText(".confirm-dialog .dialog-submit-button", "Collega Dropbox");
    await pause(400);
    const text = await page.$eval(".sync-settings", (element) => element.textContent ?? "");
    if (!text.includes("Collegato a Dropbox come anna@example.com")) throw new Error(`non collegato: ${text}`);
    // Dopo il collegamento il nome resta modificabile.
    const field = await page.$(".sync-settings .sync-name-row input");
    await field.click();
    await keys("Control", "KeyA");
    await field.type("Studio");
    await clickText(".sync-settings .data-action", "Salva il nome");
    await pause(300);
    const saved = await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_sync_status"));
    if (saved.settings.device_name !== "Studio") throw new Error(`nome: ${saved.settings.device_name}`);
    await clickText(".sync-settings .data-action.destructive", "Scollega Dropbox");
    await pause(200);
    await clickText(".confirm-dialog .dialog-submit-button", "Scollega Dropbox");
    await pause(300);
    await expectVisible(".sync-settings .data-action.primary");
    await page.click('.planner-dialog button[aria-label="Chiudi"]');
    await pause(200);
  });
  await step("aggiornamenti", async () => {
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Aggiornamenti");
    await pause(300);
    const before = await page.$eval(".settings-content", (element) => element.textContent ?? "");
    if (!before.includes("Versione installata: 0.1.0") || !before.includes("è aggiornato"))
      throw new Error(`stato iniziale: ${before}`);
    await clickText(".settings-content .data-action", "Cerca aggiornamenti");
    await pause(300);
    const ready = await page.$eval(".settings-content", (element) => element.textContent ?? "");
    if (!ready.includes("La versione 0.2.0 è pronta") || !ready.includes("assistente con calendario"))
      throw new Error(`aggiornamento non mostrato: ${ready}`);
    await page.keyboard.press("Escape");
    await pause(200);
    const footer = await page.$(".sidebar-footer");
    await footer?.screenshot({ path: "target/ui-smoke/aggiornamento-pronto.png", scrollIntoView: true });
    // Il pulsante nella barra laterale riapre la sezione.
    await clickText(".update-ready-button", "Aggiornamento 0.2.0 pronto");
    await pause(300);
    await clickText(".settings-content .data-action", "Riavvia e aggiorna");
    await pause(300);
    if (!(await page.evaluate(() => window.__UPDATE_INSTALLED__))) throw new Error("installazione non richiesta");
    await page.keyboard.press("Escape");
  });
  await step("impostazioni-integrazioni-mcp", async () => {
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Integrazioni");
    await pause(300);
    const snippet = await page.$eval(".integration-snippet", (element) => element.textContent ?? "");
    if (!snippet.startsWith("claude mcp add greatnote -- /opt/Greatnote/greatnote --mcp --data-dir"))
      throw new Error(`comando inatteso: ${snippet}`);
    await clickText(".integrations-settings .checkbox-field", "Consenti");
    await pause(200);
    const hint = await page.$eval(".integrations-settings", (element) => element.textContent ?? "");
    if (!hint.includes("revocare")) throw new Error("stato attivo non mostrato");
    if (hint.includes("create_note")) throw new Error("strumenti di modifica mostrati senza permesso");
    await clickText(".integrations-settings .checkbox-field", "anche le modifiche");
    await pause(200);
    const tools = await page.$eval(".integrations-settings", (element) => element.textContent ?? "");
    if (!tools.includes("create_note") || !tools.includes("append_to_note"))
      throw new Error("strumenti di modifica non mostrati");
    await expectVisible(".integration-audit-error");
    await clickText(".integrations-settings .checkbox-field", "cestino e riscrittura");
    await pause(200);
    const destructive = await page.$eval(".integrations-settings", (element) => element.textContent ?? "");
    if (!destructive.includes("replace_note")) throw new Error("richieste da confermare non mostrate");
    await page.keyboard.press("Escape");
  });
  await step("registra-riunione", async () => {
    await openNote();
    await clickText(".menu-bar-item", "Nota");
    await clickText(".menu-item", "Registra riunione");
    await pause(400);
    await expectVisible(".meeting-recorder");
    const start = await page.$(".meeting-recorder .data-action.primary");
    if (!(await start.evaluate((button) => button.disabled))) throw new Error("avvio senza consenso dei partecipanti");
    const selects = await page.$$(".meeting-recorder select");
    if (selects.length !== 2) throw new Error(`selettori nel pannello: ${selects.length}`);
    await selects[1].select("it");
    await page.type(".meeting-recorder textarea", "Anna Rossi, VLAN");
    await clickText(".meeting-recorder .checkbox-field", "Ho informato");
    await clickText(".meeting-recorder .data-action.primary", "Avvia la registrazione");
    await pause(1200);
    await expectVisible(".meeting-recorder.live .recording-badge");
    await expectVisible(".editor-footer .recording-badge");
    // Si scrive nella nota mentre registra.
    await page.click(".ProseMirror");
    await clickText(".meeting-recorder .data-action.primary", "Termina e trascrivi");
    await pause(900);
    const editorText = await page.$eval(".ProseMirror", (element) => element.textContent ?? "");
    if (!editorText.includes("Trascrizione della riunione") || !editorText.includes("decidiamo il budget"))
      throw new Error(`trascrizione non inserita: ${editorText}`);
    if (!editorText.includes("[00:22]")) throw new Error(`tempi mancanti: ${editorText}`);
    const panel = await page.$eval(".meeting-recorder", (element) => element.textContent ?? "");
    if (!panel.includes("Trascrizione inserita")) throw new Error(`pannello: ${panel}`);
    if (await page.$(".editor-footer .recording-badge")) throw new Error("indicatore rimasto dopo la registrazione");
    await clickText(".meeting-recorder .data-action", "Elimina l'audio");
    await pause(200);
    await clickText(".confirm-dialog .dialog-submit-button", "Elimina l'audio");
    await pause(300);
    const log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    for (const expected of ["microphone:true", "recording:", "recording_options:it|Anna Rossi, VLAN", "transcribe:rec-1", "delete_recording:rec-1", "microphone:false"])
      if (!log.includes(expected)) throw new Error(`manca ${expected}: ${log}`);
    // Dal menu, con il pannello ancora aperto, si riparte da capo.
    await clickText(".menu-bar-item", "Nota");
    await clickText(".menu-item", "Registra riunione");
    await pause(400);
    const reopened = await page.$eval(".meeting-recorder", (element) => element.textContent ?? "");
    if (!reopened.includes("Avvia la registrazione") || reopened.includes("Trascrizione inserita"))
      throw new Error(`pannello non riaperto: ${reopened}`);
    await page.click('.meeting-recorder button[aria-label="Chiudi"]');
    await pause(200);
    if (await page.$(".meeting-recorder")) throw new Error("pannello non chiuso");
  });
  await step("registrazioni-della-nota-eliminata", async () => {
    // L'audio resta sul dispositivo anche se la nota è stata eliminata
    // altrove: la pagina "Registrazioni" lo ritrova e lo trascrive in una
    // nuova nota.
    await page.evaluate(() => {
      window.__RECORDINGS__.push({
        id: "rec-orfana", note_id: "deadbeef-0000-4000-8000-000000000000", started_at: new Date().toISOString(),
        duration_seconds: 125, size_bytes: 4000000, transcribed: false, language: "it", terms: "", finished: true, audio_available: true,
      });
    });
    const microphones = async () =>
      page.evaluate(() => window.__SMOKE_LOG__.filter((line) => line === "microphone:true").length);
    const microphonesBefore = await microphones();
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Registrazioni");
    await pause(300);
    const text = await page.$eval(".recordings-settings", (element) => element.textContent ?? "");
    for (const expected of ["1 registrazione", "La nota è stata eliminata", "02:05", "Elimina quelle senza nota (1)"])
      if (!text.includes(expected)) throw new Error(`manca «${expected}»: ${text}`);
    if (text.includes("Apri la nota")) throw new Error("«Apri la nota» per una nota eliminata");
    await clickText(".recordings-list .data-action", "Trascrivi in una nuova nota");
    await pause(1200);
    if (await page.$(".settings-layout")) throw new Error("impostazioni rimaste aperte");
    const editorText = await page.$eval(".ProseMirror", (element) => element.textContent ?? "");
    if (!editorText.includes("decidiamo il budget")) throw new Error(`trascrizione non inserita: ${editorText}`);
    const log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    for (const expected of ["assign_recording:rec-orfana", "transcribe:rec-orfana"])
      if (!log.includes(expected)) throw new Error(`manca ${expected}: ${log}`);
    if ((await microphones()) !== microphonesBefore)
      throw new Error("microfono aperto per trascrivere una registrazione salvata");
    await page.click('.meeting-recorder button[aria-label="Chiudi"]');
    await pause(200);
    // Ora la registrazione è collegata alla nuova nota e si può eliminare.
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Registrazioni");
    await pause(300);
    const linked = await page.$eval(".recordings-settings", (element) => element.textContent ?? "");
    if (!linked.includes("Apri la nota") || !linked.includes("trascritta")) throw new Error(`dopo la trascrizione: ${linked}`);
    await clickText(".recordings-list .data-action.destructive", "Elimina l'audio");
    await pause(200);
    await clickText(".confirm-dialog .dialog-submit-button", "Elimina l'audio");
    await pause(300);
    const empty = await page.$eval(".recordings-settings", (element) => element.textContent ?? "");
    if (!empty.includes("Nessuna registrazione")) throw new Error(`non eliminata: ${empty}`);
    // Il focus resta nel dialog: Esc lo chiude.
    await page.keyboard.press("Escape");
    await pause(200);
    if (await page.$(".settings-layout")) throw new Error("Esc non chiude le impostazioni dopo l'eliminazione");
  });
  await step("mcp-richiesta-da-confermare", async () => {
    // Una riscrittura e uno spostamento nel cestino arrivati dal client MCP.
    await page.evaluate(() => {
      const doc = (text) => ({ type: "doc", content: [{ type: "paragraph", content: [{ type: "text", text }] }] });
      const base = { note_title: "Lista della spesa", note_content: doc("Pane latte uova"), error: null,
        created_at: new Date().toISOString(), decided_at: null, note_changed: false, note_missing: false };
      window.__MCP_REQUESTS__ = [
        { ...base, id: "req-1", action: "replace_note", note_id: "22222222-2222-4222-8222-222222222222",
          title: null, content: doc("Pane latte uova caffè"), reason: "aggiunto il caffè", status: "pending" },
        { ...base, id: "req-2", action: "trash_note", note_id: "22222222-2222-4222-8222-222222222222",
          title: null, content: null, reason: "", status: "pending" },
      ];
      window.dispatchEvent(new Event("focus"));
    });
    await pause(300);
    await expectVisible(".mcp-requests");
    const banner = await page.$eval(".mcp-requests", (element) => element.textContent ?? "");
    if (!banner.includes("2 conferme") || !banner.includes("aggiunto il caffè")) throw new Error(`riquadro: ${banner}`);
    await clickText(".mcp-requests .data-action", "Rivedi");
    await pause(200);
    const added = await page.$eval(".mcp-request-dialog .ai-diff ins", (element) => element.textContent ?? "");
    if (!added.includes("caffè")) throw new Error(`differenze: ${added}`);
    await clickText(".mcp-request-dialog .dialog-submit-button", "Sostituisci il testo");
    await pause(300);
    await clickText(".mcp-requests .data-action", "Rivedi");
    await pause(200);
    await clickText(".mcp-request-dialog .dialog-cancel-button", "Rifiuta");
    await pause(300);
    const log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    if (!log.includes("mcp_approve:req-1") || !log.includes("mcp_reject:req-2")) throw new Error(`decisioni: ${log}`);
    if (await page.$(".mcp-requests")) throw new Error("riquadro rimasto dopo le decisioni");
  });
  await step("impostazioni-ai", async () => {
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Intelligenza artificiale");
    await expectVisible(".ai-settings");
    await clickText(".data-action", "Prova la connessione");
    await pause(300);
    const status = await page.$eval(".ai-settings", (element) => element.textContent ?? "");
    if (!status.includes("Connessione riuscita")) throw new Error("prova di connessione non mostrata");
  });
  await step("importa-da-obsidian", async () => {
    await page.keyboard.press("Escape");
    await page.keyboard.press("Escape");
    await clickText(".menu-bar-item", "File");
    await clickText(".menu-item", "Importa");
    await clickText(".data-action", "Vault di Obsidian");
    await pause(300);
    const destination = await page.$eval(".import-destination select", (element) => element.value);
    if (destination !== "keep-structure") throw new Error(`destinazione proposta: ${destination}`);
    const space = await page.$eval(".import-destination input:not([type=checkbox])", (element) => element.value);
    if (space !== "Vault") throw new Error(`spazio proposto: ${space}`);
    await clickText(".dialog-submit-button", "Importa 2 note");
    await pause(300);
    const log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    if (!log.includes('"kind":"keep-structure","space_name":"Vault"')) throw new Error("destinazione non inviata");
    await expectVisible(".data-success");
    // L'importazione si apre dentro le impostazioni, nella sezione "Dati".
    const current = await page.$eval(".settings-nav-item.selected", (element) => element.textContent ?? "");
    if (current !== "Dati") throw new Error(`sezione selezionata: ${current}`);
  });
  await step("impostazioni-in-background", async () => {
    await clickText(".settings-nav-item", "Generali");
    await pause(200);
    await expectVisible(".background-settings");
    const autostart = () =>
      page.$$eval(".background-settings input", (inputs) => inputs.map((input) => input.disabled));
    // L'avvio all'accesso si sceglie solo con la modalità attiva.
    if (!(await autostart())[1]) throw new Error("avvio all'accesso attivo senza modalità in background");
    await clickText(".background-settings .checkbox-field", "Resta attivo");
    await pause(200);
    await clickText(".background-settings .checkbox-field", "Avvia all'accesso");
    await pause(200);
    const log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    if (!log.includes('background:{"enabled":true,"autostart":true}')) throw new Error(`preferenze: ${log}`);
  });
  await step("impostazioni-dati-integrate", async () => {
    await clickText(".settings-nav-item", "Generali");
    await clickText(".settings-nav-item", "Dati");
    await pause(200);
    const tabs = await page.$$eval(".settings-content .data-tab", (items) => items.map((item) => item.textContent));
    if (tabs.length !== 4) throw new Error(`schede dati: ${tabs.join(", ")}`);
    if (await page.$(".data-dialog")) throw new Error("finestra dati separata ancora presente");
  });
  await step("impostazioni-claude-code", async () => {
    const settings = await page.$(".planner-dialog .dialog-close-button");
    if (settings) await settings.click();
    await keys("Control", "Comma");
    await clickText(".settings-nav-item", "Intelligenza artificiale");
    await pause(200);
    await clickText(".segment", "Claude Code");
    await pause(200);
    const previousTheme = await page.evaluate(() => {
      const theme = document.documentElement.dataset.theme;
      document.documentElement.dataset.theme = "light";
      return theme;
    });
    try {
      for (const selector of [".ai-unsaved .data-action.primary", ".ai-save-row .data-action.primary"]) {
        const saveButton = await page.$(selector);
        if (!saveButton) throw new Error(`${selector}: pulsante per salvare le preferenze non visibile`);
        await saveButton.hover();
        const contrast = await saveButton.evaluate((button) => {
          const parse = (color) => color.match(/[\d.]+/g)?.slice(0, 3).map(Number) ?? [];
          const luminance = (color) => {
            const channels = parse(color).map((value) => {
              const normalized = value / 255;
              return normalized <= 0.04045 ? normalized / 12.92 : ((normalized + 0.055) / 1.055) ** 2.4;
            });
            return channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722;
          };
          const foreground = luminance(getComputedStyle(button).color);
          const background = luminance(getComputedStyle(button).backgroundColor);
          return (Math.max(foreground, background) + 0.05) / (Math.min(foreground, background) + 0.05);
        });
        if (contrast < 4.5) throw new Error(`${selector}: contrasto del testo al passaggio del mouse insufficiente (${contrast.toFixed(2)}:1)`);
      }
    } finally {
      await page.evaluate((theme) => {
        if (theme === undefined) delete document.documentElement.dataset.theme;
        else document.documentElement.dataset.theme = theme;
      }, previousTheme);
    }
    await clickText(".data-action", "Verifica Claude Code");
    await pause(300);
    const text = await page.$eval(".ai-settings", (element) => element.textContent ?? "");
    if (!text.includes("Claude Code 2.1.0 (Claude Code) pronto")) throw new Error("stato di Claude Code non mostrato");
    if (await page.$('input[placeholder="http://localhost:11434/v1"]')) throw new Error("campo URL ancora visibile");
    await clickText(".checkbox-field", "Acconsento a inviare ad Anthropic");
    await clickText(".data-action", "Salva le impostazioni AI");
    await pause(300);
    await page.keyboard.press("Escape");
  });
  await step("claude-code-consenso-una-volta", async () => {
    const openDialog = await page.$(".planner-dialog .dialog-close-button");
    if (openDialog) await openDialog.click();
    await pause(200);
    await clickText(".navigation-item", "Assistente AI");
    await clickText(".segment", "Chat");
    const ask = async (text) => {
      await page.click(".ai-composer textarea");
      await page.keyboard.type(text);
      await page.keyboard.press("Enter");
      await pause(400);
    };
    await ask("Prima domanda");
    await expectVisible(".ai-remote-warning .ai-remember-consent input:checked");
    await clickText(".dialog-submit-button", "Invia a Anthropic");
    await pause(400);
    await ask("Seconda domanda");
    if (await page.$(".ai-remote-warning")) throw new Error("conferma chiesta di nuovo");
    const answers = await page.$$eval(".ai-answer .ai-citation", (items) => items.length);
    if (answers < 2) throw new Error(`risposte: ${answers}`);
  });
  await step("aiuto-novita-della-versione", async () => {
    await page.keyboard.press("Escape");
    await clickText(".menu-bar-item", "Aiuto");
    await clickText(".menu-item", "Novità della versione");
    await expectVisible(".whats-new-dialog");
    // La versione più recente è aperta, le precedenti comprimibili.
    const open = await countAll(".whats-new-dialog section.release-section > h3");
    const closed = await countAll(".whats-new-dialog details.release-section");
    if (open !== 1 || closed !== 2) throw new Error(`aperte ${open}, comprimibili ${closed}`);
    await expectVisible(".whats-new-dialog .release-notes strong");
    await page.screenshot({ path: `${output}/novita-della-versione-aperto.png` });
    await clickText(".whats-new-dialog .dialog-submit-button", "Chiudi");
    if (await page.$(".whats-new-dialog")) throw new Error("dialog non chiuso");
  });
  await step("novita-dopo-aggiornamento", async () => {
    await page.evaluate(() => sessionStorage.setItem("harness.whatsNew", "1"));
    await page.reload({ waitUntil: "load" });
    await pause(2000);
    await expectVisible(".whats-new-dialog");
    const text = await page.$eval(".whats-new-dialog", (element) => element.textContent ?? "");
    if (!text.includes("versione 0.2.0")) throw new Error(`avviso mancante: ${text}`);
    // Tutte le versioni nuove sono aperte.
    if ((await countAll(".whats-new-dialog section.release-section > h3")) !== 2) throw new Error("versioni nuove non aperte");
    await page.screenshot({ path: `${output}/novita-dopo-aggiornamento-aperto.png` });
    await page.keyboard.press("Escape");
    await pause(300);
    const log = await page.evaluate(() => window.__SMOKE_LOG__.join("\n"));
    if (!log.includes("whats_new_seen")) throw new Error("novità non segnate come viste");
    // Al riavvio successivo non si riaprono.
    await page.reload({ waitUntil: "load" });
    await pause(2000);
    if (await page.$(".whats-new-dialog")) throw new Error("novità riaperte");
  });
  await step("finestra-nota", async () => {
    await page.keyboard.press("Escape");
    await page.goto(`${harness}#note=11111111-1111-4111-8111-111111111111`, { waitUntil: "load" });
    await page.reload({ waitUntil: "load" });
    await pause(900);
    await expectVisible(".note-window .note-editor");
  });
} finally {
  await browser.close();
  await server.close();
}

for (const error of errors) failures.push(error);
if (failures.length > 0) {
  console.error(`\n${failures.length} problemi:\n- ${failures.join("\n- ")}`);
  process.exit(1);
}
console.log(`\nTest dell'interfaccia superato. Screenshot in ${output}`);
