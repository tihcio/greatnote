// Immagini della scheda di Google Play (npm run ui:play-store).
//
// Stesso banco di prova di mobile-screens.mjs, con dati sintetici più ricchi.
// Salva in docs/branding/play/ gli screenshot per telefono (1080x1920),
// l'immagine in primo piano (1024x500) e l'icona su fondo pieno (512x512).
// Serve ImageMagick (comando magick).

import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import puppeteer from "puppeteer-core";
import { createServer } from "vite";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const output = resolve(root, "docs/branding/play");
const port = 1438;
mkdirSync(output, { recursive: true });
const dataUrl = (path, type) => `data:${type};base64,${readFileSync(resolve(root, path)).toString("base64")}`;

/** Eseguita nella pagina prima dell'app: data fissa, locale italiano, dati. */
function demoData() {
  // Sempre le 9:41 di oggi, così saluto e scadenze sono stabili.
  const RealDate = Date;
  const start = RealDate.now();
  const fixed = new RealDate();
  fixed.setHours(9, 41, 0, 0);
  const shift = fixed.getTime() - start;
  window.Date = class extends RealDate {
    constructor(...args) {
      if (args.length === 0) super(RealDate.now() + shift);
      else super(...args);
    }
    static now() {
      return RealDate.now() + shift;
    }
  };
  const RealFormat = Intl.DateTimeFormat;
  Intl.DateTimeFormat = function (locale, options) {
    return new RealFormat(locale ?? "it-IT", options);
  };
  Intl.DateTimeFormat.prototype = RealFormat.prototype;

  const iso = (days, hour = 9, minute = 0) => {
    const date = new Date();
    date.setDate(date.getDate() + days);
    date.setHours(hour, minute, 0, 0);
    return date.toISOString();
  };
  const day = (days) => {
    const date = new Date();
    date.setDate(date.getDate() + days);
    const pad = (value) => String(value).padStart(2, "0");
    return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
  };
  const text = (value, bold) => ({ type: "text", text: value, ...(bold ? { marks: [{ type: "bold" }] } : {}) });
  const p = (...parts) => ({ type: "paragraph", content: parts.map((part) => (typeof part === "string" ? text(part) : part)) });
  const h = (value) => ({ type: "heading", attrs: { level: 2 }, content: [text(value)] });
  const todo = (...items) => ({
    type: "taskList",
    content: items.map(([label, checked]) => ({ type: "taskItem", attrs: { checked }, content: [p(label)] })),
  });
  const table = (...rows) => ({
    type: "table",
    content: rows.map((row, index) => ({
      type: "tableRow",
      content: row.map((cell) => ({ type: index === 0 ? "tableHeader" : "tableCell", content: [p(cell)] })),
    })),
  });
  const note = (number, notebook, title, updated, pinned, ...content) => ({
    id: `${String(number).repeat(8)}-0000-4000-8000-000000000000`, notebook_id: notebook, title,
    content: { type: "doc", content }, created_at: updated, updated_at: updated, is_pinned: pinned, archived_at: null,
  });
  const notes = [
    note(1, "nb-v", "Weekend a Lisbona", iso(0, 9, 20), true,
      p("Tre giorni a marzo, ", text("partenza venerdì mattina", true), "."),
      h("Da preparare"),
      todo(["Prenotare il volo", true], ["Scegliere l'albergo", true], ["Biglietti del tram 28", false]),
      h("Spese previste"),
      table(["Voce", "Costo"], ["Volo", "120 €"], ["Albergo", "210 €"], ["Musei", "35 €"])),
    note(2, "nb-l", "Riunione di progetto", iso(0, 8, 45), true,
      p("Decisioni: consegna a fine mese, nuova bozza entro giovedì. Prossimo incontro martedì alle 10.")),
    note(3, "nb-c", "Focaccia della domenica", iso(-1, 19, 5), false,
      p("500 g di farina, 350 ml di acqua, 10 g di sale, lievito e olio. Riposo di tre ore, forno a 220 gradi.")),
    note(4, "nb-s", "Appunti di storia dell'arte", iso(-1, 16, 30), false,
      p("Il Rinascimento a Firenze: prospettiva, committenza e botteghe. Da ripassare Brunelleschi e Masaccio.")),
    note(5, "nb-c", "Idee per il balcone", iso(-2, 18, 12), false,
      p("Basilico, rosmarino e lavanda. Vasi stretti lungo la ringhiera e una lampada solare.")),
    note(6, "nb-s", "Libri da leggere", iso(-4, 21, 40), true,
      p("Le città invisibili, Il barone rampante, La coscienza di Zeno.")),
  ];
  const notebook = (id, space, name, order) => ({
    id, space_id: space, name, description: "", sort_order: order, created_at: iso(-30), updated_at: iso(-1),
  });
  const notebooks = [
    notebook("nb-l", "sp-1", "Progetti", 0), notebook("nb-v", "sp-2", "Viaggi", 0),
    notebook("nb-c", "sp-2", "Casa e cucina", 1), notebook("nb-s", "sp-2", "Studio", 2),
  ];
  const tag = (id, name) => ({ id, name, color: null, created_at: iso(-30), updated_at: iso(-1) });
  const tags = [tag("t-1", "viaggio"), tag("t-2", "da fare"), tag("t-3", "idee")];
  const task = (number, title, due, priority, linked = null) => ({
    id: `task-${number}`, note_id: linked?.id ?? null, note_title: linked?.title ?? null, title, description: "",
    status: "open", priority, due_date: due, completed_at: null, flagged: priority === 3,
    created_at: iso(-3), updated_at: iso(-1), next_reminder_at: null, recurrence: null,
  });
  const tasks = [
    task(1, "Inviare la bozza al gruppo", day(0), 3, notes[1]),
    task(2, "Comprare il lievito", day(0), 1, notes[2]),
    task(3, "Chiamare l'idraulico", day(0), 2),
    task(4, "Scegliere i musei da vedere", day(2), 2, notes[0]),
    task(5, "Restituire i libri in biblioteca", day(4), 0),
  ];
  const event = (id, title, days, from, to) => ({
    id, note_id: null, note_title: null, title, description: "", all_day: false, start_at: iso(days, from), end_at: iso(days, to),
    start_date: null, end_date: null, timezone: "Europe/Rome", created_at: iso(-3), updated_at: iso(-3),
    external_calendar_id: null, calendar_provider: null, read_only: false, web_link: null, subscription_id: null,
    recurrence: null, recurrence_exceptions: [], occurrence_date: null,
  });
  const events = [
    event("e-0", "Dentista", -6, 15, 16), event("e-1", "Corso di ceramica", -4, 18, 20),
    event("e-2", "Riunione di progetto", 0, 11, 12), event("e-3", "Palestra", 0, 18, 19),
    event("e-4", "Cena con Marta", 1, 20, 22), event("e-5", "Corso di ceramica", 3, 18, 20),
    event("e-6", "Pranzo in famiglia", 5, 13, 15),
  ];
  const reminder = (number, title, entity, at, status) => ({
    id: `rem-${number}`, entity_type: entity ? "note" : "task", entity_id: entity ?? "task-3", note_id: entity, entity_title: title,
    remind_at: at, local_time: at.slice(0, 16), status, last_triggered_at: status === "fired" ? at : null,
    timezone: "Europe/Rome", recurrence: null, repeats_with_event: false, updated_at: at,
  });
  const reminders = [
    reminder(2, "Riunione di progetto", notes[1].id, iso(0, 10, 45), "pending"),
    reminder(1, "Chiamare l'idraulico", null, iso(0, 12), "pending"),
    reminder(3, "Weekend a Lisbona", notes[0].id, iso(1, 18), "pending"),
  ];
  const results = {
    list_notebooks: () => notebooks,
    list_tags: () => tags,
    list_note_tags: () => [tags[0]],
    list_note_attachments: () => [],
    search_notes: (args) =>
      notes.filter((item) => args.scope !== "pinned" || item.is_pinned)
        .map((item) => ({ note: item, highlighted_title: item.title, snippet: "" })),
    get_note: (args) => notes.find((item) => item.id === args.noteId) ?? notes[0],
    record_note_visit: () => null,
    task_counts: () => ({ today: 3, overdue: 0 }),
    list_tasks: (args) => (args.view === "today" ? tasks.slice(0, 3) : args.view === "upcoming" ? tasks.slice(3) : []),
    list_tasks_due_between: () => [],
    list_events: (args) => events.filter((item) => item.start_at.slice(0, 10) >= args.from && item.start_at.slice(0, 10) <= args.to),
    list_reminders: () => reminders,
    list_entity_reminders: (args) => reminders.filter((item) => item.entity_id === args.entityId),
    get_background_allowed: () => true,
    get_time_context: () => ({ timezone: "Europe/Rome", today: day(0) }),
    sidebar_counts: () => ({
      all: 6, pinned: 3, archived: 0, unfiled: 0, trash: 0, files: 0,
      notebooks: { "nb-l": 1, "nb-v": 1, "nb-c": 2, "nb-s": 2 }, spaces: { "sp-1": 1, "sp-2": 5 }, tags: {},
    }),
  };
  let internals;
  Object.defineProperty(window, "__TAURI_INTERNALS__", {
    configurable: true,
    get: () => internals,
    set: (value) => {
      const original = value.invoke;
      value.invoke = async (cmd, args) => (results[cmd] ? results[cmd](args ?? {}) : original.call(value, cmd, args));
      internals = value;
    },
  });
}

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
  timeout: 120_000,
  env: { ...process.env, LIBVA_DRIVER_NAME: "none" },
  extraPrefsFirefox: {
    "intl.accept_languages": "it-IT, it",
    "intl.locale.requested": "it-IT",
    "media.hardware-video-decoding.enabled": false,
    "gfx.webrender.software": true,
  },
});
const pause = (ms) => new Promise((done) => setTimeout(done, ms));

