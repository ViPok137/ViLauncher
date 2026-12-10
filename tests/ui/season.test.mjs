import test, { afterEach } from 'node:test';
import assert from 'node:assert/strict';
import { closeAll, loadLauncher, sleep } from './helpers.mjs';

afterEach(closeAll);

// Дата — всегда ЛОКАЛЬНАЯ (new Date(год, месяц-1, день, ...)), как в лаунчере.
const at = (w, y, m, d, h = 12, mi = 0, s = 0) => new w.Date(y, m - 1, d, h, mi, s);
const kind = (ctx, date, cfg) => { const r = ctx.w.ViSeason.evaluate(cfg || ctx.w.ViSeason.config, date); return r ? r.kind : null; };
const only = async (now) => loadLauncher({}, { scripts: ['season.js'], now });

test('границы периода 12-10 … 01-15 и период поздравления 12-31 … 01-08 (переход через год)', async () => {
  const ctx = await only(null);
  const k = (y, m, d) => kind(ctx, at(ctx.w, y, m, d));
  assert.equal(k(2026, 12, 9), null, '9 декабря — ещё нет');
  assert.equal(k(2026, 12, 10), 'season', '10 декабря — начало');
  assert.equal(k(2026, 12, 30), 'season');
  assert.equal(k(2026, 12, 31), 'newyear', '31 декабря — поздравление');
  assert.equal(k(2027, 1, 1), 'newyear');
  assert.equal(k(2027, 1, 8), 'newyear', '8 января — последний день поздравления');
  assert.equal(k(2027, 1, 9), 'season', 'после поздравления — обычный сезон');
  assert.equal(k(2027, 1, 15), 'season', '15 января — последний день');
  assert.equal(k(2027, 1, 16), null);
  for (const [m, d] of [[2, 1], [6, 15], [9, 30], [11, 30]]) assert.equal(k(2027, m, d), null, `${d}.${m} — вне сезона`);
});

test('используется локальный календарь: полночь и конец суток не «съезжают»', async () => {
  const ctx = await only(null);
  assert.equal(kind(ctx, at(ctx.w, 2026, 12, 31, 23, 59, 59)), 'newyear');
  assert.equal(kind(ctx, at(ctx.w, 2027, 1, 1, 0, 0, 0)), 'newyear');
  assert.equal(kind(ctx, at(ctx.w, 2026, 12, 10, 0, 0, 0)), 'season');
  assert.equal(kind(ctx, at(ctx.w, 2027, 1, 15, 23, 59, 59)), 'season');
  assert.equal(kind(ctx, at(ctx.w, 2027, 1, 16, 0, 0, 0)), null);
  assert.equal(kind(ctx, at(ctx.w, 2026, 12, 9, 23, 59, 59)), null);
});

test('обычный период внутри года и произвольный период через год задаются конфигом', async () => {
  const ctx = await only(null);
  const base = { enabled: true, message: 'm', messageNewYear: 'ny' };
  const inYear = { ...base, start: '03-01', end: '03-10', newYearStart: '03-05', newYearEnd: '03-06' };
  assert.equal(kind(ctx, at(ctx.w, 2027, 3, 1), inYear), 'season');
  assert.equal(kind(ctx, at(ctx.w, 2027, 3, 5), inYear), 'newyear');
  assert.equal(kind(ctx, at(ctx.w, 2027, 3, 11), inYear), null);
  const cross = { ...base, start: '11-20', end: '02-10', newYearStart: '12-31', newYearEnd: '01-02' };
  assert.equal(kind(ctx, at(ctx.w, 2026, 11, 19), cross), null);
  assert.equal(kind(ctx, at(ctx.w, 2026, 12, 1), cross), 'season');
  assert.equal(kind(ctx, at(ctx.w, 2027, 2, 10), cross), 'season');
  assert.equal(kind(ctx, at(ctx.w, 2027, 2, 11), cross), null);
});

test('неверная конфигурация не ломает лаунчер: сезон просто выключен', async () => {
  const ctx = await only(null);
  const d = at(ctx.w, 2026, 12, 20);
  const bad = [undefined, null, {}, { enabled: 'yes' }, { enabled: true, start: 'abc', end: '01-15' }, { enabled: true, start: '13-01', end: '01-15' },
    { enabled: true, start: '12-10', end: '01-45' }, { enabled: false, start: '12-10', end: '01-15' }];
  for (const cfg of bad) assert.equal(ctx.w.ViSeason.evaluate(cfg, d), null, JSON.stringify(cfg));
  assert.equal(ctx.w.ViSeason.evaluate(ctx.w.ViSeason.config, new ctx.w.Date('нет')), null);
  assert.doesNotThrow(() => ctx.w.ViSeason.apply({ enabled: true, start: 'x', end: 'y', decorSelectors: ['[[bad'] }, d));
});

