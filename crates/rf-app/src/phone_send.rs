//! "Telefona gönder (QR kodu)" (Send to phone): the selected files are offered on this PC's own network address, behind a link with
//! a secret in it, and the link is shown as a QR code. The phone's camera opens it in the phone's browser, which downloads the
//! files: no app on the phone, no cable, no cloud. While the window is open, and for at most 15 minutes after the last request.
//!
//! Safety: the server listens on the Wi-Fi/Ethernet address only (not on every address of the PC), answers only links that carry the
//! 128-bit secret of this window, serves only the files listed (by number: no path is ever read from a request), and stops when the
//! window is closed. Windows' firewall may ask once whether DS Explorer may take connections.
//! (docs/design/compression.md, plan D.)

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as L;
use gpui_kit::component::{Icon, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::t;
use crate::theme::{self, Palette};

/// Nobody asked for anything this long: the server stops by itself.
const IDLE: Duration = Duration::from_secs(15 * 60);
/// At most this many files are offered (a whole drive picked by mistake).
const MAX_FILES: usize = 5000;
/// At most this many phones are served at once.
const MAX_CONNECTIONS: u32 = 16;

/// One file offered: where it is, the name the phone sees ("Holiday/a.jpg" for a file in a picked folder), and its size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offered {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
}

/// The files of `items`, folders walked (links and junctions are not followed), at most `limit`.
pub fn offered(items: &[PathBuf], limit: usize) -> Vec<Offered> {
    fn walk(path: &Path, name: String, out: &mut Vec<Offered>, limit: usize) {
        if out.len() >= limit {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(path) else { return };
        if meta.file_type().is_symlink() {
            return;
        }
        if meta.is_dir() {
            let Ok(rd) = std::fs::read_dir(path) else { return };
            let mut kids: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            kids.sort();
            for k in kids {
                let Some(n) = k.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
                walk(&k, format!("{name}/{n}"), out, limit);
            }
        } else if meta.is_file() {
            out.push(Offered { path: path.to_path_buf(), name, size: meta.len() });
        }
    }
    let mut out = Vec::new();
    for i in items {
        if let Some(n) = i.file_name().map(|n| n.to_string_lossy().into_owned()) {
            walk(i, n, &mut out, limit);
        }
    }
    out
}

/// This PC's address on its network (the one its traffic leaves by), `None` without a network.
pub fn lan_ip() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    // (nothing is sent: connecting a UDP socket only picks the way out, and so the address)
    s.connect("10.254.254.254:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

/// 128 bits nobody can guess, as 32 hex digits: std's hasher keys come from the system's random source.
fn new_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    (0..2u64)
        .map(|i| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(i);
            h.write_u128(nanos);
            format!("{:016x}", h.finish())
        })
        .collect()
}

/// What a request asks for.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    /// The list of files.
    Page,
    /// File number n.
    File(usize),
    NotFound,
}

