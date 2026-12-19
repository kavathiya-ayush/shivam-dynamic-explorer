//! DS Explorer's license: the trial, the paid plans, and what a copy may use (docs/design/license.md).
//!
//! WHY this shape. ReconX's licenses (the owner's earlier product) were made by a secret inside the app, so anyone could make one,
//! and its "revoked" and trial records were settings the PC kept, so editing a file undid them. Here the app can only CHECK a
//! license: the server signs a short "lease" with an Ed25519 key that exists only on the server, and the app holds the public half.
//! A lease names this PC, carries the server's own time, and lasts 14 days; the server renews it quietly while the license is
//! valid, so a refund, a revocation or a PC removed from the license ends by itself without the app obeying a flag.
//!
//! Nobody is locked out of their files: [`pro`] decides only the paid extras. The basics never ask it.
//!
//! Nothing here runs on the interface thread: the network calls are blocking and are made through [`run_in_background`].

use crate::t;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Mutex;

/// Whether licenses are in force. Off until the license server and the shop are live, so that nobody's trial runs out with no way
/// to buy: while it is off every copy has everything, makes no license request, and Settings › About says licenses are coming.
pub const LIVE: bool = true;

/// The license server (the website's functions).
const SERVER: &str = "https://shivam-dynamic.vercel.app/api/v1";
/// The plans and the checkout.
pub const SHOP_URL: &str = "https://reconx-sigma.vercel.app/dsexplorer.html";

/// The public keys that check a lease, by key id. A new key pair gets a new id here, and leases signed with the old one stay good
/// until they end. (The private half of "2026a" is only in the server's environment and the owner's password manager.)
const KEYS: &[(&str, [u8; 32])] = &[(
    "2026a",
    [
        0x6c, 0x74, 0x73, 0xe1, 0xcd, 0x08, 0x62, 0x68, 0x9c, 0xe8, 0x53, 0x87, 0x7b, 0x58, 0xc6, 0x6d, 0x5f, 0xf6, 0x0c, 0x55, 0xc5, 0x67,
        0xd6, 0xcc, 0xf7, 0x77, 0xc4, 0x37, 0x08, 0x00, 0xa7, 0x71,
    ],
)];

const DAY: i64 = 86_400;
/// Six months from the first start (the user, 2026-12-18).
pub const TRIAL_DAYS: i64 = 183;
/// How far the PC's clock may be behind the server's (time zones are not the issue: these are UTC seconds; a PC clock a little off is).
const CLOCK_SLACK: i64 = DAY;
/// A lease older than this is renewed at the next start or the next daily check.
const RENEW_AFTER: i64 = DAY;

// ---------- the lease ----------

/// What the server signed for this PC. (Some fields are the server's record, kept for a later use and for logs.)
#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Lease {
    pub v: u32,
    pub kid: String,
    /// The license's id (not its key).
    pub lic: String,
    /// "single", "team" or "trial".
    pub plan: String,
    #[serde(default)]
    pub months: u32,
    #[serde(default)]
    pub seats: u32,
    /// This PC's [`device_id`].
    pub dev: String,
    /// The server's time when it signed this.
    pub iat: i64,
    /// Until when this lease may be used without asking the server again.
    pub lease_exp: i64,
    /// The end of the paid period (or of the trial).
    pub lic_exp: i64,
    #[serde(default)]
    pub trial: bool,
    #[serde(default)]
    pub features: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub enum LeaseError {
    Malformed,
    UnknownKey,
    BadSignature,
    OtherPc,
}

/// Checks a lease's signature against `keys` and that it was made for `device`. The times are [`status`]'s.
///
/// The signature covers the lease's first part as it is written (base64url text), so the server and the app never have to agree on
/// how JSON is laid out.
pub fn verify(token: &str, keys: &[(&str, [u8; 32])], device: &str) -> Result<Lease, LeaseError> {
    let (body, sig) = token.trim().split_once('.').ok_or(LeaseError::Malformed)?;
    let json = b64url(body).ok_or(LeaseError::Malformed)?;
    let lease: Lease = serde_json::from_slice(&json).map_err(|_| LeaseError::Malformed)?;
    let sig: [u8; 64] = b64url(sig).and_then(|s| s.try_into().ok()).ok_or(LeaseError::Malformed)?;
    let key = keys.iter().find(|(id, _)| *id == lease.kid).map(|(_, k)| k).ok_or(LeaseError::UnknownKey)?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(key).map_err(|_| LeaseError::UnknownKey)?;
    key.verify_strict(body.as_bytes(), &ed25519_dalek::Signature::from_bytes(&sig)).map_err(|_| LeaseError::BadSignature)?;
    if lease.dev != device {
        return Err(LeaseError::OtherPc);
    }
    Ok(lease)
}

/// base64url without padding (RFC 4648 §5), as the server writes it. `None` for anything else.
fn b64url(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        } as u32)
    }
    let s = s.trim_end_matches('=').as_bytes();
    if s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

// ---------- the key the buyer types ----------

