//! Выбор маршрута до GitHub: прямое подключение, публичные шлюзы и собственное зеркало владельца.
//!
//! Зачем: `github.com` / `raw.githubusercontent.com` в ряде сетей заблокированы, нестабильны или искусственно медленны.
//! Перед обращением к GitHub-адресам (каталог серверов, манифесты, моды, installer, обновления лаунчера) короткими пробами
//! выбирается лучший маршрут; он кэшируется на сессию, а при сбое посреди загрузки один раз выполняется переход на следующий.
//!
//! Правила безопасности (зеркало — это **недоверенный транспорт**):
//!  * после скачивания проверки хешей и подписи обновлений остаются обязательными и не ослаблены;
//!  * данные БЕЗ собственной проверки (манифесты, каталог, JSON) идут только по доверенным маршрутам:
//!    прямому и собственному зеркалу владельца. Публичный шлюз допускается лишь для файлов с известным хешем;
//!  * адреса не из GitHub никогда не проходят через шлюзы.
//!
//! По умолчанию включён только прямой маршрут. Публичные шлюзы НЕ встроены — добавляйте только проверенные
//! (`settings.json` → `githubMirrors`, либо сборочная переменная `VILAUNCHER_MIRROR_BASE` для своего зеркала).

use crate::error::CoreError;
use reqwest::Url;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// Текст ошибки, когда не удалось связаться ни напрямую, ни через зеркала.
pub const ALL_FAILED_RU: &str = "Не удалось связаться с GitHub/зеркалами, попробуйте позже или другой сетью/VPN";

/// Класс GitHub-хоста: проба и кэш выбираются отдельно (`raw` может быть недоступен при рабочем `github.com`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostClass {
    /// `raw.githubusercontent.com` — каталог, манифесты, файлы модов из репозитория.
    Raw,
    /// `github.com` и его хосты загрузки (релизы, архивы, объектное хранилище).
    Web,
}

