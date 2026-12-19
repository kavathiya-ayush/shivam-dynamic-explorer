//! Locking files with a password where they are (the owner, 2026-12-19: "user can direct encrypt any folder and file", without
//! packing them into a zip first). A locked file is `name.ext.dslock` beside where `name.ext` was; a locked folder is a folder
//! whose files are each locked (its name and layout stay, so the user still sees what is where).
//!
//! THE FORMAT. A header, then the content in chunks of 1 MiB, each sealed with AES-256-GCM:
//!
//! ```text
//! "DSLOCK" 02 00 | m_cost u32 | t_cost u32 | p_cost u32 (little-endian) | salt [16] | nonce prefix [7]
//!   | password slot [60] | has recovery u8 | recovery salt [16] | recovery slot [60] | chunk…
//! ```
//!
//! Each file has a random key of its own (the data key) that seals its chunks. The data key is stored twice, sealed: once with the
//! key made from the password (Argon2id of it with the salt, 64 MiB and 3 passes: a guess costs a fraction of a second, so trying a
//! list of passwords takes years, not minutes), and once, when the user asked for one, with the key made from a recovery code (a
//! random 32-letter code the user keeps somewhere safe: the owner, 2026-12-19, a forgotten password need not be the end). A slot is
//! a nonce [12] and the sealed data key [48]. Changing the password rewrites only the password slot; the content is not touched.
//!
//! A chunk's nonce is the prefix, its number (u32, big-endian) and a byte that is 1 on the last chunk only, and the magic and the
//! prefix are each chunk's associated data: a chunk moved, dropped or cut off at the end fails its tag (the STREAM construction).
//! The files of one folder share one salt, so the slow password key is made once per folder.
//!
//! SAFETY OF THE DATA. A file is locked into a `.part` beside it, which is then decrypted again and compared with the original byte
//! for byte; only then does it take its name and the original is overwritten and deleted. A crash or a full disk at any point
//! leaves the original whole. Unlocking writes the plain file the same way before the locked one goes; a new password is written
//! into a copy that takes the locked file's place in one step.

use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, Generate, KeyInit, Payload};
use anyhow::{Context, Result, anyhow, bail};

/// The extension of a locked file.
pub const EXT: &str = "dslock";
const MAGIC: &[u8; 8] = b"DSLOCK\x02\x00";
const SLOT: usize = 12 + 32 + 16;
const HEADER: usize = 8 + 12 + 16 + 7 + SLOT + 1 + 16 + SLOT;
const CHUNK: usize = 1 << 20;
const TAG: usize = 16;
/// The costs of a recovery code's key: the code is random (160 bits), so it needs no slow key to be safe from guessing.
const REC_PARAMS: Params = Params { m_kib: 1024, t: 1, p: 1 };
/// The letters of a recovery code (base32: A to Z and 2 to 7).
const REC_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// What went wrong in a way the user is told about in words of their own.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("wrong password")]
    WrongPassword,
    #[error("the locked file is damaged")]
    Damaged,
    #[error("not a locked file")]
    NotLocked,
    #[error("cancelled")]
    Cancelled,
    #[error("{0} is in the way")]
    InTheWay(String),
}

/// Argon2id's costs, stored in each file so that they can be raised later without old files becoming unreadable.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Params {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

impl Params {
    pub const DEFAULT: Params = Params { m_kib: 64 * 1024, t: 3, p: 1 };

    /// Costs a file may ask for: a damaged or hostile header must not make the program take gigabytes or hours.
    fn sane(self) -> bool {
        (8..=1024 * 1024).contains(&self.m_kib) && (1..=16).contains(&self.t) && (1..=8).contains(&self.p) && self.m_kib >= 8 * self.p
    }
}

/// A locked file's header.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Header {
    pub params: Params,
    pub salt: [u8; 16],
    prefix: [u8; 7],
    pw_slot: [u8; SLOT],
    /// The recovery code's salt and slot, when the file has one.
    rec: Option<([u8; 16], [u8; SLOT])>,
}

