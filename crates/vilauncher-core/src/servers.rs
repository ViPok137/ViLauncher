//! Каталог серверов (`servers.json`, контракт v1) — общий для лаунчера и сайта.
//!
//! Доступ к игре определяет **только `status`** (отдельного флага `active` нет):
//!   open — доступен · maintenance — на обслуживании · updating — обновляется · coming — скоро · offline — выключен.
//! Играть, синхронизировать моды и устанавливать клиент можно, только если `status == open` **и** указан `address`.
//! Живой пинг статус не переопределяет. Единственное исключение — режим владельца (см. `access`).
//!
//! Включить или выключить сервер, добавить новый — правка `servers.json` в репозитории, лаунчер пересобирать
//! не нужно: файл скачивается при запуске и по обновлению (с кэшем на диске); без сети используется кэш, а если его нет —
//! встроенная копия `servers.default.json`. Каталоги клиентов — `instances/<id>`.

use crate::downloader::{fetch_text, HttpClient};
use crate::error::{CoreError, Result};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const DEFAULT_SERVERS_JSON: &str = include_str!("servers.default.json");
/// Версия контракта, которую понимает этот лаунчер.
pub const CATALOG_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerKind {
    #[default]
    Modded,
    Vanilla,
}

/// Статус сервера. Неизвестное или пропущенное значение читается как `offline`
/// (карточка остаётся видимой, но игра закрыта) — лучше закрыть, чем случайно пустить.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerStatus {
    Open,
    Maintenance,
    Updating,
    Coming,
    #[default]
    Offline,
}

impl<'de> Deserialize<'de> for ServerStatus {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let raw = Option::<String>::deserialize(d)?.unwrap_or_default();
        Ok(match raw.trim().to_ascii_lowercase().as_str() {
            "open" => ServerStatus::Open,
            "maintenance" => ServerStatus::Maintenance,
            "updating" => ServerStatus::Updating,
            "coming" => ServerStatus::Coming,
            "offline" => ServerStatus::Offline,
            other => {
                log::warn!("[servers] неизвестный status «{other}» — сервер считается выключенным");
                ServerStatus::Offline
            }
        })
    }
}

impl ServerStatus {
    /// Подпись на русском для интерфейса.
    pub fn label_ru(self) -> &'static str {
        match self {
            ServerStatus::Open => "Доступен",
            ServerStatus::Maintenance => "На обслуживании",
            ServerStatus::Updating => "Обновляется",
            ServerStatus::Coming => "Скоро",
            ServerStatus::Offline => "Выключен",
        }
    }

    /// Причина, по которой нельзя играть (пустая для `open`).
    pub fn reason_ru(self) -> &'static str {
        match self {
            ServerStatus::Open => "",
            ServerStatus::Maintenance => "Сервер на обслуживании — играть пока нельзя. Загляни позже.",
            ServerStatus::Updating => "Сервер обновляется — подожди немного, вход скоро откроется.",
            ServerStatus::Coming => "Сервер скоро появится в лаунчере — следи за новостями.",
            ServerStatus::Offline => "Сервер выключен — играть сейчас нельзя.",
        }
    }
}

/// Загрузчик модов.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoaderKind {
    #[default]
    NeoForge,
    Forge,
    Fabric,
    Vanilla,
}

