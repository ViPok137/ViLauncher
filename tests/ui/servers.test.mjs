import test, { afterEach } from 'node:test';
import assert from 'node:assert/strict';
import { LABELS, REASONS, STATUSES, closeAll, loadLauncher, sleep } from './helpers.mjs';

afterEach(closeAll);

const cards = d => [...d.querySelectorAll('#sv-grid .svc')];
const card = (d, id) => cards(d).find(c => c.dataset.id === id);
const play = d => d.getElementById('btn-play');
const click = async (el, ms = 120) => { el.click(); await sleep(ms); };

// ───────────────────────── каталог и статусы ─────────────────────────

test('все 4 сервера видны; открыт только Create, остальные «Скоро»; подписка — только метка', async () => {
  const { d, errors } = await loadLauncher();
  assert.deepEqual(errors, []);
  assert.deepEqual(cards(d).map(c => c.dataset.id), ['create', 'colonization', 'infection', 'vanilla']);
  assert.ok(card(d, 'create').classList.contains('on') && !card(d, 'create').classList.contains('off'));
  assert.match(card(d, 'create').textContent, /Доступен/);
  for (const id of ['colonization', 'infection', 'vanilla']) {
    assert.ok(card(d, id).classList.contains('off'), `${id} приглушён`);
    assert.match(card(d, id).textContent, /Скоро/);
  }
  assert.match(card(d, 'vanilla').textContent, /по подписке/);
  assert.doesNotMatch(card(d, 'create').textContent, /по подписке/);
  assert.match(card(d, 'create').textContent, /3\/20/, 'у открытого — онлайн по пингу');
  assert.equal(play(d).disabled, false);
  assert.equal(d.getElementById('sv-state').textContent, 'Готово');
});

for (const status of STATUSES) {
  test(`статус ${status}: бейдж «${LABELS[status]}», «Играть» ${status === 'open' ? 'включена' : 'заблокирована, причина показана'}`, async () => {
    const ctx = await loadLauncher();
    const { d } = ctx;
    ctx.patch('create', { status });
    await ctx.refresh();
    assert.match(card(d, 'create').querySelector('.svc-badge').textContent, new RegExp(LABELS[status]));
    assert.ok(card(d, 'create').querySelector('.svc-badge').classList.contains('st-' + status));
    if (status === 'open') {
      assert.equal(play(d).disabled, false);
      assert.equal(d.getElementById('sv-inactive').style.display, 'none');
    } else {
      assert.equal(play(d).disabled, true);
      assert.ok(play(d).textContent.includes(LABELS[status].toUpperCase()), `кнопка: ${play(d).textContent}`);
      assert.equal(d.getElementById('sv-inactive').textContent, REASONS[status], 'показана причина от бэкенда');
      assert.notEqual(d.getElementById('sv-inactive').style.display, 'none');
      assert.equal(d.getElementById('install-box').style.display, 'none');
      assert.equal(d.getElementById('mods-box').style.display, 'none');
      assert.ok(card(d, 'create').classList.contains('off'));
    }
  });
}

test('в каталоге нет «active»: открытость определяют только status и playable', async () => {
  const ctx = await loadLauncher({ listServers: (...a) => { const st = a.at(-1); return { ok: true, selected: st.selected, servers: st.servers.map(({ ...s }) => { delete s.active; return s; }) }; } });
  assert.equal(play(ctx.d).disabled, false);
  const src = (await import('node:fs')).readFileSync(new URL('../../src/renderer/renderer.js', import.meta.url), 'utf8');
  assert.doesNotMatch(src, /\bsrv\.active\b|\bs\.active\b|curActive/, 'в renderer.js нет легаси-поля каталога active');
});

// ───────────────────────── обновление каталога ─────────────────────────

test('статус сменился БЕЗ смены id → после обновления каталога интерфейс пересчитан (open → maintenance → open)', async () => {
  const ctx = await loadLauncher();
  const { d } = ctx;
  const syncs = ctx.callsOf('modsSync').length;
  assert.equal(play(d).disabled, false);

  ctx.patch('create', { status: 'maintenance' });
  await ctx.refresh();
  assert.equal(play(d).disabled, true, 'после refresh Играть заблокирована, хотя id тот же');
  assert.match(card(d, 'create').textContent, /На обслуживании/);
  assert.equal(d.getElementById('sv-inactive').textContent, REASONS.maintenance);
  assert.equal(d.getElementById('mods-box').style.display, 'none');
  assert.equal(d.getElementById('sv-state').textContent, 'На обслуживании');
  assert.equal(ctx.callsOf('launch').length, 0);

  ctx.patch('create', { status: 'open' });
  await ctx.refresh();
  assert.equal(play(d).disabled, false, 'после открытия — снова доступна');
  assert.match(card(d, 'create').textContent, /Доступен/);
  assert.ok(ctx.callsOf('modsSync').length > syncs, 'синк модов запускается снова, когда сервер открыт');
});