const font = ["500", "700"]
  .map((weight) => `@font-face{font-family:Manrope;font-weight:${weight};src:url(${dataUrl(
    `node_modules/@fontsource/manrope/files/manrope-latin-${weight}-normal.woff2`, "font/woff2")})}`)
  .join("");
const logo = dataUrl("src-tauri/icons/icon.png", "image/png");
const baseCss = `${font}*{box-sizing:border-box;margin:0}body{font-family:Manrope,sans-serif;overflow:hidden}`;

const canvas = await browser.newPage();
const render = async (name, width, height, html) => {
  await canvas.setViewport({ width, height, deviceScaleFactor: 1 });
  await canvas.setContent(html);
  await canvas.evaluate(() => document.fonts.ready.then(() => null));
  await pause(200);
  await canvas.screenshot({ path: `${output}/${name}.png` });
  // Google Play chiede PNG senza trasparenza.
  execFileSync("magick", [`${output}/${name}.png`, "-alpha", "off", "-strip", `PNG24:${output}/${name}.png`]);
  console.log(`${name}.png`);
};

const app = await browser.newPage();
await app.evaluateOnNewDocument(demoData);
// 400x833 punti a densità 1,8: 720x1499 pixel nella cornice.
await app.setViewport({ width: 400, height: 833, deviceScaleFactor: 2 });
const clickText = async (selector, text) => {
  for (const handle of await app.$$(selector)) {
    if ((await handle.evaluate((element) => element.textContent ?? "")).includes(text)) {
      await handle.click();
      return;
    }
  }
  throw new Error(`elemento non trovato: ${selector} «${text}»`);
};
const openView = async (label) => {
  await app.click(".mobile-bar-button");
  await pause(400);
  await clickText(".navigation-item", label);
};
const framed = async (name, title, dark = false) => {
  await pause(900);
  const screen = await app.screenshot({ encoding: "base64" });
  const background = dark ? "linear-gradient(170deg,#0c2b29,#071716)" : "linear-gradient(170deg,#ffffff,#d5f2e6)";
  await render(name, 1080, 1920, `<!doctype html><style>${baseCss}
    body{width:1080px;height:1920px;background:${background};color:${dark ? "#eafff7" : "#0f4f45"};text-align:center}
    h1{height:320px;display:flex;align-items:center;justify-content:center;padding:30px 70px 0;font-size:66px;line-height:1.15;font-weight:700;letter-spacing:-.02em}
    .phone{width:752px;margin:30px auto 0;padding:16px;border-radius:68px;background:${dark ? "#3c5f59" : "#13201f"};box-shadow:0 30px 70px rgba(6,60,52,.28)}
    img{display:block;width:720px;border-radius:52px}</style>
    <h1>${title}</h1><div class="phone"><img src="data:image/png;base64,${screen}"></div>`);
};

