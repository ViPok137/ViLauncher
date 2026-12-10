//! Выбор маршрута до GitHub: пробы, отклонение, кэш, failover, правила доверия и интеграция с загрузчиком.
//! «GitHub», шлюз и своё зеркало — локальные серверы с управляемым поведением.

mod common;

use common::{fast_opts, sha1_hex};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use vilauncher_core::downloader::*;
use vilauncher_core::mirrors::{self, Candidate, HostClass, MirrorConfig, MirrorKind, MirrorSelector, Need, ALL_FAILED_RU};


// ───────────────────────── управляемый сервер ─────────────────────────

#[derive(Clone)]
enum B {
    Ok(Vec<u8>),
    Status(u16),
    Hang,
    Drop,
    Delay(u64, Vec<u8>),
    Slow { body: Vec<u8>, chunk: usize, pause_ms: u64 },
    /// Заголовок с полной длиной, но тело обрывается после `send` байт.
    Truncate { body: Vec<u8>, send: usize },
}

#[derive(Clone, Copy)]
enum Strip {
    None,
    /// Шлюз: `/http://host:port/путь` → `/путь`
    Gateway,
    /// Своё зеркало: `/host:port/путь` → `/путь`
    SelfHosted,
}

#[derive(Clone)]
struct Srv {
    port: u16,
    routes: Arc<Mutex<HashMap<String, B>>>,
    default: Arc<Mutex<B>>,
    hits: Arc<Mutex<Vec<String>>>,
}

impl Srv {
    fn set(&self, path: &str, b: B) {
        self.routes.lock().unwrap().insert(path.to_string(), b);
    }
    fn set_default(&self, b: B) {
        *self.default.lock().unwrap() = b;
    }
    fn hits(&self, path: &str) -> usize {
        self.hits.lock().unwrap().iter().filter(|p| *p == path).count()
    }
    fn total(&self) -> usize {
        self.hits.lock().unwrap().len()
    }
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{}", self.port, path)
    }
}

fn key_of(path: &str, strip: Strip) -> String {
    match strip {
        Strip::None => path.to_string(),
        Strip::Gateway => path.find("://").and_then(|i| path[i + 3..].find('/').map(|j| path[i + 3 + j..].to_string())).unwrap_or_else(|| path.to_string()),
        Strip::SelfHosted => path.trim_start_matches('/').split_once('/').map(|(_, rest)| format!("/{rest}")).unwrap_or_else(|| path.to_string()),
    }
}

async fn start(strip: Strip, default: B) -> Srv {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let srv = Srv { port: listener.local_addr().unwrap().port(), routes: Default::default(), default: Arc::new(Mutex::new(default)), hits: Default::default() };
    let s2 = srv.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let s = s2.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let key = key_of(&path, strip);
                s.hits.lock().unwrap().push(key.clone());
                let b = s.routes.lock().unwrap().get(&key).cloned().unwrap_or_else(|| s.default.lock().unwrap().clone());
                let head = |code: u16, len: usize| format!("HTTP/1.1 {code} X\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n");
                match b {
                    B::Ok(body) => {
                        let _ = sock.write_all(head(200, body.len()).as_bytes()).await;
                        let _ = sock.write_all(&body).await;
                    }
                    B::Status(code) => {
                        let _ = sock.write_all(head(code, 0).as_bytes()).await;
                    }
                    B::Hang => tokio::time::sleep(Duration::from_secs(30)).await,
                    B::Drop => {}
                    B::Delay(ms, body) => {
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                        let _ = sock.write_all(head(200, body.len()).as_bytes()).await;
                        let _ = sock.write_all(&body).await;
                    }
                    B::Slow { body, chunk, pause_ms } => {
                        let _ = sock.write_all(head(200, body.len()).as_bytes()).await;
                        for c in body.chunks(chunk) {
                            if sock.write_all(c).await.is_err() {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(pause_ms)).await;
                        }
                    }
                    B::Truncate { body, send } => {
                        let _ = sock.write_all(head(200, body.len()).as_bytes()).await;
                        let _ = sock.write_all(&body[..send.min(body.len())]).await;
                    }
                }
                let _ = sock.shutdown().await;
            });
        }
    });
    srv
}