/// Сведения о сборке модов (информативно: источник и заметка для игроков; закачка идёт по `manifestUrl`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Modpack {
    pub id: String,
    pub provider: String,
    pub project_id: String,
    pub version_id: String,
    pub mods_note: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerCfg {
    /// Идентификатор; одновременно имя каталога клиента `instances/<id>`.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Эмодзи/символ; используется, если нет `iconUrl` или он недоступен.
    #[serde(default)]
    pub icon: String,
    /// https-ссылка на картинку значка (разрешены хосты из CSP интерфейса).
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default, deserialize_with = "lenient_status")]
    pub status: ServerStatus,
    /// Версия Minecraft или `latest` (только для vanilla).
    pub mc_version: String,
    #[serde(default)]
    pub loader: Option<LoaderKind>,
    /// Версия загрузчика (для Fabric обязательна, для NeoForge/Forge — подпись версии).
    #[serde(default)]
    pub loader_version: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: ServerKind,
    /// `host[:port]` игрового сервера. Пусто — играть нельзя.
    #[serde(default)]
    pub address: String,
    /// База манифестов (`manifest.json`, `defaults.json`) этого сервера; по умолчанию — репозиторий лаунчера.
    #[serde(default)]
    pub manifest_url: Option<String>,
    #[serde(default)]
    pub modpack: Option<Modpack>,
    /// Доступ по подписке (проверяет сервер, лаунчер только показывает метку).
    #[serde(default)]
    pub subscription: bool,
    #[serde(default)]
    pub order: i32,
    /// Когда ожидается окончание текущего статуса (ISO 8601, например `2026-12-25T18:00:00+03:00`; без смещения — местное
    /// время игрока). Для `coming` — «откроется», для `updating`/`maintenance` — «до», для `offline` — «ожидаем до».
    /// ТОЛЬКО для отображения (дата и обратный отсчёт): на допуск не влияет — решает `status` + адрес.
    #[serde(default)]
    pub status_until: Option<String>,
    /// Устаревший псевдоним `statusUntil` (особенно для `coming`); используется, если `statusUntil` не задан.
    #[serde(default)]
    pub open_at: Option<String>,
}

fn lenient_status<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<ServerStatus, D::Error> {
    ServerStatus::deserialize(d)
}

/// Результат проверки допуска.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    Allowed,
    /// Играть нельзя; текст — причина на русском.
    Blocked(String),
}

#[derive(Debug, Deserialize)]
struct ServersFile {
    #[serde(default)]
    version: Option<u32>,
    #[serde(default)]
    servers: Vec<serde_json::Value>,
}

impl ServerCfg {
    pub fn is_vanilla(&self) -> bool {
        self.kind == ServerKind::Vanilla
    }

    /// Загрузчик с учётом типа сервера.
    pub fn loader_kind(&self) -> LoaderKind {
        match (self.kind, self.loader) {
            (ServerKind::Vanilla, _) => LoaderKind::Vanilla,
            (_, Some(l)) if l != LoaderKind::Vanilla => l,
            _ => LoaderKind::NeoForge,
        }
    }

    pub fn status_label(&self) -> &'static str {
        self.status.label_ru()
    }

    /// Время окончания статуса для отсчёта: `statusUntil`, а если его нет — устаревший `openAt`.
    pub fn until(&self) -> Option<&str> {
        self.status_until.as_deref().or(self.open_at.as_deref())
    }

    pub fn has_address(&self) -> bool {
        self.host_port().is_some()
    }

    /// Допуск к игре, синхронизации модов и установке клиента.
    /// Обычный игрок: `status == open` **и** есть адрес. Режим владельца (`owner_bypass`, см. лаунчер) снимает
    /// ограничение по статусу — для проверки закрытого сервера, — но адрес нужен всегда (иначе некуда заходить).
    pub fn access(&self, owner_bypass: bool) -> Access {
        if self.status != ServerStatus::Open && !owner_bypass {
            return Access::Blocked(self.status.reason_ru().to_string());
        }
        if !self.has_address() {
            return Access::Blocked("У сервера не указан адрес — играть пока нельзя.".to_string());
        }
        Access::Allowed
    }

    pub fn can_play(&self, owner_bypass: bool) -> bool {
        self.access(owner_bypass) == Access::Allowed
    }

    /// База манифестов: `manifestUrl` или `default_base`.
    pub fn manifest_base(&self, default_base: &str) -> String {
        self.manifest_url.as_deref().filter(|u| !u.trim().is_empty()).unwrap_or(default_base).trim_end_matches('/').to_string()
    }

    /// `host` и порт (по умолчанию 25565); `None`, если адрес пуст или неверен.
    pub fn host_port(&self) -> Option<(String, u16)> {
        parse_address(&self.address)
    }
}