try {
  await app.goto(`http://127.0.0.1:${port}/test-harness.html?mobile`, { waitUntil: "load" });
  await pause(1200);
  await framed("screenshot-1-home", "La tua giornata<br>e le tue note");
  await clickText(".mobile-tab", "Note");
  await pause(400);
  await framed("screenshot-3-note", "Tutto in ordine,<br>facile da ritrovare");
  await clickText(".note-list-item", "Weekend a Lisbona");
  await framed("screenshot-2-editor", "Elenchi, tabelle<br>e testo formattato");
  await app.click(".mobile-bar-button");
  await pause(400);
  await clickText(".mobile-tab", "Attività");
  // Firefox headless mostra la data all'inglese, Android nella lingua del
  // telefono: nell'immagine va scritta come la vede l'utente.
  await pause(400);
  await app.evaluate(() => {
    const input = document.querySelector(".workspace-panel input[type=date]");
    const [year, month, day] = input.value.split("-");
    input.type = "text";
    input.value = `${day}/${month}/${year}`;
    const list = document.querySelector(".workspace-panel .workspace-scroll");
    const first = [...list.querySelectorAll("li")].find((item) => item.textContent.includes("Inviare la bozza"));
    list.scrollTop += first.getBoundingClientRect().top - list.getBoundingClientRect().top;
  });
  await framed("screenshot-4-attivita", "Le attività accanto<br>ai tuoi appunti");
  await openView("Calendario");
  await framed("screenshot-5-calendario", "Il calendario<br>sempre con te");
  await openView("Promemoria");
  await framed("screenshot-6-promemoria", "Promemoria<br>al momento giusto");
  await clickText(".mobile-tab", "Home");
  await pause(400);
  await app.click(".mobile-create-button");
  await framed("screenshot-7-crea", "Cattura un'idea<br>in un tocco");
  await app.keyboard.press("Escape");
  await pause(400);
  await app.evaluate(() => {
    document.documentElement.dataset.theme = "dark";
  });
  await framed("screenshot-8-tema-scuro", "Chiaro o scuro,<br>come preferisci", true);

  await render("icona-512x512", 512, 512, `<!doctype html><style>${baseCss}
    body{width:512px;height:512px;background:linear-gradient(170deg,#ffffff,#dcf5ea);display:grid;place-items:center}
    img{width:400px}</style><img src="${logo}">`);
  await render("immagine-in-primo-piano-1024x500", 1024, 500, `<!doctype html><style>${baseCss}
    body{width:1024px;height:500px;background:linear-gradient(120deg,#ffffff,#c9efdf);color:#0f4f45;display:flex;align-items:center;justify-content:center;gap:56px}
    img{width:290px}h1{font-size:88px;line-height:1;font-weight:700;letter-spacing:-.03em}p{margin-top:22px;font-size:34px;line-height:1.3;font-weight:500;color:#23695d}</style>
    <img src="${logo}"><div><h1>Greatnote</h1><p>Note, attività e promemoria.<br>Sul tuo dispositivo.</p></div>`);
} finally {
  await browser.close();
  await server.close();
}