impl Header {
    fn to_bytes(self) -> [u8; HEADER] {
        let mut b = [0u8; HEADER];
        b[..8].copy_from_slice(MAGIC);
        b[8..12].copy_from_slice(&self.params.m_kib.to_le_bytes());
        b[12..16].copy_from_slice(&self.params.t.to_le_bytes());
        b[16..20].copy_from_slice(&self.params.p.to_le_bytes());
        b[20..36].copy_from_slice(&self.salt);
        b[36..43].copy_from_slice(&self.prefix);
        b[43..43 + SLOT].copy_from_slice(&self.pw_slot);
        let at = 43 + SLOT;
        if let Some((salt, slot)) = self.rec {
            b[at] = 1;
            b[at + 1..at + 17].copy_from_slice(&salt);
            b[at + 17..at + 17 + SLOT].copy_from_slice(&slot);
        }
        b
    }

    fn parse(b: &[u8; HEADER]) -> Result<Header> {
        if &b[..8] != MAGIC {
            return Err(LockError::NotLocked.into());
        }
        let u = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        let params = Params { m_kib: u(8), t: u(12), p: u(16) };
        if !params.sane() {
            return Err(LockError::Damaged.into());
        }
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&b[20..36]);
        let mut prefix = [0u8; 7];
        prefix.copy_from_slice(&b[36..43]);
        let mut pw_slot = [0u8; SLOT];
        pw_slot.copy_from_slice(&b[43..43 + SLOT]);
        let at = 43 + SLOT;
        let rec = match b[at] {
            0 => None,
            1 => {
                let mut rs = [0u8; 16];
                rs.copy_from_slice(&b[at + 1..at + 17]);
                let mut slot = [0u8; SLOT];
                slot.copy_from_slice(&b[at + 17..at + 17 + SLOT]);
                Some((rs, slot))
            }
            _ => return Err(LockError::Damaged.into()),
        };
        Ok(Header { params, salt, prefix, pw_slot, rec })
    }

    /// Whether the file can also be opened with a recovery code.
    pub fn has_recovery(&self) -> bool {
        self.rec.is_some()
    }

    /// The associated data of every chunk: the parts of the header that the password does not change.
    fn aad(&self) -> [u8; 15] {
        let mut a = [0u8; 15];
        a[..8].copy_from_slice(MAGIC);
        a[8..].copy_from_slice(&self.prefix);
        a
    }
}

/// `n` random bytes from the system.
fn random<const N: usize>() -> Result<[u8; N]> {
    <[u8; N]>::try_generate().map_err(|e| anyhow!("the system gave no random numbers: {e}"))
}

fn wipe(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // (volatile: the compiler must not leave the write out because the bytes are not read again)
        unsafe { std::ptr::write_volatile(b, 0) };
    }
}

/// The key made from a password (or a recovery code); it is wiped from memory when dropped.
pub struct Key {
    key: [u8; 32],
    salt: [u8; 16],
    params: Params,
}

impl Drop for Key {
    fn drop(&mut self) {
        wipe(&mut self.key);
    }
}

impl Key {
    /// The key of `password` with `salt` (slow on purpose, about half a second).
    pub fn derive(password: &str, salt: [u8; 16], params: Params) -> Result<Key> {
        let costs = argon2::Params::new(params.m_kib, params.t, params.p, Some(32)).map_err(|e| anyhow!("argon2: {e}"))?;
        let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, costs);
        let mut key = [0u8; 32];
        argon.hash_password_into(password.as_bytes(), &salt, &mut key).map_err(|e| anyhow!("argon2: {e}"))?;
        Ok(Key { key, salt, params })
    }

    /// A key for locking something new: a new salt.
    pub fn new(password: &str) -> Result<Key> {
        Self::derive(password, random()?, Params::DEFAULT)
    }

    /// The key of a recovery code (made with [`new_recovery_code`]) for locking something new.
    pub fn recovery(code: &str) -> Result<Key> {
        let code = recovery_code(code).context("not a recovery code")?;
        Self::derive(&code, random()?, REC_PARAMS)
    }

    /// The key of `password` for a file with `header`.
    pub fn for_header(password: &str, header: &Header) -> Result<Key> {
        Self::derive(password, header.salt, header.params)
    }

    /// Whether this key was made for files with `header`'s salt and costs (it may still be the wrong password).
    pub fn fits(&self, header: &Header) -> bool {
        self.salt == header.salt && self.params == header.params
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new_from_slice(&self.key).expect("an AES-256 key is 32 bytes")
    }

    /// `data` sealed into a slot.
    fn seal(&self, data: &DataKey, what: &[u8]) -> Result<[u8; SLOT]> {
        let n: [u8; 12] = random()?;
        let nonce = aes_gcm::aead::Nonce::<Aes256Gcm>::try_from(&n[..]).expect("a GCM nonce is 12 bytes");
        let sealed = self.cipher().encrypt(&nonce, Payload { msg: &data.0, aad: what }).map_err(|_| anyhow!("encryption failed"))?;
        let mut slot = [0u8; SLOT];
        slot[..12].copy_from_slice(&n);
        slot[12..].copy_from_slice(&sealed);
        Ok(slot)
    }

    /// The data key in `slot`, when this key opens it.
    fn open(&self, slot: &[u8; SLOT], what: &[u8]) -> Option<DataKey> {
        let nonce = aes_gcm::aead::Nonce::<Aes256Gcm>::try_from(&slot[..12]).ok()?;
        let mut plain = self.cipher().decrypt(&nonce, Payload { msg: &slot[12..], aad: what }).ok()?;
        let mut k = [0u8; 32];
        let ok = plain.len() == 32;
        if ok {
            k.copy_from_slice(&plain);
        }
        wipe(&mut plain);
        ok.then_some(DataKey(k))
    }
}

