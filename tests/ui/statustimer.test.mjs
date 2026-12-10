import test, { afterEach } from 'node:test';
import assert from 'node:assert/strict';
import { REASONS, closeAll, loadLauncher, sleep } from './helpers.mjs';

afterEach(closeAll);

const card = (d, id) => d.querySelector(`#sv-grid .svc[data-id="${id}"]`);
const play = d => d.getElementById('btn-play');
const NOW = new Date(2026, 11, 20, 12, 0, 0);               // «сейчас» зафиксировано (локальное время)
const loaded = async (patch = {}, opts = {}) => {
  const ctx = await loadLauncher({}, { now: NOW, ...opts });
  for (const [id, p] of Object.entries(patch)) ctx.patch(id, p);
  await ctx.refresh();
  return ctx;
};
const select = async (ctx, id) => { card(ctx.d, id).click(); await sleep(150); };

// ───────────────────────── формулировки по статусам ─────────────────────────

const COPY = [
  ['coming', 'Откроется 22 декабря, 15:04'],
  ['updating', 'Обновляется до 22 декабря, 15:04'],
  ['maintenance', 'Обслуживание до 22 декабря, 15:04'],
  ['offline', 'Ожидаем до 22 декабря, 15:04'],
];
for (const [status, copy] of COPY) {
  test(`${status}: в карточке и в панели «${copy}» и отсчёт «Dd HH:MM:SS», бейдж статуса прежний`, async () => {
    const ctx = await loaded({ colonization: { status, statusUntil: '2026-12-22T15:04:05' } });   // без смещения → местное время: через 2д 03:04:05
    const { d } = ctx;
    const t = card(d, 'colonization').querySelector('.svc-open');
    assert.ok(t, 'таймер в карточке');
    assert.equal(t.querySelector('.svc-open__date').textContent, copy);
    assert.equal(t.querySelector('.open-cd').textContent, '2d 03:04:05');
    assert.ok(card(d, 'colonization').querySelector('.svc-badge').classList.contains('st-' + status), 'бейдж статуса не изменился');
    await select(ctx, 'colonization');
    assert.notEqual(d.getElementById('sv-open').style.display, 'none');
    assert.equal(d.getElementById('sv-open-date').textContent, copy);
    assert.equal(d.getElementById('sv-open-cd').textContent, '2d 03:04:05');
    assert.equal(play(d).disabled, true, 'таймер ничего не открывает');
    assert.equal(ctx.callsOf('launch').length, 0);
  });
}

test('open: таймер не показывается, даже если время задано', async () => {
  const ctx = await loaded({ create: { statusUntil: '2026-12-31T20:00:00' } });
  assert.equal(ctx.d.querySelectorAll('.svc-open').length, 0);
  assert.equal(play(ctx.d).disabled, false);
  assert.match(card(ctx.d, 'create').textContent, /Доступен/);
});

test('offline без statusUntil — без таймера (текст «Ожидаем до …» только когда время задано)', async () => {
  const ctx = await loaded({ colonization: { status: 'offline' } });
  assert.equal(ctx.d.querySelectorAll('.svc-open').length, 0);
  assert.match(card(ctx.d, 'colonization').textContent, /Выключен/);
});

// ───────────────────────── контракт полей ─────────────────────────

test('openAt — устаревший псевдоним: работает как statusUntil (особенно для coming)', async () => {
  const ctx = await loaded({ colonization: { openAt: '2026-12-22T15:04:05' } });          // status остаётся coming
  assert.equal(card(ctx.d, 'colonization').querySelector('.svc-open__date').textContent, 'Откроется 22 декабря, 15:04');
  const m = await loaded({ infection: { status: 'maintenance', openAt: '2026-12-21T12:00:00' } });
  assert.equal(card(m.d, 'infection').querySelector('.svc-open__date').textContent, 'Обслуживание до 21 декабря, 12:00');
});

test('statusUntil важнее openAt, если заданы оба', async () => {
  const ctx = await loaded({ colonization: { statusUntil: '2026-12-23T09:00:00', openAt: '2026-12-22T15:04:05' } });
  assert.equal(card(ctx.d, 'colonization').querySelector('.svc-open__date').textContent, 'Откроется 23 декабря, 09:00');
  assert.equal(card(ctx.d, 'colonization').querySelector('.open-cd').textContent, '2d 21:00:00');
});

test('бэкенд уже отдаёт эффективное statusUntil — интерфейс использует его', async () => {
  const ctx = await loaded({ colonization: { statusUntil: '2026-12-21T12:00:00', openAt: null } });
  assert.equal(card(ctx.d, 'colonization').querySelector('.open-cd').textContent, '1d 00:00:00');
});

// ───────────────────────── форматы ─────────────────────────

test('форматы отсчёта: 0 дней, много дней; год в дате — только если не текущий; минуты и часы с нулём', async () => {
  const ctx = await loaded({ infection: { statusUntil: '2026-12-20T12:00:09' }, vanilla: { statusUntil: '2027-01-01T12:00:00' }, colonization: { statusUntil: '2028-03-05T09:05:00' } });
  const { d } = ctx;
  assert.equal(card(d, 'infection').querySelector('.open-cd').textContent, '0d 00:00:09');
  assert.equal(card(d, 'vanilla').querySelector('.open-cd').textContent, '12d 00:00:00');
  assert.equal(card(d, 'vanilla').querySelector('.svc-open__date').textContent, 'Откроется 1 января 2027, 12:00');
  assert.equal(card(d, 'infection').querySelector('.svc-open__date').textContent, 'Откроется 20 декабря, 12:00');
  assert.equal(card(d, 'colonization').querySelector('.svc-open__date').textContent, 'Откроется 5 марта 2028, 09:05');
});

