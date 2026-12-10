import { JSDOM } from 'jsdom';
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
export const rendererDir = join(root, 'src', 'renderer');
export const sleep = ms => new Promise(r => setTimeout(r, ms));

// Окна jsdom держат таймеры (пинг серверов, обновление каталога) — после каждого теста их нужно закрывать.
const openWindows = [];
export function closeAll() {
  for (const w of openWindows.splice(0)) { try { w.close(); } catch { /* уже закрыто */ } }
}

// ── то же, что считает бэкенд (servers.rs): подписи и причины на русском, допуск = status + адрес (+ владелец) ──
export const STATUSES = ['open', 'maintenance', 'updating', 'coming', 'offline'];
export const LABELS = { open: 'Доступен', maintenance: 'На обслуживании', updating: 'Обновляется', coming: 'Скоро', offline: 'Выключен' };
export const REASONS = {
  open: '',
  maintenance: 'Сервер на обслуживании — играть пока нельзя. Загляни позже.',
  updating: 'Сервер обновляется — подожди немного, вход скоро откроется.',
  coming: 'Сервер скоро появится в лаунчере — следи за новостями.',
  offline: 'Сервер выключен — играть сейчас нельзя.',
};
const NO_ADDRESS = 'У сервера не указан адрес — играть пока нельзя.';

/** Дополняет запись servers.json полями, которые добавляет бэкенд (server_view в commands.rs). */
export function derive(s, { ownerBypass = false } = {}) {
  const hasAddress = !!(s.address && s.address.trim());
  const playable = (ownerBypass || s.status === 'open') && hasAddress;
  const reason = playable ? '' : (s.status !== 'open' && !ownerBypass ? REASONS[s.status] : NO_ADDRESS);
  return { ...s, type: s.type || 'modded', hasAddress, playable, statusLabel: LABELS[s.status], blockedReason: reason,
    ownerOverride: ownerBypass && playable && s.status !== 'open' };
}

/** Каталог так, как его отдаёт list_servers: servers.json из репозитория + производные поля. */
export function catalog(selected = 'create', installed = { create: true }, opts = {}) {
  const file = JSON.parse(readFileSync(join(root, 'servers.json'), 'utf8'));
  return file.servers.map(s => ({ ...derive(s, opts), installed: !!installed[s.id], selected: s.id === selected }));
}

/**
 * Загружает index.html с настоящими скриптами лаунчера и заглушкой window.api.
 * `overrides` — свои реализации методов; все вызовы пишутся в `calls`.
 * Состояние каталога живое: ctx.patch(id, {status:'maintenance'}) меняет его «на сервере» без смены id,
 * ctx.refresh() нажимает кнопку «обновить список».
 */
export async function loadLauncher(overrides = {}, { scripts = ['renderer.js', 'game-settings.js', 'season.js'], now = null, seasonEnabled = null, ownerEligible = false } = {}) {
  let html = readFileSync(join(rendererDir, 'index.html'), 'utf8');
  const dom = new JSDOM(html, { runScripts: 'dangerously', pretendToBeVisual: true, url: 'http://localhost/' });
  const w = dom.window, calls = [], cbs = {};
  openWindows.push(w);
  const state = { selected: 'create', servers: catalog('create'), ownerBypass: false, ownerEligible };
  const rebuild = () => { state.servers = state.servers.map(s => ({ ...derive(stripDerived(s), { ownerBypass: state.ownerBypass }), installed: s.installed, selected: s.id === state.selected })); };
  const stripDerived = ({ hasAddress, playable, statusLabel, blockedReason, ownerOverride, installed, selected, ...rest }) => rest;

  const defaults = {
    authGetUser: 'Vik', authGetSaved: { username: '', password: '' }, getNick: 'Vik', setNick: { ok: true },
    installCheck: { installed: true }, installStart: { ok: true },
    modsSync: { ok: true, updated: false, msg: 'Моды актуальны (1.0.0)' },
    listServers: () => ({ ok: true, selected: state.selected, servers: state.servers, ownerBypass: state.ownerBypass }),
    refreshServers: { ok: true, changed: true },
    selectServer: id => { state.selected = id; rebuild(); return { ok: true, server: state.servers.find(s => s.id === id) }; },
    serverPing: id => (id === 'create' ? { online: true, ping: 23, version: '1.21.1', online_count: 3, max_count: 20 } : { online: false }),
    ownerBypassStatus: () => ({ ok: true, eligible: state.ownerEligible, enabled: state.ownerBypass, active: state.ownerEligible && state.ownerBypass }),
    ownerBypassSet: enabled => { if (enabled && !state.ownerEligible) return { ok: false, error: 'Режим владельца недоступен для этого ника или этой сборки' }; state.ownerBypass = !!enabled; rebuild(); return { ok: true, active: !!enabled }; },
    launcherCheck: { hasUpdate: false, local: '0.5.0', remote: '0.5.0' }, launcherUpdate: { ok: true },
    getAppInfo: { version: '0.5.0', modsVersion: '1.0.0', java: 'Изолированная Java 21', ram: '6G', electron: 'Tauri 2', server: 'Create' },
    ramGet: { totalGb: 16, autoMax: 6, autoMin: 3, currentMax: 'auto', currentMin: 'auto' },
    devStatus: {}, fetchNews: [], skinGet: { skinUrl: null, isCustom: false },
    modrinthSearch: { ok: true, hits: [] }, modrinthInstalled: { ok: true, files: [] }, modrinthActive: { ok: true, files: [] },
    scanCheats: { ok: true, threats: [] }, launch: { ok: true }, discordSetPlaying: { ok: true },
  };
  w.api = new Proxy({}, {
    get: (_, k) => {
      if (typeof k !== 'string') return undefined;
      if (k.startsWith('on')) return cb => { cbs[k] = cb; };
      return async (...args) => {
        calls.push([k, ...args]);
        const impl = k in overrides ? overrides[k] : defaults[k];
        const v = typeof impl === 'function' ? impl(...args, state) : impl;
        return v === undefined ? { ok: true } : v;
      };
    },
  });
  w.fetch = () => Promise.reject(new Error('нет сети в тесте'));
  w.matchMedia = () => ({ matches: false, addListener() {}, addEventListener() {} });
  w.HTMLCanvasElement.prototype.getContext = () => null;
  w.confirm = () => true;
  if (now) { // фиксированная «сегодняшняя» дата (локальный календарь)
    const Real = w.Date;
    w.Date = class extends Real { constructor(...a) { if (a.length) super(...a); else super(now.getTime()); } static now() { return now.getTime(); } };
  }
  const errors = [];
  w.addEventListener('error', e => errors.push(e.message));
  for (const f of scripts) {
    const sc = w.document.createElement('script');
    let code = readFileSync(join(rendererDir, f), 'utf8');
    if (f === 'season.js' && seasonEnabled !== null) code = code.replace('enabled: true,', `enabled: ${seasonEnabled},`);
    sc.textContent = code;
    w.document.body.appendChild(sc);
  }
  await sleep(150);
  const ctx = {
    w, d: w.document, calls, cbs, errors, state,
    callsOf: n => calls.filter(c => c[0] === n),
    /** Изменить сервер «на бэкенде» (без смены id) — интерфейс узнает только после обновления каталога. */
    patch(id, patchObj) { state.servers = state.servers.map(s => (s.id === id ? { ...s, ...patchObj } : s)); rebuild(); },
    async refresh() { w.document.getElementById('sv-refresh').click(); await sleep(120); },
  };
  return ctx;
}