const KEY_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A license key as the buyer may have typed or pasted it (any case, with or without `DSX-`, spaces or dashes, O for 0, I or L for
/// 1), written the one way the server knows it: `DSX-XXXXX-XXXXX-XXXXX-XXXXX-XXXXX`. `None` when it is not a key: 24 random letters
/// (120 bits, so keys cannot be guessed) and a check letter that catches a mistyped one before anything is sent.
pub fn normalize_key(typed: &str) -> Option<String> {
    let mut s: String = typed.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_ascii_uppercase();
    // (only a prefix when it is one: the 25 letters themselves may begin with D, S and X)
    if s.len() == 28 && s.starts_with("DSX") {
        s = s[3..].to_string();
    }
    let s: String = s.chars().map(|c| match c {
        'O' => '0',
        'I' | 'L' => '1',
        c => c,
    }).collect();
    let vals: Vec<u32> = s.bytes().map(|c| KEY_ALPHABET.iter().position(|&a| a == c).map(|p| p as u32)).collect::<Option<_>>()?;
    if vals.len() != 25 || key_check(&vals[..24]) != vals[24] {
        return None;
    }
    let groups: Vec<&str> = (0..5).map(|i| &s[i * 5..i * 5 + 5]).collect();
    Some(format!("DSX-{}", groups.join("-")))
}

/// The check letter of a key's 24 letters: each letter's value times its place (1..=24), summed, modulo 32. The server makes keys
/// with the same rule.
fn key_check(vals: &[u32]) -> u32 {
    vals.iter().enumerate().map(|(i, v)| (i as u32 + 1) * v).sum::<u32>() % 32
}

// ---------- what this PC may use ----------

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// The 14 days from the first start (or the server's trial).
    Trial { days_left: i64 },
    TrialOver,
    Active { plan: String, seats: u32, until: i64 },
    /// The paid period is over.
    Expired { until: i64 },
    /// The lease ran out without the server being reached for 14 days: the next check online gives it back.
    NeedsCheck,
    /// The PC's clock is earlier than a time it already passed: fixed by setting the clock (and one check online).
    ClockBack,
}

impl Status {
    /// The paid extras are on.
    pub fn pro(&self) -> bool {
        matches!(self, Status::Trial { .. } | Status::Active { .. })
    }
}

/// Whole days from `now` to `end`, a part of a day counting as a day ("1 day left" on the last day, not 0).
fn days_until(now: i64, end: i64) -> i64 {
    ((end - now) + DAY - 1).div_euclid(DAY).max(0)
}

/// What a PC may use at `now`, from its local record and its lease (already checked by [`verify`]).
pub fn status(now: i64, local: &Local, lease: Option<&Lease>) -> Status {
    // The clock turned back past a time this PC (or the server, for this PC) already saw: not trusted until it is right again.
    let latest = local.seen.max(lease.map_or(0, |l| l.iat));
    if now + CLOCK_SLACK < latest {
        return Status::ClockBack;
    }
    if let Some(l) = lease {
        if now > l.lic_exp {
            return if l.trial { Status::TrialOver } else { Status::Expired { until: l.lic_exp } };
        }
        if now > l.lease_exp {
            return Status::NeedsCheck;
        }
        return if l.trial {
            Status::Trial { days_left: days_until(now, l.lic_exp) }
        } else {
            Status::Active { plan: l.plan.clone(), seats: l.seats, until: l.lic_exp }
        };
    }
    let start = if local.trial_start > 0 { local.trial_start } else { now };
    let end = start + TRIAL_DAYS * DAY;
    if now < end { Status::Trial { days_left: days_until(now, end) } } else { Status::TrialOver }
}

// ---------- the local record ----------

/// What a PC keeps about its license: in `license.json` in the local data folder and, for the two times, in the registry too.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Local {
    /// The first start (UTC seconds); 0 until then.
    #[serde(default)]
    pub trial_start: i64,
    /// The latest time this PC has seen: a clock earlier than it was turned back.
    #[serde(default)]
    pub seen: i64,
    #[serde(default)]
    pub lease: Option<String>,
    /// The license key on this PC, for "Remove this PC" and renewing. (The server keeps only a hash of keys; this is the buyer's own.)
    #[serde(default)]
    pub key: Option<String>,
    /// This PC's id when Windows' own cannot be read.
    #[serde(default)]
    pub fallback_id: Option<String>,
}

impl Local {
    /// The file and the registry together: the EARLIER trial start and the LATER time seen, so deleting one of them gives nothing.
    pub fn merged(file: Local, reg_start: Option<i64>, reg_seen: Option<i64>) -> Local {
        let mut l = file;
        if let Some(r) = reg_start.filter(|&r| r > 0) {
            l.trial_start = if l.trial_start > 0 { l.trial_start.min(r) } else { r };
        }
        l.seen = l.seen.max(reg_seen.unwrap_or(0));
        l
    }
}

fn record_path() -> Option<std::path::PathBuf> {
    crate::settings::local_data_dir().map(|d| d.join("license.json"))
}