/// Может ли игрок включить «режим владельца» (проверка закрытого сервера до открытия).
/// Список ников задаётся ТОЛЬКО при сборке (`VILAUNCHER_OWNER_NICKS`, не в публичном `servers.json`); в публичных сборках
/// он пуст, и режим недоступен. В отладочных сборках (`tauri dev`) доступен всегда.
/// Это удобство для владельца, а не защита: допуск на игровой сервер проверяет сам сервер.
pub fn owner_eligible(owner_nicks: &str, nick: Option<&str>, debug_build: bool) -> bool {
    if debug_build {
        return true;
    }
    let Some(nick) = nick.map(str::trim).filter(|n| !n.is_empty()) else { return false };
    owner_nicks.split(',').map(str::trim).filter(|x| !x.is_empty()).any(|x| x.eq_ignore_ascii_case(nick))
}

/// `id` становится именем каталога — только безопасные символы.
pub fn is_valid_id(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= 32 && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-' || *c == b'_')
}

pub fn parse_address(addr: &str) -> Option<(String, u16)> {
    let a = addr.trim();
    if a.is_empty() {
        return None;
    }
    let (host, port) = match a.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok().filter(|p| *p > 0)?),
        None => (a, 25565),
    };
    let ok = !host.is_empty() && host.len() <= 253 && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    ok.then(|| (host.to_string(), port))
}

/// База манифестов / значок должны быть https-ссылкой без учётных данных.
pub fn validate_base_url(url: &str, allow_http: bool) -> bool {
    let rest = match (url.strip_prefix("https://"), allow_http.then(|| url.strip_prefix("http://")).flatten()) {
        (Some(r), _) | (None, Some(r)) => r,
        _ => return false,
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !host.contains('@') && !url.contains(char::is_whitespace)
}

/// `YYYY-MM-DDTHH:MM[:SS[.fff]][Z|±HH:MM|±HHMM]` с проверкой диапазонов (дата-время обязательны).
pub fn valid_iso_datetime(s: &str) -> bool {
    let b = s.trim().as_bytes();
    let num = |from: usize, len: usize| -> Option<u32> {
        let part = b.get(from..from + len)?;
        part.iter().all(u8::is_ascii_digit).then(|| part.iter().fold(0u32, |a, d| a * 10 + (d - b'0') as u32))
    };
    let (Some(_y), Some(mo), Some(d), Some(h), Some(mi)) = (num(0, 4), num(5, 2), num(8, 2), num(11, 2), num(14, 2)) else { return false };
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') || b.get(10) != Some(&b'T') || b.get(13) != Some(&b':') {
        return false;
    }
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 {
        return false;
    }
    let mut i = 16;
    if b.get(i) == Some(&b':') {
        match num(i + 1, 2) {
            Some(sec) if sec <= 60 => i += 3,
            _ => return false,
        }
        if b.get(i) == Some(&b'.') {
            let digits = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            if digits == 0 || digits > 9 {
                return false;
            }
            i += 1 + digits;
        }
    }
    match b.get(i) {
        None => true,
        Some(b'Z') => i + 1 == b.len(),
        Some(b'+') | Some(b'-') => {
            let (Some(oh), Some(om)) = (num(i + 1, 2), if b.get(i + 3) == Some(&b':') { num(i + 4, 2) } else { num(i + 3, 2) }) else { return false };
            let end = if b.get(i + 3) == Some(&b':') { i + 6 } else { i + 5 };
            oh <= 23 && om <= 59 && end == b.len()
        }
        _ => false,
    }
}

fn valid_version_label(v: &str) -> bool {
    !v.is_empty() && v.len() <= 40 && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
}

fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Разбор и проверка `servers.json`. Некорректные записи пропускаются (с предупреждением в лог),
/// остальные работают; пустой результат — ошибка.
pub fn parse_servers(text: &str) -> Result<Vec<ServerCfg>> {
    parse_servers_with(text, false)
}

