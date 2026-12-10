// Проверка конфигурации безопасности и согласованности проекта. Запуск: npm run check:capabilities
// В CI выполняется перед сборкой; с флагом --release дополнительно требует настоящий публичный ключ обновлений.
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const read = p => readFileSync(join(root, p), 'utf8');
const json = p => JSON.parse(read(p));
const release = process.argv.includes('--release');
const tagArg = (() => { const i = process.argv.indexOf('--tag'); return i > 0 ? process.argv[i + 1] : null; })();
const errors = [], warns = [];
const must = (cond, msg) => { if (!cond) errors.push(msg); };

// ── tauri.conf.json ──
const conf = json('src-tauri/tauri.conf.json');
must(conf.app?.withGlobalTauri === false, 'app.withGlobalTauri должен быть false (мост использует @tauri-apps/api)');
const csp = conf.app?.security?.csp;
must(typeof csp === 'string' && csp.length > 20, 'app.security.csp не задан (null)');
if (typeof csp === 'string') {
  const dir = n => (csp.split(';').map(x => x.trim()).find(x => x.startsWith(n + ' ')) || '');
  must(!/'unsafe-eval'/.test(csp), "CSP: запрещён 'unsafe-eval'");
  must(!/'unsafe-inline'/.test(dir('script-src')), "CSP: в script-src запрещён 'unsafe-inline'");
  must(/script-src 'self'/.test(csp) && /default-src 'self'/.test(csp), "CSP: нужны default-src 'self' и script-src 'self'");
  must(/object-src 'none'/.test(csp), "CSP: нужен object-src 'none'");
  must(/connect-src[^;]*ipc:/.test(csp), 'CSP: connect-src должен разрешать ipc: (иначе не работают команды)');
  must(!/https?:\/\/[^\s;]*\*/.test(csp) && !/(^|[ ;])\*($|[ ;])/.test(csp), 'CSP: никаких маскарадных источников (*)');
  must(!/fonts\.googleapis|fonts\.gstatic/.test(csp), 'CSP: шрифты должны быть локальными');
  const imgHosts = (dir('img-src').match(/https:\/\/[^\s;]+/g) || []);
  must(imgHosts.every(h => ['https://cdn.modrinth.com', 'https://raw.githubusercontent.com'].includes(h)), `CSP: img-src разрешает лишние хосты: ${imgHosts.join(' ')}`);
}
must(conf.bundle?.createUpdaterArtifacts === true, 'bundle.createUpdaterArtifacts должен быть true');
must((conf.bundle?.targets || []).includes('nsis'), 'bundle.targets должен включать nsis');
const up = conf.plugins?.updater;
must(!!up, 'plugins.updater не настроен');
must(Array.isArray(up?.endpoints) && up.endpoints.length > 0 && up.endpoints.every(e => e.startsWith('https://')), 'updater.endpoints: нужен минимум один https-адрес');
const placeholder = !up?.pubkey || /ВСТАВЬ|REPLACE/i.test(up.pubkey);
if (placeholder) (release ? errors : warns).push('updater.pubkey — заглушка: сгенерируй ключи (npx tauri signer generate) и вставь содержимое .pub файла');
else must(/^[A-Za-z0-9+/=]{60,}$/.test(up.pubkey.trim()), 'updater.pubkey выглядит не как содержимое .pub файла (одна строка base64)');

// ── capabilities ──
const cap = json('src-tauri/capabilities/default.json');
for (const p of cap.permissions) {
  must(p !== 'core:default' && !p.endsWith(':default'), `capabilities: набор ${p} слишком широкий — перечисли нужные права явно`);
  must(!/shell|fs:|http:|opener|process|os:|dialog/.test(p), `capabilities: лишнее право ${p}`);
}
must(cap.windows?.length === 1 && cap.windows[0] === 'main', 'capabilities: права только для окна main');
must(!cap.remote, 'capabilities: remote-доступ запрещён');