/// A file's own key, which seals its content; wiped from memory when dropped.
pub struct DataKey([u8; 32]);

impl Drop for DataKey {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

impl DataKey {
    fn new() -> Result<DataKey> {
        Ok(DataKey(random()?))
    }
    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new_from_slice(&self.0).expect("an AES-256 key is 32 bytes")
    }
}

/// A new recovery code: 32 letters and digits in groups of four, `ABCD-EFGH-…` (160 random bits).
pub fn new_recovery_code() -> Result<String> {
    let bytes: [u8; 20] = random()?;
    let mut bits: u64 = 0;
    let mut have = 0;
    let mut letters = String::new();
    for b in bytes {
        bits = (bits << 8) | b as u64;
        have += 8;
        while have >= 5 {
            have -= 5;
            letters.push(REC_ALPHABET[((bits >> have) & 31) as usize] as char);
        }
    }
    let groups: Vec<String> = letters.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect();
    Ok(groups.join("-"))
}

/// `text` as a recovery code (capitals, without dashes and spaces) when it is one.
pub fn recovery_code(text: &str) -> Option<String> {
    let code: String = text.chars().filter(|c| !matches!(c, '-' | ' ')).map(|c| c.to_ascii_uppercase()).collect();
    (code.len() == 32 && code.bytes().all(|b| REC_ALPHABET.contains(&b))).then_some(code)
}

/// Keys already made in one run, by salt: a folder's thousand files share one salt and the slow derivation is done once. What the
/// user typed may be the password or a recovery code; both are tried.
#[derive(Default)]
pub struct Keys {
    password: String,
    made: Vec<Key>,
}

impl Keys {
    pub fn new(password: &str) -> Keys {
        Keys { password: password.to_string(), made: Vec::new() }
    }

    fn kek(&mut self, secret: &str, salt: [u8; 16], params: Params) -> Result<&Key> {
        if let Some(i) = self.made.iter().position(|k| k.salt == salt && k.params == params) {
            return Ok(&self.made[i]);
        }
        self.made.push(Key::derive(secret, salt, params)?);
        Ok(self.made.last().expect("just pushed"))
    }

    /// The data key of a file with `header`.
    pub fn for_header(&mut self, header: &Header) -> Result<DataKey> {
        // (taken out and put back rather than copied, so that no second copy of the password is left in memory)
        let password = std::mem::take(&mut self.password);
        let found = self.find(&password, header);
        self.password = password;
        found
    }

    fn find(&mut self, password: &str, header: &Header) -> Result<DataKey> {
        if let Some(k) = self.kek(password, header.salt, header.params)?.open(&header.pw_slot, b"pw") {
            return Ok(k);
        }
        if let (Some((salt, slot)), Some(mut code)) = (header.rec, recovery_code(password)) {
            let opened = self.kek(&code, salt, REC_PARAMS).map(|k| k.open(&slot, b"rec"));
            wipe(unsafe { code.as_bytes_mut() });
            if let Some(k) = opened? {
                return Ok(k);
            }
        }
        Err(LockError::WrongPassword.into())
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        // (the password itself: overwritten before its memory goes back)
        wipe(unsafe { self.password.as_bytes_mut() });
    }
}