test('смена причины блокировки (maintenance → updating) обновляет текст без смены id', async () => {
  const ctx = await loadLauncher();
  ctx.patch('create', { status: 'maintenance' });
  await ctx.refresh();
  ctx.patch('create', { status: 'updating' });
  await ctx.refresh();
  assert.match(card(ctx.d, 'create').textContent, /Обновляется/);
  assert.equal(ctx.d.getElementById('sv-inactive').textContent, REASONS.updating);
});

test('событие servers-changed от бэкенда тоже пересчитывает выбранный сервер', async () => {
  const ctx = await loadLauncher();
  ctx.patch('create', { status: 'offline' });
  ctx.cbs.onServersChanged();
  await sleep(150);
  assert.equal(play(ctx.d).disabled, true);
  assert.match(card(ctx.d, 'create').textContent, /Выключен/);
});

test('каталог обновился во время синка: блокировка видна сразу, полный пересчёт — после завершения', async () => {
  let release;
  const gate = new Promise(r => { release = r; });
  const ctx = await loadLauncher({ modsSync: () => gate.then(() => ({ ok: true, updated: false, msg: 'ok' })) });
  await sleep(50);
  ctx.patch('create', { status: 'maintenance' });
  await ctx.refresh();
  assert.equal(play(ctx.d).disabled, true, 'Играть заблокирована сразу');
  assert.equal(ctx.d.getElementById('sv-inactive').textContent, REASONS.maintenance, 'причина видна сразу');
  release(); await sleep(150);
  assert.equal(ctx.d.getElementById('mods-box').style.display, 'none', 'после завершения синка применено состояние «закрыт»');
  assert.equal(play(ctx.d).disabled, true);
});

// ───────────────────────── Play / sync / install не стартуют для закрытого ─────────────────────────

test('закрытый сервер: UI не вызывает launch, sync и install, даже если кнопку включить принудительно', async () => {
  const ctx = await loadLauncher();
  const { d } = ctx;
  await click(card(d, 'colonization'));
  assert.equal(play(d).disabled, true);
  const launches = ctx.callsOf('launch').length, syncs = ctx.callsOf('modsSync').length, installs = ctx.callsOf('installStart').length;
  play(d).disabled = false;                       // «взлом» кнопки в DevTools
  await click(play(d));
  d.getElementById('btn-install').disabled = false;
  await click(d.getElementById('btn-install'));
  assert.equal(ctx.callsOf('launch').length, launches, 'launch не вызван');
  assert.equal(ctx.callsOf('installStart').length, installs, 'installStart не вызван');
  assert.equal(ctx.callsOf('modsSync').length, syncs, 'modsSync не вызван');
  assert.match(d.getElementById('mst').textContent, /Скоро|скоро/, 'пользователю показана причина');
});

test('Play: устаревшие данные — бэкенд уже закрыл сервер, UI ещё не знает → launch не вызывается', async () => {
  const ctx = await loadLauncher();
  const { d } = ctx;
  assert.equal(play(d).disabled, false);
  ctx.patch('create', { status: 'maintenance' });   // изменилось на «сервере», обновления каталога не было
  assert.equal(play(d).disabled, false, 'интерфейс пока не в курсе');
  await click(play(d), 200);
  assert.equal(ctx.callsOf('launch').length, 0, 'перед запуском свежая проверка каталога остановила запуск');
  assert.match(d.getElementById('mst').textContent, /обслуживании/);
  assert.equal(play(d).disabled, true, 'после свежей проверки интерфейс обновился');
});

test('Play: выбор сменился, пока шла проверка → запуск с устаревшим сервером не выполняется', async () => {
  let release;
  const hold = new Promise(r => { release = r; });
  let calls = 0;
  const ctx = await loadLauncher({
    listServers: (...a) => { const st = a.at(-1); const v = { ok: true, selected: st.selected, servers: st.servers }; calls += 1; return calls >= 3 ? hold.then(() => v) : v; },
  });
  const { d } = ctx;
  calls = 2;                                           // следующий listServers (в обработчике Play) подвиснет
  play(d).click(); await sleep(30);
  await click(card(d, 'colonization'), 60);            // игрок выбрал другой сервер
  release(); await sleep(200);
  assert.equal(ctx.callsOf('launch').length, 0, 'launch не вызван для устаревшего выбора');
});