fn load_local() -> Local {
    let file = record_path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice::<Local>(&b).ok()).unwrap_or_default();
    let reg = |name| rf_win::device::license_value(name).and_then(|v| v.parse::<i64>().ok());
    Local::merged(file, reg("trial_start"), reg("seen"))
}

fn save_local(l: &Local) {
    if let Some(p) = record_path() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = p.with_extension("json.tmp");
        if serde_json::to_vec_pretty(l).ok().is_some_and(|b| std::fs::write(&tmp, b).is_ok()) {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
    rf_win::device::set_license_value("trial_start", &l.trial_start.to_string());
    rf_win::device::set_license_value("seen", &l.seen.to_string());
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// This PC's id for licenses: SHA-256 over Windows' `MachineGuid` (see `rf_win::device`), so the server never sees the GUID itself.
/// When Windows' id cannot be read, a random one kept in the local record.
pub fn device_id(local: &mut Local) -> String {
    let source = match rf_win::device::machine_guid() {
        Some(g) => g,
        None => local.fallback_id.get_or_insert_with(random_id).clone(),
    };
    hex(&Sha256::digest(format!("dsx-device-v1|{source}").as_bytes()))
}

fn random_id() -> String {
    let mut h = Sha256::new();
    h.update(now().to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.update(format!("{:?}{:?}", std::thread::current().id(), std::time::Instant::now()).as_bytes());
    hex(&h.finalize())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---------- the state the interface reads ----------

struct State {
    local: Local,
    device: String,
    lease: Option<Lease>,
    busy: bool,
    /// The last thing the server said no to, or that it could not be reached, in words for the user.
    message: Option<String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = guard.get_or_insert_with(|| {
        let mut local = load_local();
        let device = device_id(&mut local);
        let lease = local.lease.as_deref().and_then(|t| verify(t, KEYS, &device).ok());
        State { local, device, lease, busy: false, message: None }
    });
    f(st)
}

/// What this PC may use now.
pub fn current() -> Status {
    if !LIVE {
        return Status::Active { plan: "free".into(), seats: 0, until: 0 };
    }
    with_state(|s| status(now(), &s.local, s.lease.as_ref()))
}

/// What the license is, in a heading and a line under it: for Settings' license card and the profile menu in the title bar.
pub fn describe() -> (String, String) {
    let date = |ts: i64| {
        chrono::DateTime::from_timestamp(ts, 0).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()).unwrap_or_default()
    };
    match current() {
        Status::Trial { days_left } => (
            format!("{} {days_left}", t!("Deneme sürümü, kalan gün:")),
            t!("Deneme süresince her özellik açık. Süre bitince DS Explorer yalnızca okunur olur: dosyalarınızı görürsünüz, işlemler için lisans gerekir.").to_string(),
        ),
        Status::TrialOver => (
            t!("Deneme süresi bitti").to_string(),
            t!("DS Explorer artık yalnızca okunur: klasörlere girip dosyaları görebilirsiniz. Kopyalama, taşıma, silme, açma ve diğer her şey için bir lisans alın.").to_string(),
        ),
        Status::Active { plan, seats, until } => (
            if plan == "team" { format!("{} · {seats} {}", t!("Ekip lisansı"), t!("bilgisayar")) } else { t!("Lisanslı").to_string() },
            format!("{} {}", t!("Geçerlilik sonu:"), date(until)),
        ),
        Status::Expired { until } => (
            t!("Lisansın süresi doldu").to_string(),
            format!("{} {}. {}", t!("Bitiş tarihi:"), date(until), t!("Yenilemek için web sitesini açın.")),
        ),
        Status::NeedsCheck => (
            t!("Lisans denetlenmeli").to_string(),
            t!("DS Explorer 14 gündür lisans sunucusuna ulaşamadı. İnternete bağlanınca lisans kendiliğinden yenilenir.").to_string(),
        ),
        Status::ClockBack => (
            t!("Bilgisayarın saati geri alınmış").to_string(),
            t!("Windows'un tarih ve saatini düzeltin; lisans bundan sonra yeniden denetlenir.").to_string(),
        ),
    }
}

/// The paid extras are on: the trial, a valid license, or licenses not in force yet ([`LIVE`]).
pub fn pro() -> bool {
    !LIVE || current().pro()
}

/// Read-only mode: the trial or the license has ended, or the clock was turned back past a time already seen. Folders can be
/// entered and looked at; nothing is copied, moved, deleted, renamed, made, opened or sent (the owner, 2026-12-19). A PC that only
/// could not reach the server for 14 days (NeedsCheck: a laptop kept offline) is not locked: its trial or license has not ended.
pub fn read_only() -> bool {
    LIVE && matches!(current(), Status::TrialOver | Status::Expired { .. } | Status::ClockBack)
}

/// Brings Windows' layer in line with [`read_only`] (rf_win::readonly stops every file operation and every opening there).
fn apply_lock() {
    let on = read_only();
    if rf_win::readonly::on() != on {
        log::info!("license: read-only mode {}", if on { "on" } else { "off" });
    }
    rf_win::readonly::set(on);
}

/// `true`, after saying why, when read-only mode stops what the user just asked for: `if license::blocked(cx) { return; }` at the
/// top of an action. One card at a time, with a button that opens the shop.
pub fn blocked(cx: &mut gpui_kit::App) -> bool {
    if !read_only() {
        return false;
    }
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(4)) {
        *last = Some(std::time::Instant::now());
        let (title, _) = describe();
        crate::status_center::notice(
            cx,
            title,
            t!("DS Explorer şu an yalnızca okunur: klasörlere girip dosyaları görebilirsiniz, ama kopyalama, taşıma, silme, açma ve diğer işlemler bir lisans gerektirir.").to_string(),
            Some((t!("Lisans al").to_string(), std::rc::Rc::new(|cx: &mut gpui_kit::App| open_shop(cx)))),
        );
    }
    true
}

/// "Buy a license" (or "Extend", on a PC that holds one): the shop opens with this PC's id, and this PC then asks the server every
/// few seconds whether an order from it was paid since; when it was, it activates the key itself (no key to copy: the owner,
/// 2026-12-19, "the full payment system in the explorer"), or, when the order extended the license it already holds, takes the new
/// end date from the server. It says so in the window, and stops after [`CLAIM_FOR`] or once the payment was found.
pub fn open_shop(cx: &mut gpui_kit::App) {
    if !LIVE {
        return;
    }
    let device = with_state(|s| s.device.clone());
    let url = format!("{SHOP_URL}?d={device}");
    std::thread::spawn(move || {
        let _ = rf_win::shell::open(std::path::Path::new(&url));
    });
    claim(cx, device);
}

/// How long [`open_shop`] waits for the payment.
const CLAIM_FOR: std::time::Duration = std::time::Duration::from_secs(30 * 60);

fn claim(cx: &mut gpui_kit::App, device: String) {
    static WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // (Buy pressed twice: one wait is enough)
    if WAITING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    // only an order made after this press counts (a little earlier: the PC's clock may run ahead of the server's), so an order paid
    // an hour ago is not taken for the one about to be paid
    let since = now() - 10 * 60;
    cx.spawn(async move |cx| {
        let started = std::time::Instant::now();
        let mut found = None;
        while started.elapsed() < CLAIM_FOR {
            cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
            let d = device.clone();
            found = cx.background_executor().spawn(async move { claim_once(&d, since) }).await;
            if found.is_some() {
                break;
            }
        }
        WAITING.store(false, std::sync::atomic::Ordering::SeqCst);
        let Some(extended) = found else { return };
        apply_lock();
        let _ = cx.update(|cx| {
            crate::ferry::apply(cx);
            announce(cx, extended);
            cx.refresh_windows();
        });
    })
    .detach();
}

/// One question to the server. `Some(true)`: the license this PC holds was extended; `Some(false)`: a new key came and was
/// activated (or refused, which [`message`] then says); `None`: nothing paid yet.
fn claim_once(device: &str, since: i64) -> Option<bool> {
    let Reply::Key(key) = post("claim", &serde_json::json!({ "device": device, "since": since })) else { return None };
    let held = with_state(|s| s.local.key.clone());
    if held.as_deref() == Some(key.as_str()) {
        log::info!("license: the license of this PC was extended; renewing its lease");
        // the same license, longer: a new lease carries its new end
        if let Reply::Lease(token) = post("refresh", &request_body(Some(&key))) {
            take_lease(&token);
        }
        Some(true)
    } else {
        log::info!("license: the order paid from this PC was found; activating");
        activate_work(key);
        Some(false)
    }
}

/// After paying: the window comes to the front and says what happened.
fn announce(cx: &mut gpui_kit::App, extended: bool) {
    let (title, desc) = describe();
    let head = match (current().pro(), extended) {
        (true, true) => t!("Lisansınız uzatıldı").to_string(),
        (true, false) => t!("Lisansınız etkinleştirildi").to_string(),
        (false, _) => message().unwrap_or(title),
    };
    crate::status_center::done_notice(cx, format!("{head} · {desc}"));
    if let Some(w) = cx.windows().into_iter().next() {
        let _ = w.update(cx, |_, window, _| window.activate_window());
    }
}

pub fn busy() -> bool {
    LIVE && with_state(|s| s.busy)
}

pub fn message() -> Option<String> {
    if !LIVE {
        return None;
    }
    with_state(|s| s.message.clone())
}

/// This PC's id as the license server knows it, shortened for people: the first 16 digits of [`device_id`] in groups of four, what
/// the profile menu shows and support asks for.
pub fn machine_id() -> String {
    let id = with_state(|s| s.device.clone());
    id.chars().take(16).collect::<Vec<_>>().chunks(4).map(|c| c.iter().collect::<String>().to_uppercase()).collect::<Vec<_>>().join("-")
}

/// The key this PC was activated with, as `DSX-…`.
pub fn key() -> Option<String> {
    if !LIVE {
        return None;
    }
    with_state(|s| s.local.key.clone())
}

// ---------- talking to the server (blocking: off the interface thread only) ----------

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    lease: Option<String>,
    /// /claim's answer: the key of an order paid from this PC.
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

enum Reply {
    Lease(String),
    Key(String),
    No(String),
    Unreachable,
}

fn post(path: &str, body: &serde_json::Value) -> Reply {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(10))).http_status_as_error(false).build().into();
    let body = serde_json::to_vec(body).unwrap_or_default();
    let resp = agent
        .post(format!("{SERVER}/{path}"))
        .header("User-Agent", format!("dsexplorer/{}", crate::installer::version()))
        .content_type("application/json")
        .send(&body[..]);
    let Ok(mut resp) = resp else { return Reply::Unreachable };
    let status = resp.status().as_u16();
    let Some(answer) = resp.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str::<Answer>(&t).ok()) else {
        return Reply::Unreachable;
    };
    match (status, answer.lease, answer.key, answer.error) {
        (200, Some(lease), _, _) => Reply::Lease(lease),
        (200, None, Some(key), _) => Reply::Key(key),
        (500.., _, _, _) => Reply::Unreachable,
        (_, _, _, Some(e)) => Reply::No(e),
        _ => Reply::Unreachable,
    }
}