/// What re-locks an opened file the way it was locked: its data key and its slots (no password needed again).
pub struct Sealer {
    data: DataKey,
    header: Header,
}

impl Sealer {
    /// The sealer of the locked file `path`, with the password (or recovery code) in `keys`.
    pub fn of(path: &Path, keys: &mut Keys) -> Result<Sealer> {
        let header = header_of(path)?;
        Ok(Sealer { data: keys.for_header(&header)?, header })
    }
}

fn nonce(prefix: &[u8; 7], counter: u32, last: bool) -> aes_gcm::aead::Nonce<Aes256Gcm> {
    let mut n = [0u8; 12];
    n[..7].copy_from_slice(prefix);
    n[7..11].copy_from_slice(&counter.to_be_bytes());
    n[11] = last as u8;
    aes_gcm::aead::Nonce::<Aes256Gcm>::try_from(&n[..]).expect("a GCM nonce is 12 bytes")
}

/// Reads until `buf` is full or the file ends; the bytes read.
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

fn check(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) { Err(LockError::Cancelled.into()) } else { Ok(()) }
}

/// Whether `path` is named as a locked file.
pub fn is_locked(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXT))
}

/// Where `path` goes when locked: `name.ext.dslock`.
pub fn locked_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".");
    s.push(EXT);
    PathBuf::from(s)
}