// ── мост ↔ команды Rust ──
const main = read('src-tauri/src/main.rs');
const registered = new Set([...main.matchAll(/commands::([a-z_0-9]+),/g)].map(m => m[1]));
const bridge = read('src/renderer/tauri-bridge.src.js');
const called = new Set([...bridge.matchAll(/call\('([a-z_0-9]+)'/g)].map(m => m[1]));
for (const c of called) must(registered.has(c), `мост вызывает команду ${c}, которой нет в generate_handler!`);
for (const c of registered) if (!called.has(c)) warns.push(`команда ${c} зарегистрирована, но мост её не вызывает`);

// ── фронтенд без eval и внешних ресурсов ──
for (const f of ['src/renderer/renderer.js', 'src/renderer/game-settings.js', 'src/renderer/season.js', 'src/renderer/tauri-bridge.src.js']) {
  const t = read(f);
  must(!/\beval\s*\(|new Function\s*\(|document\.write\s*\(/.test(t), `${f}: eval/new Function/document.write запрещены`);
}
const html = read('src/renderer/index.html');
must(!/<script(?![^>]*\bsrc=)[^>]*>\s*\S/.test(html), 'index.html: inline-скрипты запрещены CSP');
must(!/\son(click|change|input|load|error)=/i.test(html), 'index.html: inline-обработчики событий запрещены CSP');
must(!/https?:\/\/(fonts|cdn|unpkg|cdnjs)\./.test(html), 'index.html: внешние ресурсы запрещены (шрифты и библиотеки локальные)');

// ── версии: tauri.conf.json = Cargo.toml = тег релиза (иначе updater не увидит новую версию) ──
const cargoVer = (read('src-tauri/Cargo.toml').match(/^version\s*=\s*"([^"]+)"/m) || [])[1];
must(conf.version === cargoVer, `версии не совпадают: tauri.conf.json ${conf.version} ≠ src-tauri/Cargo.toml ${cargoVer}`);
if (tagArg) must(tagArg.replace(/^v/, '') === conf.version, `тег ${tagArg} не совпадает с версией приложения ${conf.version} — обнови версию в tauri.conf.json и Cargo.toml`);

// ── прочее ──
const pkg = json('package.json');
must(!('electron' in (pkg.devDependencies || {})) && !('electron-builder' in (pkg.devDependencies || {})), 'package.json: Electron больше не нужен');
// ── каталог серверов (контракт v1): статус вместо active, никаких секретов ──
const servers = json('servers.json');
const STATUS_SET = new Set(['open', 'maintenance', 'updating', 'coming', 'offline']);
const catalogText = read('servers.json').toLowerCase();
for (const word of ['"active"', '"instanceid"', 'admin', 'owner', 'password', 'token', 'secret'])
  must(!catalogText.includes(word), `servers.json: недопустимо «${word}» (нет поля active; админов, паролей и токенов в публичном каталоге быть не должно)`);
for (const sv of servers.servers) {
  must(STATUS_SET.has(sv.status), `servers.json: у «${sv.id}» status должен быть один из ${[...STATUS_SET].join(' | ')}`);
  must(sv.id && sv.name && sv.mcVersion, `servers.json: у записи ${JSON.stringify(sv.id)} нет id/name/mcVersion`);
}
must(servers.servers.filter(x => x.status === 'open').map(x => x.id).join() === 'create' || process.argv.includes('--any-open'), 'servers.json: сейчас открытым должен быть только create (для других проверок — флаг --any-open)');

// ── граница безопасности — Rust: операции с сервером обязаны вызывать require_playable ──
const rust = read('src-tauri/src/commands.rs');
const fnBody = (name) => { const m = new RegExp(`(?:pub )?async fn ${name}\\b[\\s\\S]*?\\n}\\n`).exec(rust); return m ? m[0] : null; };
for (const name of ['install_start', 'mods_sync', 'launch_inner', 'defaults_reset', 'reinstall_client']) {
  const body = fnBody(name);
  must(body && body.includes('require_playable('), `commands.rs: ${name} обязан вызывать require_playable (допуск по status + адрес) — иначе закрытый сервер можно обойти из интерфейса`);
}
must((fnBody('game_launch') || '').includes('launch_inner'), 'commands.rs: game_launch должен идти через launch_inner');
const gate = fnBody('require_playable') || '';
must(gate.includes('.access(') && !/subscription/.test(gate), 'commands.rs: require_playable решает по access() и не должен зависеть от subscription');

// ── зеркала GitHub: недоверенный транспорт, проверки хешей и подписи сохраняются ──
const mainRs = read('src-tauri/src/main.rs');
const dl = read('crates/vilauncher-core/src/downloader.rs');
const mir = read('crates/vilauncher-core/src/mirrors.rs');
must(mainRs.includes('mirrors::install('), 'main.rs: маршрутизатор GitHub не подключён (mirrors::install)');
must((dl.match(/mirrors::router\(\)/g) || []).length >= 2 && dl.includes('Need::Unverified') && dl.includes('Need::Verified'), 'downloader.rs: fetch_text и скачивание файлов должны идти через mirrors::router(), с разделением Verified/Unverified');
must(mir.includes('candidates: vec![Candidate::direct()]'), 'mirrors.rs: по умолчанию должен быть только прямой маршрут (публичные шлюзы не встраиваются)');
must(/pub fn allows[\s\S]{0,260}Gateway[\s\S]{0,120}Need::Verified/.test(mir), 'mirrors.rs: шлюз допустим только для данных с проверкой (Need::Verified)');
must(!/hash_eq\s*=\s*true|skip_hash|verify\s*=\s*false/i.test(dl), 'downloader.rs: проверки хешей ослаблять нельзя');

// ── таймеры статусов (statusUntil / openAt): только отображение ──
const rendAll = read('src/renderer/renderer.js');
const timerSrc = rendAll.slice(rendAll.indexOf('function untilMs'), rendAll.indexOf('async function loadServers'));
must(timerSrc.length > 200 && !/playable/.test(timerSrc), 'renderer.js: код таймера не должен использовать playable (отсчёт ничего не открывает)');
for (const sv of servers.servers)
  for (const key of ['statusUntil', 'openAt'])
    if (sv[key] !== undefined) must(typeof sv[key] === 'string' && /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:?\d{2})?$/.test(sv[key]), `servers.json: ${key} у «${sv.id}» должен быть ISO 8601 (ГГГГ-ММ-ДДTЧЧ:ММ[:СС][Z|±ЧЧ:ММ])`);

// ── интерфейс: допуск только из бэкенда (playable), легаси-поле каталога active не используется ──
const rend = read('src/renderer/renderer.js');
must(!/\b(srv|s|server|cur)\.active\b|curActive\s*\(/.test(rend), 'renderer.js: поле каталога active больше не существует — используй playable / status');
must(/srv\.playable !== true/.test(rend), 'renderer.js: Play должен проверять playable');
must(!/serverOnline\s*!==\s*true|serverOnline\s*===\s*false/.test(rend.slice(rend.indexOf('function updatePlayBtn'), rend.indexOf('function updatePlayBtn') + 900)), 'renderer.js: пинг (serverOnline) не должен участвовать в решении о «Играть»');

for (const w of warns) console.log('⚠ ', w);
if (errors.length) { for (const e of errors) console.log('✗ ', e); process.exit(1); }
console.log(`✓ Конфигурация в порядке (команд: ${registered.size}${warns.length ? `, предупреждений: ${warns.length}` : ''})`);