/// Reads the path of a request: `/<token>/` is the page, `/<token>/f/<n>` file n; anything else, a wrong token included, is not there.
fn route(target: &str, token: &str, files: usize) -> Route {
    let path = target.split(['?', '#']).next().unwrap_or("");
    let Some(rest) = path.strip_prefix('/').and_then(|p| p.strip_prefix(token)).and_then(|p| p.strip_prefix('/')) else { return Route::NotFound };
    if rest.is_empty() {
        return Route::Page;
    }
    match rest.strip_prefix("f/").and_then(|n| n.parse::<usize>().ok()) {
        Some(n) if n < files => Route::File(n),
        _ => Route::NotFound,
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// A name for a header: every byte but letters, digits and `-_.~` as `%XX` (RFC 5987's `filename*`).
fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn content_type(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "pdf" => "application/pdf",
        "txt" => "text/plain; charset=utf-8",
        "zip" => "application/zip",
        "apk" => "application/vnd.android.package-archive",
        _ => "application/octet-stream",
    }
}

/// The phone's page: the files, each a link that downloads it.
fn page(files: &[Offered]) -> String {
    let total: u64 = files.iter().map(|f| f.size).sum();
    let rows: String = files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let short = f.name.rsplit('/').next().unwrap_or(&f.name);
            format!("<a href=\"f/{i}\" download=\"{}\"><b>{}</b><span>{}</span></a>", html_escape(short), html_escape(&f.name), rf_core::format::size(f.size))
        })
        .collect();
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>DS Explorer</title>\
         <style>body{{font-family:system-ui,sans-serif;margin:0;padding:16px;background:#f3f3f5;color:#111}}h1{{font-size:18px;margin:4px 0 2px}}\
         p{{color:#555;margin:0 0 12px;font-size:14px}}a{{display:flex;justify-content:space-between;gap:12px;padding:14px;margin:8px 0;background:#fff;\
         border-radius:12px;color:#0a58ca;text-decoration:none;word-break:break-all}}b{{font-weight:500}}span{{color:#666;white-space:nowrap}}</style></head>\
         <body><h1>{}</h1><p>{} · {}</p>{rows}</body></html>",
        html_escape(t!("DS Explorer'dan dosyalar")),
        html_escape(&t!("{n} dosya").replace("{n}", &files.len().to_string())),
        rf_core::format::size(total),
    )
}

/// What the server and its window share.
struct Shared {
    files: Vec<Offered>,
    token: String,
    stop: AtomicBool,
    served: AtomicU32,
    active: AtomicU32,
    born: Instant,
    /// Milliseconds after `born` of the last request.
    last: AtomicU64,
}

impl Shared {
    fn touch(&self) {
        self.last.store(self.born.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
}

/// The running server; it stops when dropped (its window closed).
pub struct Server {
    shared: Arc<Shared>,
    pub url: String,
}

impl Server {
    /// Starts serving `files` on `ip` (a free port), on a thread of its own.
    pub fn start(files: Vec<Offered>, ip: IpAddr) -> std::io::Result<Server> {
        let listener = TcpListener::bind(SocketAddr::new(ip, 0))?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let token = new_token();
        let url = format!("http://{addr}/{token}/");
        let shared = Arc::new(Shared {
            files,
            token,
            stop: AtomicBool::new(false),
            served: AtomicU32::new(0),
            active: AtomicU32::new(0),
            born: Instant::now(),
            last: AtomicU64::new(0),
        });
        let s = shared.clone();
        std::thread::Builder::new().name("rf-phone-send".into()).spawn(move || {
            while !s.stop.load(Ordering::Relaxed) {
                let idle = s.born.elapsed().saturating_sub(Duration::from_millis(s.last.load(Ordering::Relaxed)));
                if idle > IDLE {
                    s.stop.store(true, Ordering::Relaxed);
                    break;
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        if s.active.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
                            continue;
                        }
                        s.active.fetch_add(1, Ordering::Relaxed);
                        let s2 = s.clone();
                        let spawned = std::thread::Builder::new().name("rf-phone-send-conn".into()).spawn(move || {
                            if let Err(e) = serve(stream, &s2) {
                                log::debug!("send to phone: {e}");
                            }
                            s2.active.fetch_sub(1, Ordering::Relaxed);
                        });
                        if spawned.is_err() {
                            s.active.fetch_sub(1, Ordering::Relaxed);
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        })?;
        Ok(Server { shared, url })
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }

    pub fn stopped(&self) -> bool {
        self.shared.stop.load(Ordering::Relaxed)
    }

    /// Files sent whole.
    pub fn served(&self) -> u32 {
        self.shared.served.load(Ordering::Relaxed)
    }

    pub fn files(&self) -> &[Offered] {
        &self.shared.files
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Answers one connection: one request, then it is closed.
fn serve(stream: TcpStream, s: &Shared) -> std::io::Result<()> {
    // (an accepted socket may inherit the listener's non-blocking mode)
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    (&mut reader).take(8 << 10).read_line(&mut line)?;
    // the headers are read and dropped, so the phone is not cut off while it is still talking (at most 64 of them)
    for _ in 0..64 {
        let mut h = String::new();
        if (&mut reader).take(8 << 10).read_line(&mut h)? == 0 || h.trim().is_empty() {
            break;
        }
    }
    s.touch();
    let mut out = stream;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let head_only = method == "HEAD";
    if method != "GET" && !head_only {
        return out.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }
    match route(target, &s.token, s.files.len()) {
        Route::NotFound => out.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot found"),
        Route::Page => {
            let body = page(&s.files);
            write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
            if !head_only {
                out.write_all(body.as_bytes())?;
            }
            Ok(())
        }
        Route::File(n) => {
            let f = &s.files[n];
            let mut file = std::fs::File::open(&f.path)?;
            let len = file.metadata()?.len();
            let short = f.name.rsplit('/').next().unwrap_or(&f.name);
            let ascii: String = short.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' { c } else { '_' }).collect();
            write!(
                out,
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {len}\r\nContent-Disposition: attachment; filename=\"{ascii}\"; filename*=UTF-8''{}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                content_type(short),
                pct(short)
            )?;
            if head_only {
                return Ok(());
            }
            let mut buf = vec![0u8; 256 << 10];
            loop {
                if s.stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let k = file.read(&mut buf)?;
                if k == 0 {
                    break;
                }
                out.write_all(&buf[..k])?;
                s.touch();
            }
            out.flush()?;
            s.served.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }
}

/// The window: the QR code, the link, what is offered, and how many files were taken.
pub struct PhoneSendView {
    server: Server,
    /// The QR code's modules, row by row, `side` by `side`.
    modules: Vec<bool>,
    side: usize,
    focus: FocusHandle,
    _tick: Task<()>,
}

impl PhoneSendView {
    fn new(server: Server, cx: &mut Context<Self>) -> Self {
        let (modules, side) = match qrcodegen::QrCode::encode_text(&server.url, qrcodegen::QrCodeEcc::Medium) {
            Ok(qr) => {
                let n = qr.size();
                ((0..n).flat_map(|y| (0..n).map(move |x| (x, y))).map(|(x, y)| qr.get_module(x, y)).collect::<Vec<bool>>(), n as usize)
            }
            Err(_) => (Vec::new(), 0),
        };
        // the count of files taken, and the end after 15 idle minutes, shown as they happen
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Self { server, modules, side, focus: cx.focus_handle(), _tick: tick }
    }
}

impl Render for PhoneSendView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let stopped = self.server.stopped();
        let module = 6.;
        let mut code = v_flex().p(px(module * 4.)).bg(hsla(0., 0., 1., 1.)).rounded(theme::RADIUS_SM);
        for y in 0..self.side {
            let mut row = h_flex();
            for x in 0..self.side {
                let on = self.modules[y * self.side + x];
                row = row.child(div().size(px(module)).when(on, |d| d.bg(hsla(0., 0., 0., 1.))));
            }
            code = code.child(row);
        }
        let files = self.server.files();
        let total: u64 = files.iter().map(|f| f.size).sum();
        let what = format!("{} · {}", t!("{n} dosya").replace("{n}", &files.len().to_string()), rf_core::format::size(total));
        let served = self.server.served();
        let url = self.server.url.clone();
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .h(px(32.))
                .px_3()
                .flex()
                .items_center()
                .rounded(theme::RADIUS_SM)
                .text_sm()
                .cursor_pointer()
                .when(primary, |d| d.bg(p.accent).text_color(p.accent_text))
                .when(!primary, |d| d.bg(p.hover).border_1().border_color(p.border).text_color(p.text).hover(|s| s.bg(p.pressed)))
                .child(label)
        };
        v_flex()
            .size_full()
            .bg(p.window_bg)
            .text_color(p.text)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, window, _| {
                if ev.keystroke.key == "escape" {
                    window.remove_window();
                }
            }))
            .child(
                TitleBar::new().h(theme::TITLEBAR_H).bg(p.titlebar_bg).border_color(transparent_black()).child(
                    h_flex().gap_2().items_center().text_xs().child(Icon::new(L::Send).size(px(14.))).child(t!("Telefona gönder")),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .gap_3()
                    .px_5()
                    .py_4()
                    .when(!stopped && self.side > 0, |d| d.child(code))
                    .when(stopped, |d| {
                        d.child(Icon::new(L::Send).size(px(40.)).text_color(p.text_tertiary))
                            .child(div().text_color(p.text).child(t!("Gönderim durdu: 15 dakika boyunca hiçbir şey istenmedi.")))
                    })
                    .when(!stopped, |d| {
                        d.child(div().text_color(p.text).font_weight(FontWeight::SEMIBOLD).child(t!("Telefonun kamerasıyla tarayın")))
                            .child(div().text_xs().text_color(p.text_secondary).text_center().child(t!("Telefon ve bilgisayar aynı Wi-Fi ağında olmalı. Telefonun tarayıcısı dosyaları indirir: uygulama gerekmez.")))
                    })
                    .child(div().text_sm().text_color(p.text_secondary).child(what))
                    .when(served > 0, |d| d.child(div().text_sm().text_color(p.accent).child(t!("{n} dosya indirildi").replace("{n}", &served.to_string()))))
                    .when(!stopped, |d| {
                        d.child(div().text_xs().text_color(p.text_tertiary).text_center().child(url.clone())).child(
                            div().text_xs().text_color(p.text_tertiary).text_center().child(t!("Bu ağda bu bağlantıyı bilen herkes, pencere açıkken bu dosyaları indirebilir.")),
                        )
                    }),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .px_5()
                    .py_3()
                    .border_t_1()
                    .border_color(p.divider)
                    .when(!stopped, |d| {
                        d.child(button("ps-copy", t!("Bağlantıyı kopyala"), false).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(url.clone()))))
                    })
                    .child(button("ps-stop", if stopped { t!("Kapat") } else { t!("Durdur") }, true).on_click(|_, window, _| window.remove_window())),
            )
    }
}

/// The context menu's "Telefona gönder (QR kodu)": the files are listed and the server started off the interface thread, then the
/// window opens. No network, or nothing to send, is said in the window the command came from.
pub fn start(items: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    if crate::license::blocked(cx) {
        return;
    }
    let from = window.window_handle();
    cx.spawn(async move |cx| {
        let started = cx
            .background_executor()
            .spawn(async move {
                let files = offered(&items, MAX_FILES);
                if files.is_empty() {
                    return Err(t!("Gönderilecek dosya yok.").to_string());
                }
                let ip = lan_ip().ok_or_else(|| t!("Bu bilgisayar bir ağa bağlı değil: telefon onu bulamaz.").to_string())?;
                Server::start(files, ip).map_err(|e| e.to_string())
            })
            .await;
        let _ = cx.update(|cx| match started {
            Ok(server) => open_window(server, cx),
            Err(why) => {
                let _ = from.update(cx, |_, window, cx| crate::prompt::notice(t!("Telefona gönder"), why, window, cx));
            }
        });
    })
    .detach();
}

fn open_window(server: Server, cx: &mut App) {
    let display = cx.active_window().and_then(|w| w.update(cx, |_, w, cx| w.display(cx).map(|d| d.id())).ok().flatten());
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(display, size(px(400.), px(600.)), cx))),
        display_id: display,
        window_background: crate::theme::cleartype_material(WindowBackgroundAppearance::MicaBackdrop),
        ..TitleBar::window_options()
    };
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        rf_win::window::set_dark_mode(crate::look::window::hwnd_of(window), Palette::for_window(window).dark);
        cx.new(|cx| {
            let v = PhoneSendView::new(server, cx);
            window.focus(&v.focus, cx);
            v
        })
    });
    if let Err(e) = opened {
        log::error!("send to phone window: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    // (named imports: `super::*` brings gpui's own `test` attribute along, and the tests then fail to compile)
    use super::{Route, Server, new_token, offered, page, route};
    use std::fs;
    use std::io::{Read, Write};
    use std::net::{IpAddr, TcpStream};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    #[test]
    fn only_the_token_reaches_the_files() {
        let tok = "abc123";
        assert_eq!(route("/abc123/", tok, 2), Route::Page);
        assert_eq!(route("/abc123/?x=1", tok, 2), Route::Page);
        assert_eq!(route("/abc123/f/1", tok, 2), Route::File(1));
        assert_eq!(route("/abc123/f/2", tok, 2), Route::NotFound);
        assert_eq!(route("/abc124/f/0", tok, 2), Route::NotFound);
        assert_eq!(route("/abc123", tok, 2), Route::NotFound);
        assert_eq!(route("/abc123/f/../../C:/Windows/win.ini", tok, 2), Route::NotFound);
        assert_eq!(route("/", tok, 2), Route::NotFound);
        assert_eq!(new_token().len(), 32);
        assert_ne!(new_token(), new_token());
    }

    #[test]
    fn a_folder_offers_its_files_under_its_name() {
        let b = std::env::temp_dir().join(format!("rf-phone-offer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&b);
        fs::create_dir_all(b.join("Tatil/gün 1")).unwrap();
        fs::write(b.join("Tatil/gün 1/a.jpg"), b"aa").unwrap();
        fs::write(b.join("Tatil/b.mp4"), b"bbb").unwrap();
        let o = offered(&[b.join("Tatil")], 10);
        let names: Vec<_> = o.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Tatil/b.mp4", "Tatil/gün 1/a.jpg"]);
        assert_eq!(offered(&[b.join("Tatil")], 1).len(), 1);
        let _ = fs::remove_dir_all(&b);
    }

    fn get(addr: &str, path: &str) -> (String, Vec<u8>) {
        let mut s = TcpStream::connect(addr).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\nUser-Agent: test\r\n\r\n").unwrap();
        let mut all = Vec::new();
        s.read_to_end(&mut all).unwrap();
        let at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (String::from_utf8_lossy(&all[..at]).into_owned(), all[at + 4..].to_vec())
    }

    /// A real server on this PC's own loopback address: the page lists the file, the file comes whole, a wrong link gets nothing.
    #[test]
    fn the_server_sends_the_files_and_nothing_else() {
        let b = std::env::temp_dir().join(format!("rf-phone-serve-{}", std::process::id()));
        let _ = fs::remove_dir_all(&b);
        fs::create_dir_all(&b).unwrap();
        let data: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
        fs::write(b.join("şarkı listesi.txt"), &data).unwrap();
        let files = offered(&[b.join("şarkı listesi.txt")], 10);
        let server = Server::start(files, "127.0.0.1".parse().unwrap()).unwrap();
        let rest = server.url.strip_prefix("http://").unwrap();
        let (addr, path) = rest.split_once('/').unwrap();
        let (head, body) = get(addr, &format!("/{path}"));
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(String::from_utf8_lossy(&body).contains("şarkı listesi.txt"));
        let (head, body) = get(addr, &format!("/{path}f/0"));
        assert!(head.contains("filename*=UTF-8''%C5%9Fark%C4%B1%20listesi.txt"), "{head}");
        assert_eq!(body, data);
        assert_eq!(server.served(), 1);
        let (head, body) = get(addr, "/00000000000000000000000000000000/f/0");
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        assert_eq!(body, b"Not found");
        drop(server);
        let _ = fs::remove_dir_all(&b);
    }
}