/// The name a locked file had: `name.ext` for `name.ext.dslock`.
pub fn plain_path(path: &Path) -> Option<PathBuf> {
    is_locked(path).then(|| path.with_extension(""))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// A locked file's header.
pub fn header_of(path: &Path) -> Result<Header> {
    let mut f = File::open(path).with_context(|| format!("{}", path.display()))?;
    let mut b = [0u8; HEADER];
    f.read_exact(&mut b).map_err(|_| LockError::NotLocked)?;
    Header::parse(&b)
}

/// A new header for a file locked with `key` (and, when asked for, `recovery`), and the file's data key.
fn new_header(key: &Key, recovery: Option<&Key>) -> Result<(Header, DataKey)> {
    let data = DataKey::new()?;
    let rec = match recovery {
        Some(r) => Some((r.salt, r.seal(&data, b"rec")?)),
        None => None,
    };
    let header = Header { params: key.params, salt: key.salt, prefix: random()?, pw_slot: key.seal(&data, b"pw")?, rec };
    Ok((header, data))
}

/// Writes `src` sealed with `data` into the new file `dest` under `header` (with a new nonce prefix).
fn seal_to(src: &Path, dest: &Path, data: &DataKey, header: &mut Header, cancel: &AtomicBool) -> Result<()> {
    header.prefix = random()?;
    let hb = header.to_bytes();
    let aad = header.aad();
    let cipher = data.cipher();
    let mut input = File::open(src).with_context(|| format!("{}", src.display()))?;
    let mut out = BufWriter::with_capacity(CHUNK + TAG, File::create_new(dest).with_context(|| format!("{}", dest.display()))?);
    out.write_all(&hb)?;
    let (mut buf, mut next) = (vec![0u8; CHUNK], vec![0u8; CHUNK]);
    let mut n = read_full(&mut input, &mut buf)?;
    let mut counter: u32 = 0;
    loop {
        check(cancel)?;
        // (read one chunk ahead: the last chunk is sealed as the last)
        let m = if n == CHUNK { read_full(&mut input, &mut next)? } else { 0 };
        let last = m == 0;
        let sealed = cipher.encrypt(&nonce(&header.prefix, counter, last), Payload { msg: &buf[..n], aad: &aad }).map_err(|_| anyhow!("encryption failed"))?;
        out.write_all(&sealed)?;
        if last {
            break;
        }
        std::mem::swap(&mut buf, &mut next);
        n = m;
        counter = counter.checked_add(1).context("the file is too big to lock")?;
    }
    let f = out.into_inner().map_err(|e| e.into_error())?;
    f.sync_all()?;
    Ok(())
}

/// A locked file opened at its content, and its header.
fn open_input(src: &Path) -> Result<(File, Header)> {
    let mut input = File::open(src).with_context(|| format!("{}", src.display()))?;
    let mut hb = [0u8; HEADER];
    input.read_exact(&mut hb).map_err(|_| LockError::NotLocked)?;
    let header = Header::parse(&hb)?;
    Ok((input, header))
}

/// Unlocks the content that follows the header in `input` into `out`.
fn decrypt_body(input: &mut File, header: &Header, data: &DataKey, out: &mut impl Write, cancel: &AtomicBool) -> Result<()> {
    let cipher = data.cipher();
    let aad = header.aad();
    let (mut buf, mut next) = (vec![0u8; CHUNK + TAG], vec![0u8; CHUNK + TAG]);
    let mut n = read_full(input, &mut buf)?;
    let mut counter: u32 = 0;
    loop {
        check(cancel)?;
        let m = if n == CHUNK + TAG { read_full(input, &mut next)? } else { 0 };
        let last = m == 0;
        if n < TAG {
            return Err(LockError::Damaged.into());
        }
        // (the password was already proven by its slot: a chunk that fails is damage)
        let plain = cipher.decrypt(&nonce(&header.prefix, counter, last), Payload { msg: &buf[..n], aad: &aad }).map_err(|_| LockError::Damaged)?;
        out.write_all(&plain)?;
        if last {
            return Ok(());
        }
        std::mem::swap(&mut buf, &mut next);
        n = m;
        counter = counter.checked_add(1).ok_or(LockError::Damaged)?;
    }
}

/// Unlocks `src` into `out` with the password (or recovery code) in `keys`.
pub fn decrypt_to(src: &Path, out: &mut impl Write, keys: &mut Keys, cancel: &AtomicBool) -> Result<()> {
    let (mut input, header) = open_input(src)?;
    let data = keys.for_header(&header)?;
    decrypt_body(&mut input, &header, &data, out, cancel)
}

/// Checks the password (or recovery code) on a locked file without unlocking it: only its slots are opened.
pub fn check_password(path: &Path, keys: &mut Keys) -> Result<()> {
    let header = header_of(path)?;
    keys.for_header(&header).map(|_| ())
}

/// A writer that compares what it is given with a file.
struct Compare {
    file: File,
    buf: Vec<u8>,
    same: bool,
}

impl Write for Compare {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.same {
            self.buf.resize(data.len(), 0);
            let n = read_full(&mut self.file, &mut self.buf)?;
            self.same = n == data.len() && self.buf[..n] == *data;
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Whether the locked `locked` opens with `data` to exactly the content of `original`.
fn verify(locked: &Path, original: &Path, data: &DataKey, cancel: &AtomicBool) -> Result<()> {
    let (mut input, header) = open_input(locked)?;
    let mut cmp = Compare { file: File::open(original)?, buf: Vec::new(), same: true };
    decrypt_body(&mut input, &header, data, &mut cmp, cancel)?;
    let mut rest = [0u8; 1];
    let more = read_full(&mut cmp.file, &mut rest)?;
    if !cmp.same || more != 0 {
        bail!("the locked copy did not open to the same content; the file was left as it was");
    }
    Ok(())
}

fn modified_of(path: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn set_modified(path: &Path, when: Option<std::time::SystemTime>) {
    if let Some(t) = when {
        let _ = File::options().write(true).open(path).and_then(|f| f.set_modified(t));
    }
}

/// Locks the file `src` where it is with `key`: `src.dslock` is made and checked, then `src` is overwritten and deleted.
pub fn lock_file(src: &Path, key: &Key, cancel: &AtomicBool) -> Result<PathBuf> {
    lock_file_with(src, key, None, cancel)
}

/// [`lock_file`], the file also opening with the recovery code of `recovery` when given.
pub fn lock_file_with(src: &Path, key: &Key, recovery: Option<&Key>, cancel: &AtomicBool) -> Result<PathBuf> {
    if is_locked(src) {
        return Ok(src.to_path_buf());
    }
    let dest = locked_path(src);
    if dest.exists() {
        return Err(LockError::InTheWay(dest.display().to_string()).into());
    }
    let part = with_suffix(&dest, ".part");
    let _ = fs::remove_file(&part);
    let modified = modified_of(src);
    let (mut header, data) = new_header(key, recovery)?;
    let made = seal_to(src, &part, &data, &mut header, cancel).and_then(|()| verify(&part, src, &data, cancel));
    if let Err(e) = made {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    set_modified(&part, modified);
    fs::rename(&part, &dest).inspect_err(|_| {
        let _ = fs::remove_file(&part);
    })?;
    // the original's content overwritten before it goes, so that it is not simply there to read on the disk
    let wiped = crate::shred::shred(std::slice::from_ref(&src.to_path_buf()), &AtomicBool::new(false), &mut |_, _, _| {});
    if !wiped.failed.is_empty() || src.exists() {
        fs::remove_file(src).with_context(|| format!("{} was locked, but the original could not be removed", src.display()))?;
    }
    Ok(dest)
}

/// Writes the content of the locked `src` into the new file `dest` (a temporary copy to open, or the unlocked file).
pub fn decrypt_file(src: &Path, dest: &Path, keys: &mut Keys, cancel: &AtomicBool) -> Result<()> {
    let mut out = BufWriter::with_capacity(CHUNK, File::create_new(dest).with_context(|| format!("{}", dest.display()))?);
    let done = decrypt_to(src, &mut out, keys, cancel).and_then(|()| {
        let f = out.into_inner().map_err(|e| e.into_error())?;
        f.sync_all()?;
        Ok(())
    });
    if done.is_err() {
        let _ = fs::remove_file(dest);
    }
    done
}

/// Takes the password off the locked file `src`: the plain file is written beside it under its old name, then `src` is deleted.
pub fn unlock_file(src: &Path, keys: &mut Keys, cancel: &AtomicBool) -> Result<PathBuf> {
    let dest = plain_path(src).ok_or(LockError::NotLocked)?;
    if dest.exists() {
        return Err(LockError::InTheWay(dest.display().to_string()).into());
    }
    let part = with_suffix(&dest, ".unlocking");
    let _ = fs::remove_file(&part);
    decrypt_file(src, &part, keys, cancel)?;
    set_modified(&part, modified_of(src));
    fs::rename(&part, &dest).inspect_err(|_| {
        let _ = fs::remove_file(&part);
    })?;
    fs::remove_file(src).with_context(|| format!("{} was unlocked, but its locked copy could not be removed", src.display()))?;
    Ok(dest)
}

/// Locks the edited plain file `plain` back over the locked `locked` (a temporary copy that was opened and changed), with the same
/// password and recovery code as before.
pub fn relock_into(plain: &Path, locked: &Path, sealer: &Sealer, cancel: &AtomicBool) -> Result<()> {
    let part = with_suffix(locked, ".part");
    let _ = fs::remove_file(&part);
    let mut header = sealer.header;
    let made = seal_to(plain, &part, &sealer.data, &mut header, cancel).and_then(|()| verify(&part, plain, &sealer.data, cancel));
    if let Err(e) = made {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    set_modified(&part, modified_of(plain));
    // (a rename over an existing file replaces it in one step on Windows)
    fs::rename(&part, locked)?;
    Ok(())
}

/// Gives the locked file `path` the password of `new_key` (the old one, or the recovery code, in `keys`). Only the password slot
/// changes: the file is copied with its new header into a `.part` that then takes its place in one step, so that a crash leaves
/// the old file whole. The recovery code, when there is one, still opens it.
pub fn change_password(path: &Path, keys: &mut Keys, new_key: &Key, cancel: &AtomicBool) -> Result<()> {
    let (mut input, header) = open_input(path)?;
    let data = keys.for_header(&header)?;
    let mut changed = header;
    changed.params = new_key.params;
    changed.salt = new_key.salt;
    changed.pw_slot = new_key.seal(&data, b"pw")?;
    let part = with_suffix(path, ".part");
    let _ = fs::remove_file(&part);
    let copied = (|| -> Result<()> {
        let mut out = BufWriter::with_capacity(CHUNK, File::create_new(&part).with_context(|| format!("{}", part.display()))?);
        out.write_all(&changed.to_bytes())?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            check(cancel)?;
            let n = read_full(&mut input, &mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
        }
        let f = out.into_inner().map_err(|e| e.into_error())?;
        f.sync_all()?;
        // (the new slot opens to the same data key, and the first chunk still opens with it)
        let (mut check_in, check_header) = open_input(&part)?;
        let reopened = new_key.open(&check_header.pw_slot, b"pw").context("the new password did not open the file")?;
        if reopened.0 != data.0 {
            bail!("the new password did not open the file");
        }
        struct Stop;
        impl Write for Stop {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::other("enough"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        match decrypt_body(&mut check_in, &check_header, &reopened, &mut Stop, cancel) {
            Ok(()) => Ok(()),
            Err(e) if e.downcast_ref::<io::Error>().is_some() => Ok(()),
            Err(e) => Err(e),
        }
    })();
    drop(input);
    if let Err(e) = copied {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    set_modified(&part, modified_of(path));
    fs::rename(&part, path).inspect_err(|_| {
        let _ = fs::remove_file(&part);
    })?;
    Ok(())
}

/// A copy of `key` for later use.
pub fn clone_key(key: &Key) -> Key {
    Key { key: key.key, salt: key.salt, params: key.params }
}

/// The files under `dir` (links and junctions not followed) that are locked (`locked`) or not; system files a folder needs as they
/// are (`desktop.ini`, `thumbs.db`) are left out.
pub fn files_under(dir: &Path, locked: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_symlink() {
                continue;
            }
            let path = e.path();
            if t.is_dir() {
                stack.push(path);
            } else if t.is_file() {
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                if matches!(name.as_str(), "desktop.ini" | "thumbs.db") || name.ends_with(".part") || name.ends_with(".unlocking") {
                    continue;
                }
                if is_locked(&path) == locked {
                    out.push(path);
                }
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rf-lock-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// Cheap costs for the tests (the real ones take half a second each).
    fn test_key(pw: &str) -> Key {
        Key::derive(pw, [7u8; 16], Params { m_kib: 64, t: 1, p: 1 }).unwrap()
    }

    #[test]
    fn a_file_locks_and_unlocks_to_the_same_bytes() {
        let d = temp("roundtrip");
        // empty, small, exactly one chunk, and more than two chunks
        for (i, len) in [0usize, 5, CHUNK, 2 * CHUNK + 17].into_iter().enumerate() {
            let f = d.join(format!("f{i}.bin"));
            let data: Vec<u8> = (0..len).map(|x| (x * 31 % 251) as u8).collect();
            fs::write(&f, &data).unwrap();
            let locked = lock_file(&f, &test_key("secret"), &AtomicBool::new(false)).unwrap();
            assert!(!f.exists() && locked.exists() && is_locked(&locked));
            if len >= 16 {
                assert_ne!(&fs::read(&locked).unwrap()[HEADER..HEADER + 16], &data[..16], "the content is not readable as it was");
            }
            let back = unlock_file(&locked, &mut Keys::new("secret"), &AtomicBool::new(false)).unwrap();
            assert_eq!(back, f);
            assert_eq!(fs::read(&f).unwrap(), data);
            assert!(!locked.exists());
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_wrong_password_changes_nothing() {
        let d = temp("wrong");
        let f = d.join("a.txt");
        fs::write(&f, b"hello").unwrap();
        let locked = lock_file(&f, &test_key("right"), &AtomicBool::new(false)).unwrap();
        let mut keys = Keys::new("wrong");
        let e = unlock_file(&locked, &mut keys, &AtomicBool::new(false)).unwrap_err();
        assert!(matches!(e.downcast_ref::<LockError>(), Some(LockError::WrongPassword)), "{e:#}");
        assert!(locked.exists() && !f.exists());
        assert!(check_password(&locked, &mut keys).is_err());
        assert!(check_password(&locked, &mut Keys::new("right")).is_ok());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_cut_or_changed_file_is_found_out() {
        let d = temp("damage");
        let f = d.join("big.bin");
        fs::write(&f, vec![9u8; CHUNK + 100]).unwrap();
        let locked = lock_file(&f, &test_key("pw"), &AtomicBool::new(false)).unwrap();
        let bytes = fs::read(&locked).unwrap();
        // cut at the chunk boundary: the first chunk was not sealed as the last
        fs::write(&locked, &bytes[..HEADER + CHUNK + TAG]).unwrap();
        let mut keys = Keys::new("pw");
        assert!(decrypt_to(&locked, &mut Vec::new(), &mut keys, &AtomicBool::new(false)).is_err());
        let mut changed = bytes.clone();
        changed[HEADER + CHUNK + TAG + 3] ^= 1;
        fs::write(&locked, &changed).unwrap();
        let e = decrypt_to(&locked, &mut Vec::new(), &mut keys, &AtomicBool::new(false)).unwrap_err();
        assert!(matches!(e.downcast_ref::<LockError>(), Some(LockError::Damaged)), "{e:#}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_recovery_code_opens_what_a_forgotten_password_locked() {
        let d = temp("recovery");
        let f = d.join("a.txt");
        fs::write(&f, b"keep me").unwrap();
        let code = new_recovery_code().unwrap();
        assert_eq!(code.len(), 32 + 7);
        assert_eq!(recovery_code(&code.to_lowercase().replace('-', " ")).as_deref(), Some(code.replace('-', "").as_str()));
        assert!(recovery_code("not a code").is_none());
        let locked = lock_file_with(&f, &test_key("forgotten"), Some(&Key::recovery(&code).unwrap()), &AtomicBool::new(false)).unwrap();
        assert!(header_of(&locked).unwrap().has_recovery());
        assert!(check_password(&locked, &mut Keys::new("guess")).is_err());
        let other = new_recovery_code().unwrap();
        assert!(check_password(&locked, &mut Keys::new(&other)).is_err());
        unlock_file(&locked, &mut Keys::new(&code), &AtomicBool::new(false)).unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"keep me");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_new_password_replaces_the_old_one_and_the_content_stays() {
        let d = temp("change");
        let f = d.join("a.bin");
        let data: Vec<u8> = (0..CHUNK + 5).map(|x| (x % 7) as u8).collect();
        fs::write(&f, &data).unwrap();
        let code = new_recovery_code().unwrap();
        let locked = lock_file_with(&f, &test_key("old"), Some(&Key::recovery(&code).unwrap()), &AtomicBool::new(false)).unwrap();
        let new_key = Key::derive("new", [9u8; 16], Params { m_kib: 64, t: 1, p: 1 }).unwrap();
        assert!(change_password(&locked, &mut Keys::new("wrong"), &new_key, &AtomicBool::new(false)).is_err());
        change_password(&locked, &mut Keys::new("old"), &new_key, &AtomicBool::new(false)).unwrap();
        assert!(check_password(&locked, &mut Keys::new("old")).is_err());
        assert!(check_password(&locked, &mut Keys::new(&code)).is_ok(), "the recovery code still opens it");
        let mut out = Vec::new();
        decrypt_to(&locked, &mut out, &mut Keys::new("new"), &AtomicBool::new(false)).unwrap();
        assert_eq!(out, data);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn an_opened_file_is_locked_back_the_way_it_was() {
        let d = temp("relock");
        let f = d.join("a.txt");
        fs::write(&f, b"one").unwrap();
        let locked = lock_file(&f, &test_key("pw"), &AtomicBool::new(false)).unwrap();
        let sealer = Sealer::of(&locked, &mut Keys::new("pw")).unwrap();
        let edited = d.join("edited.txt");
        fs::write(&edited, b"two, longer").unwrap();
        relock_into(&edited, &locked, &sealer, &AtomicBool::new(false)).unwrap();
        let mut out = Vec::new();
        decrypt_to(&locked, &mut out, &mut Keys::new("pw"), &AtomicBool::new(false)).unwrap();
        assert_eq!(out, b"two, longer");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn names_and_folders() {
        assert_eq!(locked_path(Path::new(r"C:\a\b.txt")), PathBuf::from(r"C:\a\b.txt.dslock"));
        assert_eq!(plain_path(Path::new(r"C:\a\b.txt.dslock")), Some(PathBuf::from(r"C:\a\b.txt")));
        assert_eq!(plain_path(Path::new(r"C:\a\b.txt")), None);
        let d = temp("folder");
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join("a.txt"), b"a").unwrap();
        fs::write(d.join("sub").join("b.txt"), b"b").unwrap();
        fs::write(d.join("desktop.ini"), b"x").unwrap();
        assert_eq!(files_under(&d, false).len(), 2);
        let key = test_key("pw");
        for f in files_under(&d, false) {
            lock_file(&f, &key, &AtomicBool::new(false)).unwrap();
        }
        assert_eq!(files_under(&d, false).len(), 0);
        assert_eq!(files_under(&d, true).len(), 2);
        assert!(d.join("desktop.ini").exists());
        let _ = fs::remove_dir_all(&d);
    }
}