/// Что можно проверить после скачивания: без проверки данные не должны идти через недоверенный шлюз.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// Известен хеш/подпись — подмена транспортом будет обнаружена.
    Verified,
    /// Проверить нечем (манифест, каталог, JSON).
    Unverified,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MirrorKind {
    /// Прямое подключение к GitHub (адрес без изменений). Доверенный транспорт.
    Direct,
    /// Публичный шлюз: `{prefix}{исходный https-адрес}` (стиль gh-proxy). Недоверенный транспорт.
    Gateway { prefix: String },
    /// Собственное зеркало владельца: `{base}/{хост}{путь}` (например `https://m.example/raw.githubusercontent.com/o/r/main/x`).
    /// Доверенный транспорт (управляется владельцем).
    SelfHosted { base: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub name: String,
    pub kind: MirrorKind,
}

impl Candidate {
    pub fn direct() -> Self {
        Self { name: "GitHub (напрямую)".into(), kind: MirrorKind::Direct }
    }
    pub fn gateway(name: &str, prefix: &str) -> Self {
        let p = if prefix.ends_with('/') { prefix.to_string() } else { format!("{prefix}/") };
        Self { name: name.into(), kind: MirrorKind::Gateway { prefix: p } }
    }
    pub fn self_hosted(name: &str, base: &str) -> Self {
        Self { name: name.into(), kind: MirrorKind::SelfHosted { base: base.trim_end_matches('/').to_string() } }
    }

    /// Можно ли пускать через этот маршрут данные, которые нечем проверить?
    pub fn allows(&self, need: Need) -> bool {
        !matches!(self.kind, MirrorKind::Gateway { .. }) || need == Need::Verified
    }

    /// Адрес запроса через этот маршрут (исходный адрес — GitHub).
    pub fn rewrite(&self, original: &Url) -> String {
        match &self.kind {
            MirrorKind::Direct => original.as_str().to_string(),
            MirrorKind::Gateway { prefix } => format!("{prefix}{}", original.as_str()),
            MirrorKind::SelfHosted { base } => {
                let host = original.host_str().unwrap_or("");
                let port = original.port().map(|p| format!(":{p}")).unwrap_or_default();
                let query = original.query().map(|q| format!("?{q}")).unwrap_or_default();
                format!("{base}/{host}{port}{}{query}", original.path())
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct MirrorConfig {
    /// Маршруты в порядке предпочтения (первый — обычно прямой).
    pub candidates: Vec<Candidate>,
    /// Таймаут одной пробы (2–4 с).
    pub probe_timeout: Duration,
    /// Сколько живёт выбор маршрута (на сессию: 5–15 минут).
    pub cache_ttl: Duration,
    /// Минимальная скорость в байтах/с; медленнее — маршрут отклоняется. 0 — не проверять.
    pub min_speed_bps: u64,
    /// Скорость оценивается, только если проба получила не меньше стольких байт (иначе измерить нечем).
    pub speed_min_bytes: usize,
    /// Сколько максимум читать в пробе.
    pub probe_max_bytes: usize,
    /// Предпочтение порядка: берётся первый в списке маршрут, чья задержка ≤ лучшая × factor + ms.
    pub margin_factor: f64,
    pub margin_ms: u64,
    /// Небольшие публичные ресурсы для проб (адреса GitHub; к ним применяется переписывание маршрута).
    pub raw_probe_url: String,
    pub web_probe_url: String,
    /// Какие хосты считаются GitHub (`host` или `host:port`). Только такие адреса маршрутизируются.
    pub github_hosts: Vec<(String, HostClass)>,
    /// Принимать только https (в тестах отключается).
    pub require_https: bool,
}

impl Default for MirrorConfig {
    fn default() -> Self {
        let hosts = [
            ("raw.githubusercontent.com", HostClass::Raw),
            ("github.com", HostClass::Web),
            ("codeload.github.com", HostClass::Web),
            ("objects.githubusercontent.com", HostClass::Web),
            ("release-assets.githubusercontent.com", HostClass::Web),
        ];
        Self {
            candidates: vec![Candidate::direct()],
            probe_timeout: Duration::from_secs(3),
            cache_ttl: Duration::from_secs(10 * 60),
            min_speed_bps: 30_000,
            speed_min_bytes: 16 * 1024,
            probe_max_bytes: 64 * 1024,
            margin_factor: 2.0,
            margin_ms: 300,
            raw_probe_url: "https://raw.githubusercontent.com/ViPok137/ViLauncher/main/servers.json".into(),
            web_probe_url: "https://github.com/ViPok137/ViLauncher/releases/latest".into(),
            github_hosts: hosts.iter().map(|(h, c)| (h.to_string(), *c)).collect(),
            require_https: true,
        }
    }
}

fn https_ok(u: &str) -> bool {
    crate::servers::validate_base_url(u, false)
}

impl MirrorConfig {
    /// Расширяет настройки данными из `settings.json` (`githubMirrors`, `githubMirrorMinSpeedBps`, `githubMirrorCacheSecs`,
    /// `githubMirrorProbeTimeoutSecs`). Неверные записи пропускаются с предупреждением в логе.
    ///
    /// ```json
    /// { "githubMirrors": [ { "name": "Мой шлюз", "kind": "gateway", "prefix": "https://gw.example/" },
    ///                      { "name": "Моё зеркало", "kind": "selfhosted", "base": "https://mirror.example" } ] }
    /// ```
    pub fn extend_from_settings(&mut self, settings: &serde_json::Value) {
        if let Some(list) = settings.get("githubMirrors").and_then(|v| v.as_array()) {
            for (i, item) in list.iter().enumerate() {
                let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("зеркало").trim().to_string();
                let kind = item.get("kind").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
                let cand = match kind.as_str() {
                    "gateway" => item.get("prefix").and_then(|v| v.as_str()).filter(|p| https_ok(p)).map(|p| Candidate::gateway(&name, p)),
                    "selfhosted" | "self-hosted" => item.get("base").and_then(|v| v.as_str()).filter(|b| https_ok(b)).map(|b| Candidate::self_hosted(&name, b)),
                    _ => None,
                };
                match cand {
                    Some(c) if !self.candidates.iter().any(|x| x.kind == c.kind) => self.candidates.push(c),   // дубликат по адресу, имя не важно
                    Some(_) => {}
                    None => log::warn!("[mirrors] githubMirrors[{i}] пропущена: нужен kind=gateway (prefix) или selfhosted (base), только https"),
                }
            }
        }
        if let Some(v) = settings.get("githubMirrorMinSpeedBps").and_then(|v| v.as_u64()) {
            self.min_speed_bps = v;
        }
        if let Some(v) = settings.get("githubMirrorCacheSecs").and_then(|v| v.as_u64()).filter(|v| (30..=3600).contains(v)) {
            self.cache_ttl = Duration::from_secs(v);
        }
        if let Some(v) = settings.get("githubMirrorProbeTimeoutSecs").and_then(|v| v.as_u64()).filter(|v| (1..=10).contains(v)) {
            self.probe_timeout = Duration::from_secs(v);
        }
    }

    /// Место для будущего собственного зеркала: база, заданная при сборке (`VILAUNCHER_MIRROR_BASE`).
    pub fn with_self_hosted_base(mut self, base: Option<&str>) -> Self {
        if let Some(b) = base.map(str::trim).filter(|b| !b.is_empty() && https_ok(b)) {
            let c = Candidate::self_hosted("Зеркало ViPok", b);
            if !self.candidates.iter().any(|x| x.kind == c.kind) {
                self.candidates.push(c);
            }
        }
        self
    }
}

/// Результат выбора маршрута для конкретного адреса.
#[derive(Clone, Debug)]
pub struct Resolved {
    /// Адрес, по которому нужно делать запрос.
    pub url: String,
    pub class: Option<HostClass>,
    /// Индекс маршрута в `MirrorConfig::candidates` (`None` — адрес не из GitHub, ничего не менялось).
    pub idx: Option<usize>,
    pub name: String,
    pub kind: MirrorKind,
    /// Проба не нашла рабочих маршрутов: используется прямой «на удачу».
    pub degraded: bool,
}

impl Resolved {
    fn passthrough(url: &str) -> Self {
        Self { url: url.to_string(), class: None, idx: None, name: "прямое (не GitHub)".into(), kind: MirrorKind::Direct, degraded: false }
    }
}

#[derive(Clone, Debug)]
struct Route {
    idx: usize,
    latency: Duration,
    demoted: bool,
}

struct ClassState {
    at: Instant,
    /// Принятые пробой маршруты в порядке предпочтения.
    routes: Vec<Route>,
}

pub struct MirrorSelector {
    cfg: MirrorConfig,
    client: reqwest::Client,
    state: Mutex<HashMap<HostClass, ClassState>>,
    probing: tokio::sync::Mutex<()>,
}

struct Probe {
    latency: Duration,
}

impl MirrorSelector {
    pub fn new(cfg: MirrorConfig) -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!("ViLauncher-probe/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(cfg.probe_timeout)
            .timeout(cfg.probe_timeout + Duration::from_secs(1))
            .build()
            .unwrap_or_default();
        Self { cfg, client, state: Mutex::new(HashMap::new()), probing: tokio::sync::Mutex::new(()) }
    }

    pub fn config(&self) -> &MirrorConfig {
        &self.cfg
    }

    /// Забыть выбранные маршруты: следующее обращение снова проверит все маршруты.
    pub fn reset(&self) {
        self.state.lock().unwrap().clear();
    }

    fn classify(&self, url: &str) -> Option<(Url, HostClass)> {
        let u = Url::parse(url).ok()?;
        if self.cfg.require_https && u.scheme() != "https" {
            return None;
        }
        let host = u.host_str()?;
        let hp = u.port().map(|p| format!("{host}:{p}"));
        self.cfg
            .github_hosts
            .iter()
            .find(|(h, _)| h == host || hp.as_deref() == Some(h.as_str()))
            .map(|(_, c)| (u.clone(), *c))
    }

    /// Относится ли адрес к GitHub (только такие адреса маршрутизируются).
    pub fn handles(&self, url: &str) -> bool {
        self.classify(url).is_some()
    }

    // ───────────── пробы ─────────────

    async fn probe_one(client: reqwest::Client, cfg: MirrorConfig, url: String) -> Result<Probe, String> {
        let t0 = Instant::now();
        let send = client.get(&url).header(reqwest::header::RANGE, "bytes=0-65535").header(reqwest::header::ACCEPT_ENCODING, "identity").send();
        let mut resp = match tokio::time::timeout(cfg.probe_timeout, send).await {
            Err(_) => return Err("таймаут".into()),
            Ok(Err(e)) if e.is_timeout() => return Err("таймаут".into()),
            Ok(Err(e)) if e.is_connect() => return Err("нет соединения (DNS/connect)".into()),
            Ok(Err(e)) => return Err(format!("ошибка запроса: {}", e.without_url())),
            Ok(Ok(r)) => r,
        };
        let status = resp.status();
        if !status.is_success() {
            return Err(format!("HTTP {}", status.as_u16()));
        }
        let latency = t0.elapsed();
        let body_start = Instant::now();
        let deadline = body_start + cfg.probe_timeout.saturating_sub(latency).max(Duration::from_millis(300));
        let mut bytes = 0usize;
        let mut timed_out = false;
        while bytes < cfg.probe_max_bytes {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                timed_out = true;
                break;
            }
            match tokio::time::timeout(left, resp.chunk()).await {
                Err(_) => {
                    timed_out = true;
                    break;
                }
                Ok(Ok(Some(c))) => bytes += c.len(),
                Ok(Ok(None)) => break,
                Ok(Err(_)) => return Err("сброс соединения".into()),
            }
        }
        let secs = body_start.elapsed().as_secs_f64().max(0.001);
        if bytes >= cfg.speed_min_bytes {
            let bps = (bytes as f64 / secs) as u64;
            if cfg.min_speed_bps > 0 && bps < cfg.min_speed_bps {
                return Err(format!("слишком медленно ({} КБ/с, нужно ≥ {})", bps / 1024, cfg.min_speed_bps / 1024));
            }
        } else if timed_out {
            return Err("таймаут чтения".into());
        }
        Ok(Probe { latency })
    }

    async fn probe_class(&self, class: HostClass) -> ClassState {
        let probe_url = match class {
            HostClass::Raw => &self.cfg.raw_probe_url,
            HostClass::Web => &self.cfg.web_probe_url,
        };
        let Ok(original) = Url::parse(probe_url) else {
            return ClassState { at: Instant::now(), routes: Vec::new() };
        };
        let mut set = tokio::task::JoinSet::new();
        for (i, cand) in self.cfg.candidates.iter().enumerate() {
            let (client, cfg, url) = (self.client.clone(), self.cfg.clone(), cand.rewrite(&original));
            set.spawn(async move { (i, Self::probe_one(client, cfg, url).await) });
        }
        let mut accepted: Vec<(usize, Probe)> = Vec::new();
        let mut rejected: Vec<(usize, String)> = Vec::new();
        while let Some(done) = set.join_next().await {
            match done {
                Ok((i, Ok(p))) => accepted.push((i, p)),
                Ok((i, Err(why))) => rejected.push((i, why)),
                Err(e) => log::warn!("[mirrors] задача пробы прервана: {e}"),
            }
        }
        accepted.sort_by_key(|(i, _)| *i);
        let best = accepted.iter().map(|(_, p)| p.latency).min();
        let mut routes: Vec<Route> = Vec::new();
        if let Some(best) = best {
            let limit = best.mul_f64(self.cfg.margin_factor) + Duration::from_millis(self.cfg.margin_ms);
            // первый по порядку маршрут, который не намного хуже лучшего, — основной; остальные — по скорости отклика
            let first = accepted.iter().find(|(_, p)| p.latency <= limit).map(|(i, _)| *i);
            if let Some(f) = first {
                let fp = accepted.iter().find(|(i, _)| *i == f).map(|(_, p)| p.latency).unwrap_or(best);
                routes.push(Route { idx: f, latency: fp, demoted: false });
            }
            let mut rest: Vec<&(usize, Probe)> = accepted.iter().filter(|(i, _)| Some(*i) != first).collect();
            rest.sort_by_key(|(_, p)| p.latency);
            routes.extend(rest.into_iter().map(|(i, p)| Route { idx: *i, latency: p.latency, demoted: false }));
        }
        rejected.sort_by_key(|(i, _)| *i);
        match routes.first() {
            Some(w) => log::info!(
                "[mirrors] {class:?}: выбран «{}» ({} мс); запасные: {}; отклонены: {}",
                self.cfg.candidates[w.idx].name,
                w.latency.as_millis(),
                list_or_none(routes.iter().skip(1).map(|r| format!("«{}» {} мс", self.cfg.candidates[r.idx].name, r.latency.as_millis()))),
                list_or_none(rejected.iter().map(|(i, why)| format!("«{}» — {why}", self.cfg.candidates[*i].name))),
            ),
            None => log::warn!(
                "[mirrors] {class:?}: ни один маршрут не прошёл пробу: {}",
                list_or_none(rejected.iter().map(|(i, why)| format!("«{}» — {why}", self.cfg.candidates[*i].name)))
            ),
        }
        ClassState { at: Instant::now(), routes }
    }

    async fn ensure(&self, class: HostClass) {
        let fresh = |st: &HashMap<HostClass, ClassState>| st.get(&class).map(|s| s.at.elapsed() < self.cfg.cache_ttl).unwrap_or(false);
        if fresh(&self.state.lock().unwrap()) {
            return;
        }
        let _guard = self.probing.lock().await;       // одна проба на класс за раз
        if fresh(&self.state.lock().unwrap()) {
            return;
        }
        let st = self.probe_class(class).await;
        self.state.lock().unwrap().insert(class, st);
    }

    // ───────────── выбор маршрута ─────────────

    fn make(&self, original: &Url, class: HostClass, idx: usize, degraded: bool) -> Resolved {
        let c = &self.cfg.candidates[idx];
        Resolved { url: c.rewrite(original), class: Some(class), idx: Some(idx), name: c.name.clone(), kind: c.kind.clone(), degraded }
    }

    /// Лучший маршрут для адреса. Не-GitHub адрес возвращается без изменений.
    pub async fn resolve(&self, url: &str, need: Need) -> Resolved {
        let Some((u, class)) = self.classify(url) else { return Resolved::passthrough(url) };
        self.ensure(class).await;
        let pick = {
            let st = self.state.lock().unwrap();
            st.get(&class).and_then(|s| s.routes.iter().find(|r| !r.demoted && self.cfg.candidates[r.idx].allows(need)).map(|r| r.idx))
        };
        match pick {
            Some(idx) => self.make(&u, class, idx, false),
            None => {
                // Проба не нашла подходящего маршрута: пробуем прямой «на удачу» — настоящая ошибка (если будет) станет понятным сообщением.
                let direct = self.cfg.candidates.iter().position(|c| c.kind == MirrorKind::Direct);
                match direct {
                    Some(d) => self.make(&u, class, d, true),
                    None => Resolved { degraded: true, class: Some(class), ..Resolved::passthrough(url) },
                }
            }
        }
    }

    /// Все подходящие маршруты по порядку предпочтения (для списка адресов проверки обновлений).
    pub async fn candidates_for(&self, url: &str, need: Need) -> Vec<Resolved> {
        let Some((u, class)) = self.classify(url) else { return vec![Resolved::passthrough(url)] };
        self.ensure(class).await;
        let idxs: Vec<usize> = {
            let st = self.state.lock().unwrap();
            st.get(&class).map(|s| s.routes.iter().filter(|r| !r.demoted && self.cfg.candidates[r.idx].allows(need)).map(|r| r.idx).collect()).unwrap_or_default()
        };
        if idxs.is_empty() {
            return vec![self.resolve(url, need).await];
        }
        idxs.into_iter().map(|i| self.make(&u, class, i, false)).collect()
    }

    /// Пометить маршрут негодным на время кэша (сессии).
    pub fn report_failure(&self, r: &Resolved) {
        if let (Some(class), Some(idx)) = (r.class, r.idx) {
            if let Some(st) = self.state.lock().unwrap().get_mut(&class) {
                for route in st.routes.iter_mut().filter(|x| x.idx == idx) {
                    route.demoted = true;
                }
            }
        }
    }

    /// Следующий подходящий маршрут после неудачного (используется один раз на загрузку). `original` — исходный GitHub-адрес.
    pub fn failover(&self, failed: &Resolved, original: &str, need: Need) -> Option<Resolved> {
        self.report_failure(failed);
        let (u, class) = self.classify(original)?;
        let next = {
            let st = self.state.lock().unwrap();
            st.get(&class)?.routes.iter().find(|r| !r.demoted && self.cfg.candidates[r.idx].allows(need)).map(|r| r.idx)
        }?;
        let alt = self.make(&u, class, next, false);
        log::warn!("[mirrors] переход с «{}» на «{}»", failed.name, alt.name);
        Some(alt)
    }

    // ───────────── ошибки ─────────────

    /// Стоит ли переходить на другой маршрут после этой ошибки?
    /// Сетевые сбои и блокировки — да. 404 с прямого GitHub — это «файла нет», а не проблема маршрута.
    /// Несовпадение хеша/размера через шлюз или зеркало — да (транспорт мог подменить или обрезать данные).
    pub fn should_failover(&self, e: &CoreError, via: &Resolved) -> bool {
        let through_mirror = !matches!(via.kind, MirrorKind::Direct);
        match e {
            CoreError::Http(err) => match err.status() {
                Some(s) => matches!(s.as_u16(), 403 | 408 | 429 | 451 | 500..=599) || (through_mirror && s.as_u16() == 404),
                None => err.is_timeout() || err.is_connect() || err.is_request() || err.is_body() || err.is_decode(),
            },
            CoreError::Io(_) => true,
            CoreError::HashMismatch { .. } | CoreError::SizeMismatch { .. } => through_mirror,
            _ => false,
        }
    }

    /// Окончательная ошибка: сетевая причина превращается в понятное сообщение; прочие — без изменений.
    pub fn friendly(&self, e: CoreError, via: &Resolved) -> CoreError {
        if via.class.is_some() && self.should_failover(&e, via) && !matches!(e, CoreError::HashMismatch { .. } | CoreError::SizeMismatch { .. }) {
            log::warn!("[mirrors] итог: {ALL_FAILED_RU}. Причина: {e}");
            return CoreError::other(ALL_FAILED_RU);
        }
        e
    }
}

fn list_or_none(it: impl Iterator<Item = String>) -> String {
    let v: Vec<String> = it.collect();
    if v.is_empty() { "нет".into() } else { v.join("; ") }
}

// ───────────── глобальный маршрутизатор (подключается один раз при старте приложения) ─────────────

static ROUTER: RwLock<Option<Arc<MirrorSelector>>> = RwLock::new(None);

/// Включает (или заменяет) маршрутизацию для всех загрузок `downloader`.
pub fn install(selector: MirrorSelector) {
    *ROUTER.write().unwrap() = Some(Arc::new(selector));
}

/// Выключает маршрутизацию: загрузчик снова ходит напрямую.
pub fn uninstall() {
    *ROUTER.write().unwrap() = None;
}

/// Активный маршрутизатор; без `install` поведение загрузчика не меняется.
pub fn router() -> Option<Arc<MirrorSelector>> {
    ROUTER.read().unwrap().clone()
}