test('Play на открытом сервере: launch вызывается ровно один раз без аргументов адреса', async () => {
  const ctx = await loadLauncher();
  await click(play(ctx.d), 250);
  const l = ctx.callsOf('launch');
  assert.equal(l.length, 1);
  assert.deepEqual(Object.keys(l[0][1]), ['nickname'], 'сервер/адрес определяет бэкенд, а не интерфейс');
});

// ───────────────────────── пинг ≠ допуск ─────────────────────────

test('пинг не открывает закрытый сервер: coming с адресом отвечает на пинг, но «Играть» заблокирована', async () => {
  const ctx = await loadLauncher({ serverPing: () => ({ online: true, ping: 5, version: '1.20.1', online_count: 9, max_count: 20 }) });
  ctx.patch('colonization', { address: 'mc.example.org:25570' });   // статус остаётся coming
  await ctx.refresh();
  await click(card(ctx.d, 'colonization'));
  assert.equal(play(ctx.d).disabled, true);
  assert.ok(card(ctx.d, 'colonization').classList.contains('off'));
  assert.match(card(ctx.d, 'colonization').textContent, /Скоро/);
  assert.match(card(ctx.d, 'colonization').textContent, /сервер отвечает, но вход закрыт/);
  assert.match(ctx.d.getElementById('sv-status-txt').textContent, /Скоро.*отвечает, но вход закрыт/);
  assert.equal(ctx.callsOf('launch').length, 0);
});

test('пинг не блокирует и не включает «Играть» у доступного сервера: решает только playable', async () => {
  const ctx = await loadLauncher({ serverPing: () => ({ online: false }) });
  await sleep(100);
  assert.equal(play(ctx.d).disabled, false, 'ответ пинга «не отвечает» не меняет допуск');
  assert.match(ctx.d.getElementById('sv-status-txt').textContent, /не отвечает/);
  assert.match(card(ctx.d, 'create').textContent, /недоступен/);
});

test('сбой пинга (исключение) не ломает карточки и допуск', async () => {
  const ctx = await loadLauncher({ serverPing: () => { throw new Error('boom'); } });
  await sleep(120);
  assert.deepEqual(ctx.errors, []);
  assert.equal(play(ctx.d).disabled, false);
});

// ───────────────────────── подписка и режим владельца ─────────────────────────

test('подписка — только бейдж: у открытого сервера с subscription=true «Играть» доступна', async () => {
  const ctx = await loadLauncher();
  ctx.patch('create', { subscription: true });
  await ctx.refresh();
  assert.match(card(ctx.d, 'create').textContent, /по подписке/);
  assert.equal(play(ctx.d).disabled, false);
  // у закрытой ванили причина — статус, а не подписка
  await click(card(ctx.d, 'vanilla'));
  assert.equal(ctx.d.getElementById('sv-inactive').textContent, REASONS.coming);
  assert.equal(play(ctx.d).disabled, true);
});

test('открытый сервер без адреса: играть нельзя (нет адреса), даже при статусе open', async () => {
  const ctx = await loadLauncher();
  ctx.patch('create', { address: '' });
  await ctx.refresh();
  assert.equal(play(ctx.d).disabled, true);
  assert.match(card(ctx.d, 'create').textContent, /нет адреса/);
  assert.match(play(ctx.d).textContent, /НЕТ АДРЕСА/);
});

test('режим владельца: строка скрыта в публичной сборке и не даёт включить; в разрешённой — открывает закрытый сервер с адресом', async () => {
  const pub = await loadLauncher();
  assert.ok(pub.d.getElementById('owner-row').classList.contains('hidden'), 'в публичной сборке строки нет');
  const owner = await loadLauncher({}, { ownerEligible: true });
  assert.ok(!owner.d.getElementById('owner-row').classList.contains('hidden'));
  owner.patch('colonization', { address: 'mc.example.org:25570' });
  await owner.refresh();
  await click(card(owner.d, 'colonization'));
  assert.equal(play(owner.d).disabled, true, 'без включения режима сервер закрыт');
  const cb = owner.d.getElementById('cb-owner-bypass');
  cb.checked = true; cb.dispatchEvent(new owner.w.Event('change')); await sleep(200);
  assert.deepEqual(owner.callsOf('ownerBypassSet').map(c => c[1]), [true]);
  assert.equal(play(owner.d).disabled, false, 'владельцу можно проверить закрытый сервер');
  assert.match(card(owner.d, 'colonization').textContent, /режим владельца/);
  assert.match(card(owner.d, 'colonization').textContent, /Скоро/, 'статус при этом остаётся честным');
  // без адреса даже владелец не играет
  owner.patch('infection', { address: '' });
  await owner.refresh();
  await click(card(owner.d, 'infection'));
  assert.equal(play(owner.d).disabled, true);
});

