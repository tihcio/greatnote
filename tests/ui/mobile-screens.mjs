// Schermate della disposizione mobile (npm run ui:screens:mobile).
//
// Stesso banco di prova di screens.mjs (backend simulato, dati sintetici),
// aperto con `?mobile` a larghezza di telefono. Non verifica nulla: salva le
// viste in target/ui-screens/mobile/. Il comportamento reale su Android va
// comunque provato su emulatore o dispositivo.

import { mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import puppeteer from "puppeteer-core";
import { createServer } from "vite";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const output = resolve(root, "target/ui-screens/mobile");
const port = 1437;
const harness = `http://127.0.0.1:${port}/test-harness.html?mobile`;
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
const page = await browser.newPage();
await page.setViewport({ width: 412, height: 915 });

const clickText = async (selector, text) => {
  for (const handle of await page.$$(selector)) {
    if ((await handle.evaluate((element) => element.textContent ?? "")).includes(text)) {
      await handle.click();
      return;
    }
  }
  throw new Error(`elemento non trovato: ${selector} «${text}»`);
};
const shot = async (name) => {
  await pause(400);
  await page.screenshot({ path: `${output}/${name}.png` });
  console.log(`${name}.png`);
};
const openDrawer = async () => {
  await page.click(".mobile-bar-button");
  await pause(300);
};

try {
  await page.goto(harness, { waitUntil: "load" });
  await pause(1000);
  await shot("home");
  await openDrawer();
  await shot("navigazione");
  await clickText(".navigation-item", "Tutte le note");
  await shot("elenco");
  await page.click(".note-list-item");
  await shot("nota");
  await page.click(".mobile-bar-button");
  await shot("elenco-dopo-indietro");
  for (const [name, label] of [
    ["attivita", "Attività"],
    ["calendario", "Calendario"],
    ["promemoria", "Promemoria"],
  ]) {
    await openDrawer();
    await clickText(".navigation-item", label);
    await shot(name);
  }
  await page.evaluate(() => {
    window.__RECORDINGS__.push({
      id: "rec-orfana", note_id: "deadbeef-0000-4000-8000-000000000000", started_at: new Date().toISOString(),
      duration_seconds: 125, size_bytes: 4000000, transcribed: false, language: "it", terms: "", finished: true, audio_available: true,
    });
  });
  await openDrawer();
  await page.click(".sidebar-data-button");
  await shot("impostazioni");
  await clickText(".settings-mobile-row", "Sincronizzazione");
  await shot("impostazioni-sezione");
  await page.click(".settings-mobile-back");
  await clickText(".settings-mobile-row", "Registrazioni");
  await shot("impostazioni-registrazioni");
  // Promemoria: vista con un promemoria da gestire e uno programmato, poi
  // gli stessi nella nota.
  await page.evaluate(() => sessionStorage.setItem("harness.reminders", "1"));
  await page.reload({ waitUntil: "load" });
  await pause(1200);
  await openDrawer();
  await clickText(".navigation-item", "Promemoria");
  await shot("promemoria-da-gestire");
  await clickText(".mobile-tab", "Note");
  await pause(300);
  await page.click(".note-list-item");
  await pause(600);
  await page.evaluate(() => document.querySelector(".entity-reminders")?.scrollIntoView({ block: "center" }));
  await shot("promemoria-nota");
  await page.evaluate(() => {
    sessionStorage.removeItem("harness.reminders");
    // Altrimenti l'app riapre l'ultima nota.
    localStorage.removeItem("greatnote.mobile.openNote");
  });
  await page.reload({ waitUntil: "load" });
  await pause(1000);
  // Pressione prolungata su una nota: menu della nota, senza aprirla.
  await clickText(".mobile-tab", "Note");
  await pause(400);
  await page.$eval(".note-list-item", (element) => {
    const rect = element.getBoundingClientRect();
    element.dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: rect.left + 40, clientY: rect.top + 40 }),
    );
  });
  await pause(700);
  await shot("menu-nota");
  await clickText(".menu-item", "Sposta nel cestino");
  await shot("conferma-cestino");
  await clickText(".confirm-dialog button", "Annulla");
  await pause(300);
  await clickText(".mobile-tab", "Home");
  await page.click(".mobile-create-button");
  await shot("crea");
  await page.keyboard.press("Escape");
  await pause(300);
  await clickText(".mobile-tab", "Assistente");
  await shot("assistente");
  await clickText(".mobile-tab", "Home");
  await page.evaluate(() => {
    document.documentElement.dataset.theme = "dark";
  });
  await shot("home-scuro");
} finally {
  await browser.close();
  await server.close();
}