/// The server's reasons, in words for the user.
fn refusal_text(code: &str) -> String {
    match code {
        "unknown_key" => t!("Bu lisans anahtarı bulunamadı. Satın alma e-postanızdaki anahtarı yapıştırın.").to_string(),
        "seats_full" => t!("Bu lisans izin verdiği tüm bilgisayarlarda kullanılıyor. Birini web sitesinden ya da o bilgisayardaki DS Explorer'dan kaldırın.").to_string(),
        "expired" => t!("Bu lisansın süresi doldu. Web sitesinden yenileyebilirsiniz.").to_string(),
        "revoked" => t!("Bu lisans geçersiz kılındı. Bir yanlışlık olduğunu düşünüyorsanız bizimle iletişime geçin.").to_string(),
        "too_many_moves" => t!("Bu lisans bu ay çok kez başka bilgisayara taşındı. Gelecek ay yeniden deneyin ya da bizimle iletişime geçin.").to_string(),
        "rate_limited" => t!("Çok fazla deneme yapıldı. Birkaç dakika sonra yeniden deneyin.").to_string(),
        _ => t!("Lisans sunucusu isteği kabul etmedi.").to_string(),
    }
}

fn unreachable_text() -> String {
    t!("Lisans sunucusuna ulaşılamadı. İnternet bağlantınızı denetleyip yeniden deneyin.").to_string()
}