/// Три сервера: «GitHub» (прямой), шлюз и своё зеркало. Все отвечают на `/probe` небольшим телом.
struct World {
    direct: Srv,
    gw: Srv,
    selfh: Srv,
}

async fn world() -> World {
    let ok = B::Ok(b"probe-ok".to_vec());
    World { direct: start(Strip::None, ok.clone()).await, gw: start(Strip::Gateway, ok.clone()).await, selfh: start(Strip::SelfHosted, ok).await }
}

/// Конфигурация: порядок кандидатов задаётся строками `direct` / `gateway` / `self`.
fn cfg(w: &World, order: &[&str]) -> MirrorConfig {
    let mut c = MirrorConfig::default();
    c.candidates = order
        .iter()
        .map(|n| match *n {
            "direct" => Candidate::direct(),
            "gateway" => Candidate::gateway("шлюз", &format!("http://127.0.0.1:{}/", w.gw.port)),
            "self" => Candidate::self_hosted("своё", &format!("http://127.0.0.1:{}", w.selfh.port)),
            other => panic!("{other}"),
        })
        .collect();
    c.github_hosts = vec![(format!("127.0.0.1:{}", w.direct.port), HostClass::Raw)];
    c.require_https = false;
    c.raw_probe_url = w.direct.url("/probe");
    c.web_probe_url = w.direct.url("/probe");
    c.probe_timeout = Duration::from_millis(1500);
    c.cache_ttl = Duration::from_secs(60);
    c.margin_ms = 5000; // порядок важнее мелких различий в задержке
    c
}

fn kind_name(r: &mirrors::Resolved) -> &'static str {
    match r.kind {
        MirrorKind::Direct => "direct",
        MirrorKind::Gateway { .. } => "gateway",
        MirrorKind::SelfHosted { .. } => "self",
    }
}

// ───────────────────────── алгоритм выбора ─────────────────────────

#[tokio::test]
async fn healthy_direct_route_wins_and_urls_are_unchanged() {
    let w = world().await;
    let sel = MirrorSelector::new(cfg(&w, &["direct", "gateway"]));
    let url = w.direct.url("/mods/a.jar");
    let r = sel.resolve(&url, Need::Verified).await;
    assert_eq!((kind_name(&r), r.url.as_str(), r.degraded), ("direct", url.as_str(), false));
    assert!(w.direct.hits("/probe") >= 1 && w.gw.hits("/probe") >= 1, "проверены все маршруты");
}

#[tokio::test]
async fn blocked_direct_codes_are_rejected_and_the_gateway_is_used() {
    for code in [403u16, 404, 451, 500, 503] {
        let w = world().await;
        w.direct.set("/probe", B::Status(code));
        let sel = MirrorSelector::new(cfg(&w, &["direct", "gateway"]));
        let url = w.direct.url("/mods/a.jar");
        let r = sel.resolve(&url, Need::Verified).await;
        assert_eq!(kind_name(&r), "gateway", "HTTP {code} отклоняет маршрут");
        assert_eq!(r.url, format!("http://127.0.0.1:{}/{}", w.gw.port, url), "адрес переписан через шлюз");
    }
}

#[tokio::test]
async fn timeout_dropped_connection_and_refused_port_are_rejected() {
    for mode in ["hang", "drop", "refused"] {
        let w = world().await;
        let mut c = cfg(&w, &["direct", "gateway"]);
        match mode {
            "hang" => w.direct.set("/probe", B::Hang),
            "drop" => w.direct.set("/probe", B::Drop),
            _ => {
                // «GitHub» недоступен: проба идёт на закрытый порт (адрес для маршрутизации остаётся прежним)
                let closed = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
                c.raw_probe_url = format!("http://127.0.0.1:{closed}/probe");
                c.github_hosts.push((format!("127.0.0.1:{closed}"), HostClass::Raw));
            }
        }
        let sel = MirrorSelector::new(c);
        let target = if mode == "refused" { sel.config().raw_probe_url.clone() } else { w.direct.url("/mods/a.jar") };
        let r = sel.resolve(&target, Need::Verified).await;
        assert_eq!(kind_name(&r), "gateway", "{mode}");
    }
}