pub fn parse_servers_with(text: &str, allow_http: bool) -> Result<Vec<ServerCfg>> {
    let file: ServersFile = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
    if file.version.map(|v| v > CATALOG_VERSION).unwrap_or(false) {
        log::warn!("[servers] версия каталога {:?} новее поддерживаемой ({CATALOG_VERSION}) — читаю то, что понимаю", file.version);
    }
    let (mut out, mut ids): (Vec<ServerCfg>, HashSet<String>) = (Vec::new(), HashSet::new());
    for (i, raw) in file.servers.into_iter().enumerate() {
        let mut s: ServerCfg = match serde_json::from_value(raw) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("[servers] запись #{i} пропущена: {e}");
                continue;
            }
        };
        let problem = if !is_valid_id(&s.id) {
            Some("неверный id (a-z, 0-9, - и _, до 32 символов)")
        } else if s.name.trim().is_empty() || s.mc_version.trim().is_empty() {
            Some("нет name или mcVersion")
        } else if s.mc_version == "latest" && !s.is_vanilla() {
            Some("`latest` допустим только для vanilla")
        } else if s.kind == ServerKind::Modded && s.loader == Some(LoaderKind::Vanilla) {
            Some("у modded-сервера loader не может быть vanilla")
        } else if s.kind == ServerKind::Vanilla && s.loader.map(|l| l != LoaderKind::Vanilla).unwrap_or(false) {
            Some("у vanilla-сервера loader должен быть vanilla")
        } else if !ids.insert(s.id.clone()) {
            Some("повторяющийся id")
        } else if s.manifest_url.as_deref().filter(|u| !u.trim().is_empty()).map(|u| !validate_base_url(u, allow_http)).unwrap_or(false) {
            Some("manifestUrl должен быть https-ссылкой")
        } else {
            None
        };
        if let Some(p) = problem {
            log::warn!("[servers] «{}» пропущен: {p}", s.id);
            continue;
        }
        // Необязательные поля: мусор не делает сервер недоступным — просто отбрасывается.
        s.loader = Some(s.loader_kind());
        if let Some(u) = s.icon_url.clone() {
            if !validate_base_url(&u, allow_http) {
                log::warn!("[servers] «{}»: iconUrl должен быть https-ссылкой — игнорируется", s.id);
                s.icon_url = None;
            }
        }
        if let Some(v) = s.loader_version.clone() {
            if !valid_version_label(v.trim()) {
                log::warn!("[servers] «{}»: некорректный loaderVersion — игнорируется", s.id);
                s.loader_version = None;
            } else {
                s.loader_version = Some(v.trim().to_string());
            }
        }
        // statusUntil / openAt нужны только для отсчёта в интерфейсе; неверный формат просто отбрасывается, сервер не скрывается.
        for (field, name) in [(&mut s.status_until, "statusUntil"), (&mut s.open_at, "openAt")] {
            if let Some(t) = field.clone() {
                if t.trim().is_empty() || !valid_iso_datetime(&t) {
                    if !t.trim().is_empty() {
                        log::warn!("[servers] «{}»: {name} «{t}» не похож на ISO 8601 (ГГГГ-ММ-ДДTЧЧ:ММ[:СС][Z|±ЧЧ:ММ]) — игнорируется", s.id);
                    }
                    *field = None;
                } else {
                    *field = Some(t.trim().to_string());
                }
            }
        }
        if !s.address.trim().is_empty() && s.host_port().is_none() {
            log::warn!("[servers] «{}»: адрес «{}» некорректен — игра будет недоступна", s.id, s.address);
        }
        if let Some(m) = s.modpack.as_mut() {
            m.id = clip(&m.id, 80);
            m.provider = clip(&m.provider, 40);
            m.project_id = clip(&m.project_id, 80);
            m.version_id = clip(&m.version_id, 80);
            m.mods_note = clip(&m.mods_note, 400);
        }
        out.push(s);
    }
    if out.is_empty() {
        return Err(CoreError::other("В servers.json нет ни одного корректного сервера"));
    }
    out.sort_by_key(|s| s.order); // стабильная: при равном order сохраняется порядок файла
    Ok(out)
}

/// Встроенный список (запасной вариант без сети и кэша).
pub fn default_servers() -> Vec<ServerCfg> {
    parse_servers(DEFAULT_SERVERS_JSON).expect("встроенный servers.default.json корректен")
}

pub async fn fetch_servers(client: &HttpClient, base: &str) -> Result<(Vec<ServerCfg>, String)> {
    let text = fetch_text(client, &format!("{}/servers.json", base.trim_end_matches('/')), 2).await?;
    Ok((parse_servers(&text)?, text))
}