/// A lease the server gave: checked, kept, and in force at once. False when it does not check out (it is then not kept).
fn take_lease(token: &str) -> bool {
    with_state(|s| match verify(token, KEYS, &s.device) {
        Ok(lease) => {
            s.local.seen = s.local.seen.max(lease.iat);
            s.local.lease = Some(token.to_string());
            s.lease = Some(lease);
            save_local(&s.local);
            true
        }
        Err(e) => {
            log::warn!("license: the server's lease did not check out: {e:?}");
            false
        }
    })
}

fn request_body(key: Option<&str>) -> serde_json::Value {
    with_state(|s| {
        serde_json::json!({
            "key": key,
            "device": s.device,
            "name": rf_win::device::computer_name(),
            "version": crate::installer::version(),
            "lease": s.local.lease,
        })
    })
}

/// At every start (in the background): the first start is written down, the time seen moves on, and a lease older than a day is
/// renewed (or the trial registered with the server, which keeps a reinstall from starting a new trial).
fn startup_work() {
    let t = now();
    let (has_key, renew) = with_state(|s| {
        if s.local.trial_start == 0 {
            s.local.trial_start = t;
        }
        // (only forward: a clock turned back must not lower it)
        s.local.seen = s.local.seen.max(t);
        save_local(&s.local);
        // (a license that ran out is asked about at every start, not once a day: it may have been extended from another PC)
        let ended = s.lease.as_ref().is_some_and(|l| !l.trial && l.lic_exp <= t);
        let renew = ended || s.lease.as_ref().is_none_or(|l| t - l.iat >= RENEW_AFTER);
        (s.local.key.is_some(), renew)
    });
    if !renew {
        return;
    }
    let path = if has_key { "refresh" } else { "trial" };
    let key = with_state(|s| s.local.key.clone());
    match post(path, &request_body(key.as_deref())) {
        Reply::Lease(token) => {
            take_lease(&token);
        }
        // the server no longer renews it (expired, refunded, removed from this PC): the lease runs out on its own
        Reply::No(code) => log::info!("license: {path} refused: {code}"),
        Reply::Unreachable | Reply::Key(_) => log::info!("license: the server could not be reached for {path}"),
    }
}