#[tokio::test]
async fn slow_route_is_rejected_by_speed_threshold_and_the_threshold_is_configurable() {
    let body = vec![7u8; 64 * 1024];
    let w = world().await;
    w.direct.set("/probe", B::Slow { body: body.clone(), chunk: 4096, pause_ms: 200 }); // ~20 КБ/с
    w.gw.set("/probe", B::Ok(body.clone()));
    let mut c = cfg(&w, &["direct", "gateway"]);
    c.probe_timeout = Duration::from_millis(1500);
    let sel = MirrorSelector::new(c.clone());
    assert_eq!(kind_name(&sel.resolve(&w.direct.url("/f"), Need::Verified).await), "gateway", "медленнее порога (30 КБ/с) — отклонён");
    // порог выключен → медленный маршрут допустим и, как первый по порядку, выбирается
    c.min_speed_bps = 0;
    let sel = MirrorSelector::new(c);
    assert_eq!(kind_name(&sel.resolve(&w.direct.url("/f"), Need::Verified).await), "direct");
}

#[tokio::test]
async fn tiny_probe_resources_are_judged_by_status_and_latency_only() {
    let w = world().await;
    w.direct.set("/probe", B::Delay(250, b"x".to_vec())); // отклик не мгновенный, но тело крошечное — скорость измерить нечем
    let sel = MirrorSelector::new(cfg(&w, &["direct", "gateway"]));
    assert_eq!(kind_name(&sel.resolve(&w.direct.url("/f"), Need::Verified).await), "direct");
}

#[tokio::test]
async fn latency_preference_prefers_the_earlier_route_unless_it_is_much_slower() {
    let w = world().await;
    w.direct.set("/probe", B::Delay(500, b"ok".to_vec()));
    let mut c = cfg(&w, &["direct", "gateway"]);
    c.margin_ms = 100;
    let sel = MirrorSelector::new(c.clone());
    assert_eq!(kind_name(&sel.resolve(&w.direct.url("/f"), Need::Verified).await), "gateway", "прямой намного медленнее → шлюз");
    c.margin_ms = 3000;
    let sel = MirrorSelector::new(c);
    assert_eq!(kind_name(&sel.resolve(&w.direct.url("/f"), Need::Verified).await), "direct", "в пределах допуска → порядок списка");
}

#[tokio::test]
async fn data_without_verification_never_goes_through_a_public_gateway() {
    let w = world().await;
    w.direct.set("/probe", B::Status(403));
    let sel = MirrorSelector::new(cfg(&w, &["direct", "gateway"]));
    let url = w.direct.url("/manifest.json");
    let r = sel.resolve(&url, Need::Unverified).await;
    assert!(r.degraded && kind_name(&r) == "direct" && r.url == url, "шлюзу нельзя доверить непроверяемые данные: прямой «на удачу»");
    assert_eq!(kind_name(&sel.resolve(&url, Need::Verified).await), "gateway", "а проверяемые — можно");
    assert!(sel.candidates_for(&url, Need::Unverified).await.iter().all(|c| kind_name(c) != "gateway"));
    // своё зеркало владельца — доверенный транспорт
    let sel = MirrorSelector::new(cfg(&w, &["direct", "gateway", "self"]));
    assert_eq!(kind_name(&sel.resolve(&url, Need::Unverified).await), "self");
}

#[tokio::test]
async fn non_github_urls_are_never_routed() {
    let w = world().await;
    let other = start(Strip::None, B::Ok(b"x".to_vec())).await;
    let sel = MirrorSelector::new(cfg(&w, &["direct", "gateway", "self"]));
    for url in [other.url("/mods/a.jar"), "https://example.com/x".to_string(), "https://api.modrinth.com/v2/x".to_string(), "не адрес".to_string()] {
        assert!(!sel.handles(&url), "{url}");
        let r = sel.resolve(&url, Need::Verified).await;
        assert_eq!((r.url.as_str(), r.idx), (url.as_str(), None), "{url}");
    }
    assert_eq!(w.gw.total() + w.selfh.total() + w.direct.total(), 0, "для чужих адресов не было даже проб");
}