fn cache_path(launcher_dir: &Path) -> PathBuf {
    launcher_dir.join("servers.cache.json")
}

pub async fn save_servers_cache(launcher_dir: &Path, raw: &str) {
    let _ = tokio::fs::write(cache_path(launcher_dir), raw).await;
}

pub async fn load_servers_cache(launcher_dir: &Path) -> Option<Vec<ServerCfg>> {
    parse_servers(&tokio::fs::read_to_string(cache_path(launcher_dir)).await.ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(extra: &str) -> Vec<ServerCfg> {
        parse_servers(&format!(r#"{{"servers":[{{"id":"a","name":"A","mcVersion":"1.21.1","address":"h:25565"{extra}}}]}}"#)).unwrap()
    }

    #[test]
    fn embedded_defaults_match_the_contract() {
        let s = default_servers();
        assert_eq!(s.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["create", "colonization", "infection", "vanilla"]);
        let open: Vec<&str> = s.iter().filter(|x| x.status == ServerStatus::Open).map(|x| x.id.as_str()).collect();
        assert_eq!(open, ["create"], "открыт только Create");
        assert!(!DEFAULT_SERVERS_JSON.contains("\"active\"") && !DEFAULT_SERVERS_JSON.contains("instanceId"), "в контракте нет active и instanceId");
        let by = |id: &str| s.iter().find(|x| x.id == id).unwrap();
        assert_eq!((by("create").mc_version.as_str(), by("create").loader_kind(), by("create").kind), ("1.21.1", LoaderKind::NeoForge, ServerKind::Modded));
        assert_eq!(by("colonization").mc_version, "1.20.1");
        assert_eq!(by("colonization").loader_kind(), LoaderKind::Forge);
        assert!(by("vanilla").is_vanilla() && by("vanilla").subscription && by("vanilla").mc_version == "latest");
        assert_eq!(by("vanilla").loader_kind(), LoaderKind::Vanilla);
        assert!(by("create").can_play(false));
        for id in ["colonization", "infection", "vanilla"] {
            assert!(!by(id).can_play(false), "{id} закрыт");
            assert_eq!(by(id).status, ServerStatus::Coming);
        }
        assert_eq!(by("create").host_port(), Some(("subjects-emirates.gl.joinmc.link".into(), 25565)));
    }

    #[test]
    fn repo_servers_json_equals_embedded_default() {
        let root = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../servers.json")).expect("servers.json в корне репозитория");
        assert_eq!(root.replace("\r\n", "\n"), DEFAULT_SERVERS_JSON.replace("\r\n", "\n"), "servers.json в корне и встроенный servers.default.json должны совпадать");
    }

    #[test]
    fn access_is_driven_by_status_and_address() {
        use ServerStatus::*;
        for (status, label) in [(Open, "Доступен"), (Maintenance, "На обслуживании"), (Updating, "Обновляется"), (Coming, "Скоро"), (Offline, "Выключен")] {
            let mut s = one("").remove(0);
            s.status = status;
            assert_eq!(s.status_label(), label);
            if status == Open {
                assert_eq!(s.access(false), Access::Allowed);
            } else {
                match s.access(false) {
                    Access::Blocked(r) => assert!(!r.is_empty() && r.chars().any(|c| ('а'..='я').contains(&c.to_ascii_lowercase())), "причина на русском: {r}"),
                    Access::Allowed => panic!("{status:?} не должен пускать обычного игрока"),
                }
                assert!(s.can_play(true), "владелец проверяет {status:?}-сервер");
            }
        }
        // открыт, но адреса нет → играть нельзя, даже владельцу
        let mut s = one("").remove(0);
        s.status = Open;
        s.address = String::new();
        assert!(matches!(s.access(false), Access::Blocked(r) if r.contains("адрес")));
        assert!(!s.can_play(true));
        s.address = "bad host".into();
        assert!(!s.can_play(false), "некорректный адрес = нет адреса");
    }

    #[test]
    fn unknown_or_missing_status_is_closed_not_open() {
        let s = one(r#","status":"OPEN ""#);
        assert_eq!(s[0].status, ServerStatus::Open, "регистр и пробелы не важны");
        for extra in [r#","status":"party""#, "", r#","status":null"#] {
            let v = one(extra);
            assert_eq!(v[0].status, ServerStatus::Offline, "{extra:?}");
            assert!(!v[0].can_play(false));
        }
        // чужие поля (устаревшие active/instanceId) игнорируются и ничего не открывают
        let s = one(r#","active":true,"instanceId":"zzz""#);
        assert_eq!(s[0].status, ServerStatus::Offline);
    }

    #[test]
    fn contract_fields_are_parsed() {
        let s = one(r#","status":"maintenance","loader":"fabric","loaderVersion":"0.16.9","type":"modded","icon":"🧪","iconUrl":"https://raw.githubusercontent.com/ViPok137/ViLauncher/main/docs/assets/x.png",
            "subscription":true,"order":7,"manifestUrl":"https://example.org/m/","modpack":{"id":"mp","provider":"modrinth","projectId":"AbC","versionId":"v1","modsNote":"43 мода"}"#);
        let x = &s[0];
        assert_eq!((x.status, x.loader_kind(), x.loader_version.as_deref(), x.order, x.subscription), (ServerStatus::Maintenance, LoaderKind::Fabric, Some("0.16.9"), 7, true));
        assert_eq!(x.icon_url.as_deref().map(|u| u.starts_with("https://")), Some(true));
        let m = x.modpack.as_ref().unwrap();
        assert_eq!((m.provider.as_str(), m.project_id.as_str(), m.mods_note.as_str()), ("modrinth", "AbC", "43 мода"));
        assert_eq!(x.manifest_base("https://base"), "https://example.org/m");
        // сериализация для интерфейса: status строкой, camelCase
        let j = serde_json::to_value(x).unwrap();
        assert_eq!((j["status"].as_str(), j["mcVersion"].as_str(), j["loader"].as_str()), (Some("maintenance"), Some("1.21.1"), Some("fabric")));
        assert!(j.get("active").is_none() && j.get("instanceId").is_none());
    }

    #[test]
    fn loader_defaults_follow_server_type() {
        assert_eq!(one("")[0].loader_kind(), LoaderKind::NeoForge, "modded без loader → neoforge");
        let v = parse_servers(r#"{"servers":[{"id":"v","name":"V","mcVersion":"latest","type":"vanilla"}]}"#).unwrap();
        assert_eq!(v[0].loader_kind(), LoaderKind::Vanilla);
        // противоречия отбрасываются
        let bad = r#"{"servers":[
            {"id":"m","name":"M","mcVersion":"1.21.1","type":"modded","loader":"vanilla"},
            {"id":"v","name":"V","mcVersion":"latest","type":"vanilla","loader":"forge"},
            {"id":"ok","name":"OK","mcVersion":"1.21.1"}]}"#;
        assert_eq!(parse_servers(bad).unwrap().iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["ok"]);
    }

    #[test]
    fn optional_garbage_does_not_hide_a_server() {
        let s = one(r#","iconUrl":"http://evil.example/x.png","loaderVersion":"1 2;rm","status":"open""#);
        assert!(s[0].icon_url.is_none() && s[0].loader_version.is_none());
        assert!(s[0].can_play(false), "сервер остался доступным");
        let long = "x".repeat(900);
        let s = one(&format!(r#","modpack":{{"modsNote":"{long}"}}"#));
        assert_eq!(s[0].modpack.as_ref().unwrap().mods_note.chars().count(), 400);
    }

    #[test]
    fn status_until_and_open_at_are_display_only_and_validated() {
        for ok in ["2026-12-25T18:00:00+03:00", "2026-12-25T18:00:00Z", "2026-12-25T18:00", "2026-12-25T18:00:30.5-0500", "2026-12-25T00:00:00.123456789+00:00"] {
            assert!(valid_iso_datetime(ok), "{ok}");
        }
        for bad in ["", "2026-12-25", "2026-12-25 18:00", "25.12.2026", "2026-13-25T18:00", "2026-12-32T18:00", "2026-12-25T24:00", "2026-12-25T18:60",
            "2026-12-25T18:00:61", "2026-12-25T18:00:00+25:00", "2026-12-25T18:00:00+03:0", "2026-12-25T18:00:00Zjunk", "завтра", "2026-12-25T18:00:00."] {
            assert!(!valid_iso_datetime(bad), "{bad:?}");
        }
        // statusUntil — предпочтительное поле, openAt — устаревший псевдоним (используется, если statusUntil нет)
        let s = one(r#","status":"maintenance","statusUntil":" 2999-01-01T12:00:00+03:00 ""#);
        assert_eq!(s[0].until(), Some("2999-01-01T12:00:00+03:00"));
        assert_eq!(serde_json::to_value(&s[0]).unwrap()["statusUntil"], "2999-01-01T12:00:00+03:00");
        let s = one(r#","status":"coming","openAt":"2999-01-01T12:00:00Z""#);
        assert_eq!((s[0].status_until.as_deref(), s[0].until()), (None, Some("2999-01-01T12:00:00Z")));
        let s = one(r#","status":"coming","statusUntil":"2999-02-02T10:00:00Z","openAt":"2999-01-01T12:00:00Z""#);
        assert_eq!(s[0].until(), Some("2999-02-02T10:00:00Z"), "statusUntil важнее openAt");
        // допуск от дат не зависит ни в какую сторону
        for status in ["coming", "updating", "maintenance", "offline"] {
            let s = one(&format!(r#","status":"{status}","statusUntil":"2999-01-01T12:00:00Z","openAt":"2999-01-01T12:00:00Z""#));
            assert!(!s[0].can_play(false), "{status}: будущая дата ничего не открывает");
            let s = one(&format!(r#","status":"{status}","statusUntil":"2000-01-01T12:00:00Z""#));
            assert!(!s[0].can_play(false), "{status}: прошедшая дата тоже ничего не открывает");
        }
        let s = one(r#","status":"open","statusUntil":"2999-01-01T12:00:00Z""#);
        assert!(s[0].can_play(false), "дата не закрывает сервер, открытый по status");
        // мусор отбрасывается, сервер остаётся на месте
        let s = one(r#","status":"open","statusUntil":"когда-нибудь","openAt":"завтра""#);
        assert_eq!((s[0].status_until.clone(), s[0].open_at.clone(), s[0].until()), (None, None, None));
        assert!(s[0].can_play(false));
        let v = serde_json::to_value(&one("")[0]).unwrap();
        assert_eq!((v["statusUntil"].clone(), v["openAt"].clone()), (serde_json::Value::Null, serde_json::Value::Null));
    }

    #[test]
    fn enabling_a_server_is_a_config_edit() {
        let edited = DEFAULT_SERVERS_JSON
            .replacen("\"address\": \"\",\n      \"manifestUrl\": \"https://raw.githubusercontent.com/ViPok137/ViLauncher/main/servers/colonization\",", "\"address\": \"mc.example.org:25570\",\n      \"manifestUrl\": \"https://raw.githubusercontent.com/ViPok137/ViLauncher/main/servers/colonization\",", 1)
            .replacen("\"icon\": \"🏰\",\n      \"status\": \"coming\"", "\"icon\": \"🏰\",\n      \"status\": \"open\"", 1);
        assert_ne!(edited, DEFAULT_SERVERS_JSON);
        let s = parse_servers(&edited).unwrap();
        let c = s.iter().find(|x| x.id == "colonization").unwrap();
        assert_eq!(c.status, ServerStatus::Open);
        assert!(c.can_play(false), "достаточно status=open и адреса");
        assert_eq!(c.host_port(), Some(("mc.example.org".into(), 25570)));
    }

    #[test]
    fn adding_a_fifth_server_and_ordering() {
        let s = parse_servers(r#"{"servers":[
            {"id":"b","name":"B","mcVersion":"1.21.1","order":5},
            {"id":"a","name":"A","mcVersion":"1.21.1","order":2},
            {"id":"c","name":"C","mcVersion":"1.21.1","order":2}]}"#).unwrap();
        assert_eq!(s.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["a", "c", "b"], "по order, затем порядок файла");
    }

    #[test]
    fn invalid_entries_are_skipped_not_fatal() {
        let text = r#"{"version":1,"servers":[
            {"id":"../evil","name":"x","mcVersion":"1.21.1"},
            {"id":"ok","name":"OK","mcVersion":"1.21.1"},
            {"id":"ok","name":"dup","mcVersion":"1.21.1"},
            {"id":"noname","name":" ","mcVersion":"1.21.1"},
            {"id":"modlatest","name":"M","mcVersion":"latest","type":"modded"},
            {"id":"badurl","name":"U","mcVersion":"1.21.1","manifestUrl":"http://evil.example/x"},
            {"id":"creds","name":"U","mcVersion":"1.21.1","manifestUrl":"https://github.com@evil.example/x"},
            {"id":"van","name":"V","mcVersion":"latest","type":"vanilla"},
            {"id":"weird","name":"W","mcVersion":"1.21.1","type":"alien"}
        ]}"#;
        assert_eq!(parse_servers(text).unwrap().iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["ok", "van"]);
        assert!(parse_servers(r#"{"servers":[]}"#).is_err());
        assert!(parse_servers("not json").is_err());
        // более новая версия каталога читается «как получится», а не отвергается
        assert!(parse_servers(r#"{"version":9,"servers":[{"id":"a","name":"A","mcVersion":"1"}]}"#).is_ok());
    }

    #[test]
    fn owner_mode_needs_a_build_time_nick_or_a_debug_build() {
        assert!(!owner_eligible("", Some("Vik"), false), "в публичной сборке список пуст — режима нет");
        assert!(!owner_eligible("Vik,Admin", None, false));
        assert!(!owner_eligible("Vik,Admin", Some("  "), false));
        assert!(!owner_eligible("Vik,Admin", Some("Player"), false));
        assert!(owner_eligible("Vik, Admin ", Some("admin"), false), "регистр и пробелы не важны");
        assert!(owner_eligible("", None, true), "tauri dev");
        // публичный каталог не должен содержать никаких «админских» полей
        for forbidden in ["admin", "owner", "password", "token", "secret"] {
            assert!(!DEFAULT_SERVERS_JSON.to_lowercase().contains(forbidden), "в servers.json не должно быть «{forbidden}»");
        }
    }

    #[test]
    fn address_and_url_helpers() {
        assert_eq!(parse_address("play.example.com"), Some(("play.example.com".into(), 25565)));
        assert_eq!(parse_address(" host:1234 "), Some(("host".into(), 1234)));
        for bad in ["", "host:0", "host:70000", "host:abc", "ho st", ":25565", "a/b"] {
            assert_eq!(parse_address(bad), None, "{bad:?}");
        }
        assert!(validate_base_url("https://raw.githubusercontent.com/x/y/main", false));
        assert!(!validate_base_url("http://raw.githubusercontent.com/x", false));
        assert!(validate_base_url("http://127.0.0.1:8080", true));
        assert!(!validate_base_url("https://", false) && !validate_base_url("ftp://x", true) && !validate_base_url("https://a b/", false));
        let s = default_servers();
        assert_eq!(s[1].manifest_base("https://base"), "https://raw.githubusercontent.com/ViPok137/ViLauncher/main/servers/colonization");
        assert_eq!(s[3].manifest_base("https://base/"), "https://base", "vanilla без manifestUrl → база по умолчанию");
        for id in ["create", "a1", "x_y-z", "0abc"] {
            assert!(is_valid_id(id), "{id}");
        }
        for id in ["", "-a", "A", "a b", "a/b", "..", &"x".repeat(33)] {
            assert!(!is_valid_id(id), "{id:?}");
        }
    }

    #[tokio::test]
    async fn cache_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        assert!(load_servers_cache(d.path()).await.is_none());
        save_servers_cache(d.path(), DEFAULT_SERVERS_JSON).await;
        assert_eq!(load_servers_cache(d.path()).await.unwrap().len(), 4);
        save_servers_cache(d.path(), "{broken").await;
        assert!(load_servers_cache(d.path()).await.is_none(), "битый кэш игнорируется");
    }
}