/// Activates this PC with a key the user gave. Blocking.
fn activate_work(typed: String) {
    let Some(key) = normalize_key(&typed) else {
        with_state(|s| s.message = Some(t!("Bu bir DS Explorer lisans anahtarı değil. Anahtar DSX- ile başlar ve 25 harf ile rakamdan oluşur.").to_string()));
        return;
    };
    let reply = post("activate", &request_body(Some(&key)));
    with_state(|s| s.message = None);
    match reply {
        Reply::Lease(token) => {
            if take_lease(&token) {
                with_state(|s| {
                    s.local.key = Some(key);
                    save_local(&s.local);
                });
            } else {
                with_state(|s| s.message = Some(t!("Sunucunun yanıtı doğrulanamadı. DS Explorer'ı güncelleyip yeniden deneyin.").to_string()));
            }
        }
        Reply::No(code) => with_state(|s| s.message = Some(refusal_text(&code))),
        Reply::Unreachable | Reply::Key(_) => with_state(|s| s.message = Some(unreachable_text())),
    }
}

/// Gives this PC's seat back to the license. Blocking. The lease and the key are forgotten only once the server agreed, so a
/// failed attempt leaves the PC as it was.
fn deactivate_work() {
    let key = with_state(|s| s.local.key.clone());
    let Some(key) = key else { return };
    match post("deactivate", &request_body(Some(&key))) {
        Reply::Unreachable => with_state(|s| s.message = Some(unreachable_text())),
        // ("not_active": the server had already let it go; either way this PC no longer holds the seat)
        Reply::Lease(_) | Reply::Key(_) | Reply::No(_) => with_state(|s| {
            s.local.key = None;
            s.local.lease = None;
            s.lease = None;
            s.message = None;
            save_local(&s.local);
        }),
    }
}

/// Runs `work` off the interface thread with the busy mark on, and redraws the windows when it is done.
fn run_in_background(cx: &mut gpui_kit::App, work: impl FnOnce() + Send + 'static) {
    if !LIVE || with_state(|s| std::mem::replace(&mut s.busy, true)) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().spawn(async move { work() }).await;
        with_state(|s| s.busy = false);
        apply_lock();
        cx.update(|cx| {
            // Ferry runs only outside read-only mode
            crate::ferry::apply(cx);
            cx.refresh_windows();
        });
    })
    .detach();
}

/// At the start of the app: the lock from what this PC already knows (before the server answers), the server asked, and then the
/// lock looked at again every few minutes (a trial ends while the app is open) and the lease renewed every few hours.
pub fn start(cx: &mut gpui_kit::App) {
    if !LIVE {
        return;
    }
    apply_lock();
    run_in_background(cx, startup_work);
    cx.spawn(async move |cx| {
        let mut ticks = 0u32;
        loop {
            cx.background_executor().timer(std::time::Duration::from_secs(5 * 60)).await;
            ticks += 1;
            let was = rf_win::readonly::on();
            apply_lock();
            let renew = ticks % 72 == 0;
            let changed = was != rf_win::readonly::on();
            let _ = cx.update(|cx| {
                if renew {
                    run_in_background(cx, startup_work);
                }
                if changed {
                    crate::ferry::apply(cx);
                    cx.refresh_windows();
                }
            });
        }
    })
    .detach();
}

/// Settings › About › "Paste license key": the key on the clipboard.
pub fn activate_from_clipboard(cx: &mut gpui_kit::App) {
    let typed = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
    // nothing like a key copied: said at once, where the button is, instead of asking the server
    if normalize_key(&typed).is_none() {
        with_state(|s| s.message = Some(t!("Panoda lisans anahtarı yok. Ödeme sayfasındaki DSX- ile başlayan anahtarı kopyalayın, sonra Anahtarı yapıştır'a basın.").to_string()));
        cx.refresh_windows();
        return;
    }
    run_in_background(cx, move || activate_work(typed));
}