#[tokio::test]
async fn choice_is_cached_for_the_session_and_forgotten_after_ttl_or_reset() {
    let w = world().await;
    let mut c = cfg(&w, &["direct", "gateway"]);
    c.cache_ttl = Duration::from_millis(500);
    let sel = MirrorSelector::new(c);
    let url = w.direct.url("/f");
    assert_eq!(kind_name(&sel.resolve(&url, Need::Verified).await), "direct");
    let probes = w.direct.hits("/probe");
    w.direct.set("/probe", B::Status(403));
    assert_eq!(kind_name(&sel.resolve(&url, Need::Verified).await), "direct", "внутри TTL — кэш");
    assert_eq!(w.direct.hits("/probe"), probes, "повторной пробы не было");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(kind_name(&sel.resolve(&url, Need::Verified).await), "gateway", "TTL истёк → новая проба");
    w.direct.set("/probe", B::Ok(b"ok".to_vec()));
    sel.reset();
    assert_eq!(kind_name(&sel.resolve(&url, Need::Verified).await), "direct", "после reset — проба заново");
}

#[tokio::test]
async fn failover_walks_the_remaining_routes_once_each_and_respects_trust() {
    let w = world().await;
    let sel = MirrorSelector::new(cfg(&w, &["direct", "gateway", "self"]));
    let url = w.direct.url("/f");
    let r1 = sel.resolve(&url, Need::Verified).await;
    assert_eq!(kind_name(&r1), "direct");
    // запасные маршруты идут по скорости отклика (порядок на loopback случаен), но каждый — ровно один раз
    let r2 = sel.failover(&r1, &url, Need::Verified).unwrap();
    let r3 = sel.failover(&r2, &url, Need::Verified).unwrap();
    let mut seen = vec![kind_name(&r2), kind_name(&r3)];
    seen.sort();
    assert_eq!(seen, ["gateway", "self"]);
    assert!(sel.failover(&r3, &url, Need::Verified).is_none(), "кандидаты закончились");
    // неверифицируемые данные: шлюз пропускается
    sel.reset();
    let a = sel.resolve(&url, Need::Unverified).await;
    assert_eq!(kind_name(&a), "direct");
    assert_eq!(kind_name(&sel.failover(&a, &url, Need::Unverified).unwrap()), "self");
}

#[tokio::test]
async fn when_every_probe_fails_the_direct_route_is_still_tried_as_a_last_resort() {
    let w = world().await;
    w.direct.set_default(B::Status(503));
    w.gw.set_default(B::Status(503));
    let sel = MirrorSelector::new(cfg(&w, &["direct", "gateway"]));
    let url = w.direct.url("/f");
    let r = sel.resolve(&url, Need::Verified).await;
    assert!(r.degraded && r.url == url);
}

#[test]
fn urls_are_rewritten_per_route_kind() {
    let u = reqwest::Url::parse("https://raw.githubusercontent.com/ViPok137/ViLauncher/main/mods/a%20b.jar?x=1").unwrap();
    assert_eq!(Candidate::direct().rewrite(&u), u.as_str());
    assert_eq!(Candidate::gateway("g", "https://gw.example").rewrite(&u), format!("https://gw.example/{}", u.as_str()), "слэш после префикса добавляется");
    assert_eq!(Candidate::gateway("g", "https://gw.example/p/").rewrite(&u), format!("https://gw.example/p/{}", u.as_str()));
    assert_eq!(Candidate::self_hosted("s", "https://m.example/").rewrite(&u), "https://m.example/raw.githubusercontent.com/ViPok137/ViLauncher/main/mods/a%20b.jar?x=1");
    assert!(!Candidate::gateway("g", "https://gw.example").allows(Need::Unverified) && Candidate::gateway("g", "https://gw.example").allows(Need::Verified));
    assert!(Candidate::direct().allows(Need::Unverified) && Candidate::self_hosted("s", "https://m.example").allows(Need::Unverified));
}