test('бэкенд отказал во включении режима владельца → галочка откатывается, допуск не меняется', async () => {
  const ctx = await loadLauncher({ ownerBypassStatus: { ok: true, eligible: true, enabled: false, active: false }, ownerBypassSet: { ok: false, error: 'Режим владельца недоступен для этого ника или этой сборки' } });
  const cb = ctx.d.getElementById('cb-owner-bypass');
  cb.checked = true; cb.dispatchEvent(new ctx.w.Event('change')); await sleep(150);
  assert.equal(cb.checked, false);
  await click(card(ctx.d, 'colonization'));
  assert.equal(play(ctx.d).disabled, true);
});

// ───────────────────────── безопасность строк ─────────────────────────

test('строки из servers.json выводятся как текст: HTML в name/description не исполняется, http-иконка игнорируется', async () => {
  const evil = '<img src=x onerror="window.__pwned=1">';
  const ctx = await loadLauncher();
  ctx.patch('create', { name: evil, description: evil, iconUrl: 'http://evil.example/i.png', icon: '⚙' });
  await ctx.refresh();
  assert.equal(ctx.d.querySelectorAll('#sv-grid img').length, 0, 'ни одного <img> из данных');
  assert.ok(card(ctx.d, 'create').textContent.includes(evil), 'показано как текст');
  assert.equal(ctx.w.__pwned, undefined);
  assert.equal(ctx.d.getElementById('sv-name').textContent, evil);
});

test('iconUrl по https показывается картинкой, а при ошибке загрузки — возвращается эмодзи', async () => {
  const ctx = await loadLauncher();
  ctx.patch('create', { iconUrl: 'https://raw.githubusercontent.com/ViPok137/ViLauncher/main/i.png', icon: '⚙' });
  await ctx.refresh();
  const img = card(ctx.d, 'create').querySelector('.svc-ic img');
  assert.ok(img, 'есть картинка');
  img.dispatchEvent(new ctx.w.Event('error'));
  assert.equal(card(ctx.d, 'create').querySelector('.svc-ic img'), null);
  assert.equal(card(ctx.d, 'create').querySelector('.svc-ic').textContent, '⚙');
});

// ───────────────────────── прочее ─────────────────────────

test('активация сервера — правка servers.json: status=open + адрес, без правки кода', async () => {
  const ctx = await loadLauncher();
  ctx.patch('colonization', { status: 'open', address: 'mc.example.org:25570' });
  await ctx.refresh();
  await click(card(ctx.d, 'colonization'));
  assert.equal(play(ctx.d).disabled, false);
  assert.match(card(ctx.d, 'colonization').textContent, /Доступен/);
  assert.ok(ctx.callsOf('modsSync').length >= 1);
});

test('переключение между серверами: возврат на Create включает игру, неактивные не запускают синк', async () => {
  const ctx = await loadLauncher();
  const syncs = ctx.callsOf('modsSync').length;
  await click(card(ctx.d, 'infection'));
  assert.equal(play(ctx.d).disabled, true);
  assert.equal(ctx.callsOf('modsSync').length, syncs);
  await click(card(ctx.d, 'create'), 200);
  assert.equal(play(ctx.d).disabled, false);
});

test('обновление лаунчера: баннер, прогресс скачивания, установка', async () => {
  const { d, callsOf, cbs } = await loadLauncher({ launcherCheck: { hasUpdate: true, local: '0.5.0', remote: '0.6.0', notes: 'x' } });
  assert.ok(d.getElementById('banner').classList.contains('on'));
  assert.match(d.getElementById('bn-txt').textContent, /0\.6\.0.*0\.5\.0/);
  d.getElementById('bn-upd').click(); await sleep(30);
  assert.equal(callsOf('launcherUpdate').length, 1);
  cbs.onLauncherDl({ pct: 42 });
  assert.match(d.getElementById('bn-txt').textContent, /42%/);
});

test('окно Modrinth лежит в разделе сервера и использует id выбранного сервера', async () => {
  const { d, callsOf } = await loadLauncher();
  assert.ok(d.getElementById('sv-tools').contains(d.getElementById('mr-search')));
  d.getElementById('sv-tools-toggle').click(); await sleep(80);
  assert.ok(callsOf('modrinthInstalled').length >= 1);
});