pub fn deactivate(cx: &mut gpui_kit::App) {
    run_in_background(cx, deactivate_work);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway key pair made for these tests only (its private half was not kept): the leases below were signed with it.
    const TEST_KEYS: &[(&str, [u8; 32])] = &[(
        "test",
        [
            0x50, 0xeb, 0x8f, 0x8e, 0x1f, 0x63, 0x80, 0x5d, 0x6c, 0x2a, 0xfe, 0x7d, 0xaf, 0xb7, 0x5e, 0x9b, 0xf1, 0x0a, 0xcf, 0xed, 0x98,
            0x26, 0x6c, 0x3c, 0xbf, 0xd5, 0xe3, 0xd8, 0xc7, 0x89, 0xef, 0xa8,
        ],
    )];
    // team, 10 PCs, 12 months, for "dev-a", signed at 1_800_000_000, the lease for 14 days, the license for 365
    const GOOD: &str = "eyJ2IjoxLCJraWQiOiJ0ZXN0IiwibGljIjoiTF90ZXN0IiwicGxhbiI6InRlYW0iLCJtb250aHMiOjEyLCJzZWF0cyI6MTAsImRldiI6ImRldi1hIiwiaWF0IjoxODAwMDAwMDAwLCJsZWFzZV9leHAiOjE4MDEyMDk2MDAsImxpY19leHAiOjE4MzE1MzYwMDAsInRyaWFsIjpmYWxzZSwiZmVhdHVyZXMiOlsicHJvIl19.8wjSa1qyd6Mer9uTbGKtM6ZuOuSdH1aDiuhP2mtcBAvTCMcVscmpsTQHS2KjjeusaHS5Hqi-z4qcRRryWXzCDQ";
    // the server's 14-day trial for "dev-a"
    const TRIAL: &str = "eyJ2IjoxLCJraWQiOiJ0ZXN0IiwibGljIjoiTF90ZXN0IiwicGxhbiI6InRyaWFsIiwibW9udGhzIjowLCJzZWF0cyI6MSwiZGV2IjoiZGV2LWEiLCJpYXQiOjE4MDAwMDAwMDAsImxlYXNlX2V4cCI6MTgwMTIwOTYwMCwibGljX2V4cCI6MTgwMTIwOTYwMCwidHJpYWwiOnRydWUsImZlYXR1cmVzIjpbInBybyJdfQ.0hjYu44RxT2NTLVALEr7vuDStm5utV4e4IV92daTuxaMAzw5F3bpfWmVlSAWkovvaJ_PsDM25NAAtY67u8wgDw";
    // GOOD's content with the key id "zzz", correctly signed
    const OTHER_KID: &str = "eyJ2IjoxLCJraWQiOiJ6enoiLCJsaWMiOiJMX3Rlc3QiLCJwbGFuIjoidGVhbSIsIm1vbnRocyI6MTIsInNlYXRzIjoxMCwiZGV2IjoiZGV2LWEiLCJpYXQiOjE4MDAwMDAwMDAsImxlYXNlX2V4cCI6MTgwMTIwOTYwMCwibGljX2V4cCI6MTgzMTUzNjAwMCwidHJpYWwiOmZhbHNlLCJmZWF0dXJlcyI6WyJwcm8iXX0._709QUpYLIl0SBepUYrLw8xIJS5AMkp_4H28ngRWW_-0TrAJAZ53LBOTuj0ka7VyzxjOsAeipTXvBVTqJQwkDw";
    const T0: i64 = 1_800_000_000;

    #[test]
    fn a_lease_the_server_signed_for_this_pc_is_taken() {
        let l = verify(GOOD, TEST_KEYS, "dev-a").unwrap();
        assert_eq!((l.plan.as_str(), l.seats, l.months, l.trial), ("team", 10, 12, false));
        assert_eq!((l.iat, l.lease_exp, l.lic_exp), (T0, T0 + 14 * DAY, T0 + 365 * DAY));
    }

    #[test]
    fn a_lease_for_another_pc_a_changed_one_or_an_unknown_key_is_refused() {
        assert_eq!(verify(GOOD, TEST_KEYS, "dev-b"), Err(LeaseError::OtherPc));
        assert_eq!(verify(OTHER_KID, TEST_KEYS, "dev-a"), Err(LeaseError::UnknownKey));
        // the real keys do not take a lease signed with the test key
        assert_eq!(verify(GOOD, KEYS, "dev-a"), Err(LeaseError::UnknownKey));
        // one letter of the content changed ("seats":10 → 90): the signature no longer matches
        let (body, sig) = GOOD.split_once('.').unwrap();
        let json = String::from_utf8(b64url(body).unwrap()).unwrap().replace("\"seats\":10", "\"seats\":90");
        let forged = format!("{}.{sig}", b64url_encode(json.as_bytes()));
        assert_eq!(verify(&forged, TEST_KEYS, "dev-a"), Err(LeaseError::BadSignature));
        // the signature of another lease
        let other_sig = TRIAL.split_once('.').unwrap().1;
        assert_eq!(verify(&format!("{body}.{other_sig}"), TEST_KEYS, "dev-a"), Err(LeaseError::BadSignature));
        for junk in ["", ".", "abc", "abc.def", "e30.AAAA"] {
            assert_eq!(verify(junk, TEST_KEYS, "dev-a"), Err(LeaseError::Malformed), "{junk:?}");
        }
    }

    fn b64url_encode(b: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for chunk in b.chunks(3) {
            let n = chunk.iter().enumerate().fold(0u32, |n, (i, &x)| n | (x as u32) << (16 - 8 * i));
            for i in 0..=chunk.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        out
    }

    #[test]
    fn base64url_reads_what_it_writes() {
        for s in ["", "a", "ab", "abc", "abcd", "{\"v\":1}", "ü→✓"] {
            assert_eq!(b64url(&b64url_encode(s.as_bytes())).unwrap(), s.as_bytes(), "{s:?}");
        }
        assert_eq!(b64url("a"), None);
        assert_eq!(b64url("ab+c"), None, "plain base64's + is not base64url");
    }

    #[test]
    fn a_paid_license_works_until_its_end_and_needs_a_check_every_14_days() {
        let lease = verify(GOOD, TEST_KEYS, "dev-a").unwrap();
        let local = Local { trial_start: T0 - 100 * DAY, seen: T0, ..Default::default() };
        let active = Status::Active { plan: "team".into(), seats: 10, until: T0 + 365 * DAY };
        assert_eq!(status(T0 + DAY, &local, Some(&lease)), active);
        assert!(status(T0 + DAY, &local, Some(&lease)).pro());
        // offline for longer than the lease: back after one check online
        assert_eq!(status(T0 + 15 * DAY, &local, Some(&lease)), Status::NeedsCheck);
        assert!(!Status::NeedsCheck.pro());
        assert_eq!(status(T0 + 366 * DAY, &local, Some(&lease)), Status::Expired { until: T0 + 365 * DAY });
    }

    #[test]
    fn the_trial_lasts_six_months_from_the_first_start() {
        let local = Local { trial_start: T0, seen: T0, ..Default::default() };
        assert_eq!(status(T0, &local, None), Status::Trial { days_left: TRIAL_DAYS });
        assert_eq!(status(T0 + (TRIAL_DAYS - 1) * DAY + 1, &local, None), Status::Trial { days_left: 1 }, "the last part of a day still counts");
        assert_eq!(status(T0 + TRIAL_DAYS * DAY, &local, None), Status::TrialOver);
        assert!(!Status::TrialOver.pro());
        // the very first start, before it is written down
        assert_eq!(status(T0, &Local::default(), None), Status::Trial { days_left: TRIAL_DAYS });
        // the server's trial lease
        let trial = verify(TRIAL, TEST_KEYS, "dev-a").unwrap();
        assert_eq!(status(T0 + 2 * DAY, &local, Some(&trial)), Status::Trial { days_left: 12 });
        assert_eq!(status(T0 + 15 * DAY, &local, Some(&trial)), Status::TrialOver);
    }

    #[test]
    fn turning_the_clock_back_does_not_bring_the_trial_or_a_license_back() {
        let local = Local { trial_start: T0, seen: T0 + (TRIAL_DAYS + 6) * DAY, ..Default::default() };
        assert_eq!(status(T0 + DAY, &local, None), Status::ClockBack);
        assert!(!Status::ClockBack.pro());
        // a few hours off is not tampering
        assert_eq!(status(T0 + (TRIAL_DAYS + 6) * DAY - 3600, &local, None), Status::TrialOver);
        // the server's own time in a lease counts too, even when the local record was deleted
        let lease = verify(GOOD, TEST_KEYS, "dev-a").unwrap();
        assert_eq!(status(T0 - 30 * DAY, &Local::default(), Some(&lease)), Status::ClockBack);
    }

    #[test]
    fn deleting_the_file_or_the_registry_value_does_not_restart_the_trial() {
        let file = Local { trial_start: T0 + 5 * DAY, seen: T0 + 6 * DAY, ..Default::default() };
        let m = Local::merged(file.clone(), Some(T0), Some(T0 + 9 * DAY));
        assert_eq!((m.trial_start, m.seen), (T0, T0 + 9 * DAY), "the earlier start and the later time seen");
        assert_eq!(Local::merged(Local::default(), Some(T0), Some(T0)).trial_start, T0, "the file deleted: the registry's start");
        assert_eq!(Local::merged(file.clone(), None, None), file, "the registry deleted: the file's");
        assert_eq!(Local::merged(file.clone(), Some(0), None).trial_start, file.trial_start);
    }

    /// A key with the right check letter, made the server's way.
    fn make_key(letters: &str) -> String {
        let vals: Vec<u32> = letters.bytes().map(|c| KEY_ALPHABET.iter().position(|&a| a == c).unwrap() as u32).collect();
        format!("{letters}{}", KEY_ALPHABET[key_check(&vals) as usize] as char)
    }

    #[test]
    fn a_key_is_read_however_it_was_typed_and_a_mistyped_one_is_caught() {
        let raw = make_key("7KQ2MW9TXR4HJBN0PZ5CV8DE");
        let want = format!("DSX-{}-{}-{}-{}-{}", &raw[0..5], &raw[5..10], &raw[10..15], &raw[15..20], &raw[20..25]);
        assert_eq!(normalize_key(&want).as_deref(), Some(want.as_str()));
        assert_eq!(normalize_key(&raw.to_lowercase()).as_deref(), Some(want.as_str()));
        assert_eq!(normalize_key(&format!("  dsx {} ", want[4..].replace('-', " "))).as_deref(), Some(want.as_str()));
        // O for 0
        assert_eq!(normalize_key(&want.replace('0', "O")).as_deref(), Some(want.as_str()));
        // one letter mistyped, one missing, one too many
        let wrong = want.replacen('7', "8", 1);
        assert_eq!(normalize_key(&wrong), None);
        assert_eq!(normalize_key(&want[..want.len() - 1]), None);
        assert_eq!(normalize_key(&format!("{want}A")), None);
        assert_eq!(normalize_key(""), None);
        assert_eq!(normalize_key("hello"), None);
    }
}