#[test]
fn defaults_probe_only_github_directly_and_github_hosts_are_classified() {
    let c = MirrorConfig::default();
    assert_eq!(c.candidates, vec![Candidate::direct()], "публичные шлюзы не встроены");
    let sel = MirrorSelector::new(c);
    for ok in ["https://raw.githubusercontent.com/a/b/main/x", "https://github.com/a/b/releases/download/v1/x.exe", "https://objects.githubusercontent.com/x", "https://codeload.github.com/a/b/zip/main"] {
        assert!(sel.handles(ok), "{ok}");
    }
    for no in ["http://raw.githubusercontent.com/x", "https://api.github.com/repos/a/b", "https://githubusercontent.com.evil.example/x", "https://example.com/github.com/x", "https://fonts.googleapis.com/x"] {
        assert!(!sel.handles(no), "{no}");
    }
}

#[test]
fn settings_extend_the_candidate_list_safely() {
    let mut c = MirrorConfig::default();
    c.extend_from_settings(&serde_json::json!({
        "githubMirrors": [
            { "name": "Мой шлюз", "kind": "gateway", "prefix": "https://gw.example/" },
            { "name": "Моё зеркало", "kind": "selfhosted", "base": "https://mirror.example" },
            { "name": "дубль", "kind": "gateway", "prefix": "https://gw.example/" },
            { "name": "http", "kind": "gateway", "prefix": "http://insecure.example/" },
            { "name": "с учётными данными", "kind": "selfhosted", "base": "https://user:pw@mirror.example" },
            { "name": "чужой тип", "kind": "tor", "prefix": "https://x.example/" },
            { "name": "без адреса", "kind": "gateway" }
        ],
        "githubMirrorMinSpeedBps": 123456, "githubMirrorCacheSecs": 99999, "githubMirrorProbeTimeoutSecs": 4
    }));
    let names: Vec<&str> = c.candidates.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["GitHub (напрямую)", "Мой шлюз", "Моё зеркало"]);
    assert_eq!((c.min_speed_bps, c.probe_timeout), (123456, Duration::from_secs(4)));
    assert_eq!(c.cache_ttl, Duration::from_secs(10 * 60), "значение вне допустимого диапазона игнорируется");
    // собственное зеркало, заданное при сборке
    let c = MirrorConfig::default().with_self_hosted_base(Some("https://m.example"));
    assert_eq!(c.candidates.len(), 2);
    assert_eq!(MirrorConfig::default().with_self_hosted_base(Some("http://bad")).candidates.len(), 1);
    assert_eq!(MirrorConfig::default().with_self_hosted_base(None).candidates.len(), 1);
}

// ───────────────────────── интеграция с загрузчиком ─────────────────────────

/// Глобальный маршрутизатор один на процесс — тесты с ним идут по очереди.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Installed(#[allow(dead_code)] Arc<MirrorSelector>);
impl Drop for Installed {
    fn drop(&mut self) {
        mirrors::uninstall();
    }
}
fn install(c: MirrorConfig) -> Installed {
    mirrors::install(MirrorSelector::new(c));
    Installed(mirrors::router().unwrap())
}

fn file(path: &str, url: String, body: &[u8], hashed: bool) -> RemoteFile {
    RemoteFile { path: path.into(), url, sha1: hashed.then(|| sha1_hex(body)), ..Default::default() }
}

async fn download(dir: &std::path::Path, f: RemoteFile) -> DownloadSummary {
    let plan = plan_delta(dir, &[f], SyncPolicy::Strict, 1, 1).await.unwrap();
    download_all(&build_client("t").unwrap(), &plan, &fast_opts(), &CancelToken::new(), None).await.unwrap()
}

#[tokio::test]
async fn manifest_text_fails_over_to_the_owners_mirror_but_never_to_a_public_gateway() {
    let _s = SERIAL.lock().await;
    let w = world().await;
    let _r = install(cfg(&w, &["direct", "gateway", "self"]));
    w.direct.set("/manifest.json", B::Status(503));
    w.gw.set("/manifest.json", B::Ok(b"{\"from\":\"gateway\"}".to_vec()));
    w.selfh.set("/manifest.json", B::Ok(b"{\"from\":\"self\"}".to_vec()));
    let text = fetch_text(&build_client("t").unwrap(), &w.direct.url("/manifest.json"), 0).await.unwrap();
    assert_eq!(text, "{\"from\":\"self\"}");
    assert_eq!(w.gw.hits("/manifest.json"), 0, "непроверяемые данные не прошли через шлюз");
}