test('смещение часового пояса учитывается: показывается местное время игрока', async () => {
  const ctx = await loaded({ colonization: { statusUntil: '2026-12-25T15:00:00Z' } });
  const target = new Date('2026-12-25T15:00:00Z');
  const total = Math.floor((target.getTime() - NOW.getTime()) / 1000);
  const p = n => String(n).padStart(2, '0');
  assert.equal(card(ctx.d, 'colonization').querySelector('.open-cd').textContent, `${Math.floor(total / 86400)}d ${p(Math.floor(total % 86400 / 3600))}:${p(Math.floor(total % 3600 / 60))}:${p(total % 60)}`);
  assert.equal(card(ctx.d, 'colonization').querySelector('.svc-open__date').textContent, `Откроется ${target.getDate()} декабря, ${p(target.getHours())}:${p(target.getMinutes())}`);
});

// ───────────────────────── нет данных / прошло / мусор ─────────────────────────

test('нет поля, прошло или не дата → таймера нет, статусные бейджи без изменений', async () => {
  for (const until of [undefined, null, '', '2026-12-20T12:00:00', '2026-01-01T00:00:00', 'когда-нибудь', 12345, {}]) {
    for (const key of ['statusUntil', 'openAt']) {
      const ctx = await loaded({ colonization: { [key]: until } });
      assert.equal(ctx.d.querySelectorAll('.svc-open').length, 0, `${key}=${JSON.stringify(until)}`);
      await select(ctx, 'colonization');
      assert.equal(ctx.d.getElementById('sv-open').style.display, 'none', 'панель без таймера');
      assert.match(card(ctx.d, 'colonization').textContent, /Скоро/);
      assert.deepEqual(ctx.errors, []);
      closeAll();
    }
  }
});

test('строка из каталога не попадает в DOM как HTML', async () => {
  const ctx = await loaded({ infection: { statusUntil: '<img src=x onerror="window.__pwned=1">' } });
  assert.equal(ctx.d.querySelectorAll('.svc-open').length, 0);
  assert.equal(ctx.d.querySelectorAll('#sv-grid img').length, 0);
  assert.equal(ctx.w.__pwned, undefined);
});

// ───────────────────────── только отображение ─────────────────────────

test('таймер — только отображение: закрытый сервер остаётся закрытым, причина и бейдж прежние, синка и запуска нет', async () => {
  const ctx = await loaded({ colonization: { statusUntil: '2026-12-20T12:00:30', address: 'mc.example.org:25570' } });
  await select(ctx, 'colonization');
  assert.equal(play(ctx.d).disabled, true);
  assert.equal(ctx.d.getElementById('sv-inactive').textContent, REASONS.coming);
  assert.equal(ctx.callsOf('launch').length, 0);
  assert.equal(ctx.callsOf('modsSync').length, 1, 'синк только у Create при старте');
});

test('время прошло, а статус на бэкенде прежний — сервер закрыт; открывает только смена status', async () => {
  const ctx = await loaded({ colonization: { statusUntil: '2026-12-01T10:00:00' } });
  await select(ctx, 'colonization');
  assert.equal(ctx.d.querySelectorAll('.svc-open').length, 0);
  assert.equal(play(ctx.d).disabled, true);
  ctx.patch('colonization', { status: 'open', address: 'mc.example.org:25570' });
  await ctx.refresh();
  assert.equal(play(ctx.d).disabled, false);
});

test('живой отсчёт тикает раз в секунду; по окончании таймер исчезает, запрашивается свежий каталог, но Play не открывается', async () => {
  const ctx = await loadLauncher({});                               // настоящие часы
  ctx.patch('colonization', { status: 'updating', statusUntil: new Date(Date.now() + 3400).toISOString() });
  await ctx.refresh();
  const cd = () => ctx.d.querySelector('#sv-grid .svc[data-id="colonization"] .open-cd');
  const first = cd().textContent;
  assert.match(first, /^0d 00:00:0[0-3]$/, first);
  const refreshes = ctx.callsOf('refreshServers').length;
  await sleep(1300);
  assert.notEqual(cd().textContent, first, 'отсчёт идёт');
  await sleep(2600);
  assert.equal(ctx.d.querySelectorAll('.svc-open').length, 0, 'таймер убран');
  assert.ok(ctx.callsOf('refreshServers').length > refreshes, 'после окончания запрошен свежий каталог');
  await select(ctx, 'colonization');
  assert.equal(play(ctx.d).disabled, true, 'само время сервер не открыло');
  assert.equal(ctx.callsOf('launch').length, 0);
});

test('обновление каталога меняет таймер: добавили, передвинули, сменили статус (другая формулировка), убрали', async () => {
  const ctx = await loaded({});
  assert.equal(ctx.d.querySelectorAll('.svc-open').length, 0);
  ctx.patch('infection', { statusUntil: '2026-12-21T12:00:00' });
  await ctx.refresh();
  assert.equal(card(ctx.d, 'infection').querySelector('.open-cd').textContent, '1d 00:00:00');
  ctx.patch('infection', { statusUntil: '2026-12-23T12:00:00', status: 'maintenance' });
  await ctx.refresh();
  assert.equal(card(ctx.d, 'infection').querySelector('.open-cd').textContent, '3d 00:00:00');
  assert.match(card(ctx.d, 'infection').querySelector('.svc-open__date').textContent, /^Обслуживание до 23 декабря/);
  ctx.patch('infection', { statusUntil: null, openAt: null });
  await ctx.refresh();
  assert.equal(ctx.d.querySelectorAll('.svc-open').length, 0);
});