test('в сезон: чип с приветствием, снежный край на Play/Install, <html> помечен', async () => {
  const ctx = await loadLauncher({}, { now: new Date(2026, 11, 20, 12) });
  const { d } = ctx;
  assert.ok(d.documentElement.classList.contains('season-on'));
  assert.equal(d.documentElement.getAttribute('data-season'), 'season');
  const chip = d.getElementById('season-chip');
  assert.equal(chip.hidden, false);
  assert.equal(chip.textContent, 'С наступающим Новым годом! 🎄');
  for (const id of ['btn-play', 'btn-install']) assert.ok(d.getElementById(id).classList.contains('season-snow'), id);
  assert.equal(d.querySelectorAll('.season-snow').length, 2, 'декор только на главных кнопках');
  assert.deepEqual(ctx.errors, []);
});

test('в новогодние дни показывается messageNewYear', async () => {
  const ctx = await loadLauncher({}, { now: new Date(2027, 0, 1, 0, 30) });
  assert.equal(ctx.d.getElementById('season-chip').textContent, 'С Новым годом! 🎉');
  assert.equal(ctx.d.documentElement.getAttribute('data-season'), 'newyear');
});

test('вне сезона не добавляется ничего', async () => {
  const ctx = await loadLauncher({}, { now: new Date(2026, 5, 1, 12) });
  const { d } = ctx;
  assert.ok(!d.documentElement.classList.contains('season-on'));
  assert.equal(d.documentElement.hasAttribute('data-season'), false);
  assert.equal(d.getElementById('season-chip').hidden, true);
  assert.equal(d.getElementById('season-chip').textContent, '');
  assert.equal(d.querySelectorAll('.season-snow').length, 0);
});

test('флаг enabled:false выключает весь сезонный интерфейс даже в разгар сезона', async () => {
  const ctx = await loadLauncher({}, { now: new Date(2026, 11, 31, 12), seasonEnabled: false });
  const { d } = ctx;
  assert.ok(!d.documentElement.classList.contains('season-on'));
  assert.equal(d.getElementById('season-chip').hidden, true);
  assert.equal(d.querySelectorAll('.season-snow').length, 0);
});

test('выключение «на лету» убирает всё, что добавило оформление', async () => {
  const ctx = await loadLauncher({}, { now: new Date(2026, 11, 20, 12) });
  const { d, w } = ctx;
  assert.ok(d.documentElement.classList.contains('season-on'));
  w.ViSeason.apply({ ...w.ViSeason.config, enabled: false }, new w.Date(2026, 11, 20));
  assert.ok(!d.documentElement.classList.contains('season-on'));
  assert.equal(d.getElementById('season-chip').hidden, true);
  assert.equal(d.querySelectorAll('.season-snow').length, 0);
  w.ViSeason.apply(w.ViSeason.config, new w.Date(2026, 11, 20));   // и снова включается
  assert.equal(d.querySelectorAll('.season-snow').length, 2);
});

test('сообщение из конфига выводится только как текст', async () => {
  const ctx = await only(new Date(2026, 11, 20));
  const { d, w } = ctx;
  w.ViSeason.apply({ ...w.ViSeason.config, message: '<b onclick="x">ура</b>' }, new w.Date(2026, 11, 20));
  assert.equal(d.getElementById('season-chip').textContent, '<b onclick="x">ура</b>');
  assert.equal(d.querySelectorAll('#season-chip b').length, 0);
});

test('основное поведение лаунчера не зависит от сезона: Play, выбор сервера и блокировка работают одинаково', async () => {
  for (const [now, enabled] of [[new Date(2026, 11, 20, 12), true], [new Date(2026, 11, 20, 12), false], [new Date(2026, 5, 1, 12), true]]) {
    const ctx = await loadLauncher({}, { now, seasonEnabled: enabled });
    const play = ctx.d.getElementById('btn-play');
    assert.equal(play.disabled, false, `Play доступна (сезон ${enabled}, ${now.toISOString()})`);
    play.click(); await sleep(250);
    assert.equal(ctx.callsOf('launch').length, 1);
    ctx.d.querySelector('#sv-grid .svc[data-id="colonization"]').click(); await sleep(120);
    assert.equal(ctx.d.getElementById('btn-play').disabled, true, 'закрытый сервер по-прежнему заблокирован');
    assert.match(ctx.d.getElementById('sv-inactive').textContent, /скоро/i);
  }
});