#[tokio::test]
async fn text_fetch_reports_a_clear_russian_error_when_everything_fails() {
    let _s = SERIAL.lock().await;
    let w = world().await;
    let _r = install(cfg(&w, &["direct", "gateway", "self"]));
    w.direct.set("/manifest.json", B::Status(503));
    w.selfh.set("/manifest.json", B::Status(503));
    let err = fetch_text(&build_client("t").unwrap(), &w.direct.url("/manifest.json"), 0).await.unwrap_err();
    assert_eq!(err.to_string(), ALL_FAILED_RU);
    assert_eq!(ALL_FAILED_RU, "Не удалось связаться с GitHub/зеркалами, попробуйте позже или другой сетью/VPN");
}

#[tokio::test]
async fn verified_download_fails_over_to_the_gateway_when_direct_blocks_the_file() {
    let _s = SERIAL.lock().await;
    let w = world().await;
    let _r = install(cfg(&w, &["direct", "gateway"]));
    let body = b"mod-bytes".to_vec();
    w.direct.set("/mods/a.jar", B::Status(403));
    w.gw.set("/mods/a.jar", B::Ok(body.clone()));
    let dir = tempfile::tempdir().unwrap();
    let sum = download(dir.path(), file("mods/a.jar", w.direct.url("/mods/a.jar"), &body, true)).await;
    assert!(sum.failed.is_empty(), "{:?}", sum.failed.iter().map(|f| &f.error).collect::<Vec<_>>());
    assert_eq!(std::fs::read(dir.path().join("mods/a.jar")).unwrap(), body);
    assert_eq!((w.direct.hits("/mods/a.jar"), w.gw.hits("/mods/a.jar")), (1, 1), "один неудачный заход напрямую и один через шлюз");
}

#[tokio::test]
async fn a_tampering_gateway_is_caught_by_the_hash_and_the_download_fails_over_to_direct() {
    let _s = SERIAL.lock().await;
    let w = world().await;
    let _r = install(cfg(&w, &["gateway", "direct"]));            // шлюз первый по порядку
    let good = b"good-mod".to_vec();
    w.gw.set("/mods/a.jar", B::Ok(b"EVIL-MOD!".to_vec()));
    w.direct.set("/mods/a.jar", B::Ok(good.clone()));
    let dir = tempfile::tempdir().unwrap();
    let sum = download(dir.path(), file("mods/a.jar", w.direct.url("/mods/a.jar"), &good, true)).await;
    assert!(sum.failed.is_empty(), "{:?}", sum.failed.iter().map(|f| &f.error).collect::<Vec<_>>());
    assert_eq!(std::fs::read(dir.path().join("mods/a.jar")).unwrap(), good, "подменённый файл не принят");
    assert!(w.gw.hits("/mods/a.jar") >= 1 && w.direct.hits("/mods/a.jar") == 1);
}

#[tokio::test]
async fn a_tampering_gateway_without_alternatives_fails_on_the_hash_not_with_a_network_message() {
    let _s = SERIAL.lock().await;
    let w = world().await;
    w.direct.set("/probe", B::Status(403));                       // прямой маршрут недоступен
    let _r = install(cfg(&w, &["direct", "gateway"]));
    w.gw.set("/mods/a.jar", B::Ok(b"EVIL".to_vec()));
    let dir = tempfile::tempdir().unwrap();
    let sum = download(dir.path(), file("mods/a.jar", w.direct.url("/mods/a.jar"), b"good-mod", true)).await;
    assert_eq!(sum.failed.len(), 1);
    assert!(!sum.failed[0].error.contains("GitHub/зеркалами"), "несовпадение хеша — не «сеть недоступна»: {}", sum.failed[0].error);
    assert!(!dir.path().join("mods/a.jar").exists(), "подменённый файл не записан");
}

