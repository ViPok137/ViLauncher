'use strict';
/* ViLauncher — сезонное (новогоднее) оформление. Лёгкое: приветствие-«чип» и снежный край на главных кнопках.
 * Никаких частиц и анимированных слоёв. Отключается флагом enabled: false — тогда не добавляется ничего. */

/* ═══════════════════════════ НАСТРОЙКИ (меняются здесь) ═══════════════════════════ */
const SEASON_CONFIG = {
  enabled: true,                     // false → сезонное оформление полностью выключено, лаунчер работает как обычно
  start: '12-10',                    // начало оформления (МЕСЯЦ-ДЕНЬ, по локальному календарю игрока)
  end: '01-15',                      // конец оформления (включительно); период может переходить через 31 декабря
  newYearStart: '12-31',             // период поздравления «С Новым годом» (включительно, тоже может переходить через год)
  newYearEnd: '01-08',
  message: 'С наступающим Новым годом! 🎄',
  messageNewYear: 'С Новым годом! 🎉',
  decorSelectors: ['#btn-play', '#btn-install'],   // главные кнопки, на которые добавляется «снежный край»
};
/* ══════════════════════════════════════════════════════════════════════════════════ */

const SEASON_CLASS = 'season-on';     // на <html>, пока оформление активно
const SEASON_SNOW = 'season-snow';    // на кнопках-«получателях» снежного края

/** 'MM-DD' → число MMDD (1210) или null, если формат неверный. */
function parseMonthDay(text) {
  const m = /^(\d{1,2})-(\d{1,2})$/.exec(String(text || '').trim());
  if (!m) return null;
  const month = Number(m[1]), day = Number(m[2]);
  if (month < 1 || month > 12 || day < 1 || day > 31) return null;
  return month * 100 + day;
}

/** Попадает ли локальная дата в период [start, end] (включительно); период может переходить через год: 12-10 … 01-15. */
function inMonthDayRange(date, start, end) {
  const s = parseMonthDay(start), e = parseMonthDay(end);
  if (s === null || e === null) return false;
  const x = (date.getMonth() + 1) * 100 + date.getDate();   // локальный календарь, не UTC
  return s <= e ? (x >= s && x <= e) : (x >= s || x <= e);
}

/** Состояние оформления на дату: null (выключено) или { kind: 'season' | 'newyear', message }. */
function evaluateSeason(cfg, date) {
  if (!cfg || cfg.enabled !== true || !(date instanceof Date) || isNaN(date)) return null;
  if (!inMonthDayRange(date, cfg.start, cfg.end)) return null;
  if (inMonthDayRange(date, cfg.newYearStart, cfg.newYearEnd)) return { kind: 'newyear', message: String(cfg.messageNewYear || cfg.message || '') };
  return { kind: 'season', message: String(cfg.message || '') };
}

/** Включает/выключает оформление. При выключении удаляет ВСЁ, что добавил (классы, чип) — лаунчер работает как обычно. */
function applySeason(cfg, date) {
  const root = document.documentElement;
  const chip = document.getElementById('season-chip');
  const targets = (cfg && Array.isArray(cfg.decorSelectors) ? cfg.decorSelectors : [])
    .flatMap((sel) => { try { return [...document.querySelectorAll(sel)]; } catch (e) { return []; } });
  const state = evaluateSeason(cfg, date);
  if (!state) {
    root.classList.remove(SEASON_CLASS);
    root.removeAttribute('data-season');
    document.querySelectorAll('.' + SEASON_SNOW).forEach((n) => n.classList.remove(SEASON_SNOW));
    if (chip) { chip.hidden = true; chip.textContent = ''; }
    return null;
  }
  root.classList.add(SEASON_CLASS);
  root.setAttribute('data-season', state.kind);
  targets.forEach((n) => n.classList.add(SEASON_SNOW));
  if (chip) { chip.textContent = state.message; chip.hidden = !state.message; }   // строка из конфига — только textContent
  return state;
}

window.ViSeason = { config: SEASON_CONFIG, parseMonthDay, inMonthDayRange, evaluate: evaluateSeason, apply: applySeason };

applySeason(SEASON_CONFIG, new Date());
// Лаунчер может работать сутками: раз в час пересчитываем (сезон начался/закончился, наступил Новый год).
setInterval(() => applySeason(SEASON_CONFIG, new Date()), 3600000);