#[tokio::test]
async fn unverified_downloads_never_use_a_public_gateway() {
    let _s = SERIAL.lock().await;
    let w = world().await;
    let _r = install(cfg(&w, &["direct", "gateway"]));
    w.direct.set("/res/readme.txt", B::Status(403));
    w.gw.set("/res/readme.txt", B::Ok(b"from-gateway".to_vec()));
    let dir = tempfile::tempdir().unwrap();
    let sum = download(dir.path(), file("res/readme.txt", w.direct.url("/res/readme.txt"), b"x", false)).await;   // хеша нет
    assert_eq!(sum.failed.len(), 1);
    assert_eq!(sum.failed[0].error, ALL_FAILED_RU);
    assert_eq!(w.gw.hits("/res/readme.txt"), 0);
    assert!(!dir.path().join("res/readme.txt").exists());
}

#[tokio::test]
async fn a_genuine_404_from_github_is_not_treated_as_a_route_problem() {
    let _s = SERIAL.lock().await;
    let w = world().await;
    let _r = install(cfg(&w, &["direct", "gateway"]));
    w.direct.set("/mods/missing.jar", B::Status(404));
    w.gw.set("/mods/missing.jar", B::Ok(b"should-not-be-used".to_vec()));
    let dir = tempfile::tempdir().unwrap();
    let sum = download(dir.path(), file("mods/missing.jar", w.direct.url("/mods/missing.jar"), b"should-not-be-used", true)).await;
    assert_eq!(sum.failed.len(), 1);
    assert!(sum.failed[0].error.contains("404"), "{}", sum.failed[0].error);
    assert_eq!(w.gw.hits("/mods/missing.jar"), 0);
}

#[tokio::test]
async fn a_cut_connection_in_the_middle_of_a_download_fails_over_once() {
    let _s = SERIAL.lock().await;
    let w = world().await;
    let _r = install(cfg(&w, &["direct", "gateway"]));
    let body = vec![9u8; 50_000];
    w.direct.set("/mods/big.jar", B::Truncate { body: body.clone(), send: 10_000 });
    w.gw.set("/mods/big.jar", B::Ok(body.clone()));
    let dir = tempfile::tempdir().unwrap();
    let sum = download(dir.path(), file("mods/big.jar", w.direct.url("/mods/big.jar"), &body, true)).await;
    assert!(sum.failed.is_empty(), "{:?}", sum.failed.iter().map(|f| &f.error).collect::<Vec<_>>());
    assert_eq!(std::fs::read(dir.path().join("mods/big.jar")).unwrap(), body);
    assert!(!dir.path().join("mods/big.jar.part").exists());
    assert_eq!(w.gw.hits("/mods/big.jar"), 1);
}

#[tokio::test]
async fn non_github_downloads_ignore_the_router_completely() {
    let _s = SERIAL.lock().await;
    let w = world().await;
    let other = start(Strip::None, B::Ok(b"x".to_vec())).await;
    let _r = install(cfg(&w, &["direct", "gateway", "self"]));
    let body = b"java-archive".to_vec();
    other.set("/jre.zip", B::Ok(body.clone()));
    let dir = tempfile::tempdir().unwrap();
    let sum = download(dir.path(), file("runtime/jre.zip", other.url("/jre.zip"), &body, true)).await;
    assert!(sum.failed.is_empty());
    assert_eq!(w.gw.total() + w.selfh.total() + w.direct.total(), 0, "ни проб, ни обращений к зеркалам");
    assert_eq!(fetch_text(&build_client("t").unwrap(), &other.url("/jre.zip"), 0).await.unwrap(), "java-archive");
}

#[tokio::test]
async fn without_an_installed_router_nothing_changes() {
    let _s = SERIAL.lock().await;
    mirrors::uninstall();
    let w = world().await;
    w.direct.set("/mods/a.jar", B::Ok(b"abc".to_vec()));
    let dir = tempfile::tempdir().unwrap();
    let sum = download(dir.path(), file("mods/a.jar", w.direct.url("/mods/a.jar"), b"abc", true)).await;
    assert!(sum.failed.is_empty());
    assert_eq!(w.direct.hits("/probe"), 0, "без маршрутизатора проб нет");
}
