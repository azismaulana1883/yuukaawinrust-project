//! Compact binary virus signature database (`yuukaadb.bin`) + 8 MB Bloom filter +
//! ClamAV (`.cvd`/`.hdb`/`.hsb`/`.mdb`) & MalwareBazaar feed importers + WinHTTP sync.

use std::{
    collections::HashMap,
    env,
    ffi::c_void,
    fs::{self, File},
    io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const MAGIC: [u8; 8] = *b"YGDB0001";
const HEADER_SIZE: u64 = 64;
const SHA256_REC_SIZE: usize = 38; // 32 digest + 4 off + 2 len
const MD5_REC_SIZE: usize = 22;    // 16 digest + 4 off + 2 len
const PESEC_REC_SIZE: usize = 30;  // 16 md5 + 8 size + 4 off + 2 len

const BLOOM_MAX_BYTES: usize = 8 * 1024 * 1024; // 8 MiB bitset even for millions of hashes
const BLOOM_MIN_BYTES: usize = 64 * 1024;

// Standard harmless industry test signature (EICAR-Standard-Antivirus-Test-File).
const EICAR_SHA256: [u8; 32] = [
    0x27, 0x5a, 0x02, 0x1b, 0xbf, 0xb6, 0x48, 0x9e, 0x54, 0xd4, 0x71, 0x89, 0x9f, 0x7d, 0xb9, 0xd1,
    0x66, 0x3f, 0xc6, 0x95, 0xec, 0x2f, 0xe2, 0xa2, 0xc4, 0x53, 0x8a, 0xab, 0xf6, 0x51, 0xfd, 0x0f,
];

#[derive(Clone, Debug, Default)]
pub struct DbStats {
    pub sha256_count: u64,
    pub md5_count: u64,
    pub pe_sec_count: u64,
    pub updated_unix: u64,
    pub bloom_bytes: usize,
    pub db_file_bytes: u64,
    pub source_note: String,
}

impl DbStats {
    pub fn total_signatures(&self) -> u64 {
        self.sha256_count + self.md5_count + self.pe_sec_count + 1 // +1 built-in EICAR
    }
}

/// Low-RAM signature database: only the compact Bloom filter resides in RAM; exact hits binary-search disk.
pub struct SignatureDb {
    pub db_path: PathBuf,
    pub stats: DbStats,
    bloom: Vec<u8>,
    sha256_off: u64,
    md5_off: u64,
    pe_sec_off: u64,
    strings_off: u64,
}

impl SignatureDb {
    pub fn empty(db_path: PathBuf) -> Self {
        Self {
            db_path,
            stats: DbStats {
                source_note: "Built-in EICAR + Heuristic Engine (no external DB loaded yet)".into(),
                ..Default::default()
            },
            bloom: Vec::new(),
            sha256_off: HEADER_SIZE,
            md5_off: HEADER_SIZE,
            pe_sec_off: HEADER_SIZE,
            strings_off: HEADER_SIZE,
        }
    }

    /// Loads header + Bloom filter (~64 KB to 8 MB) from `db_path`.
    pub fn load(db_path: &Path) -> Self {
        let meta_path = db_path.with_extension("meta");
        let note = fs::read_to_string(&meta_path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let Ok(mut f) = File::open(db_path) else {
            return Self::empty(db_path.to_path_buf());
        };
        let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if file_len < HEADER_SIZE {
            return Self::empty(db_path.to_path_buf());
        }
        let mut hdr = [0u8; HEADER_SIZE as usize];
        if f.read_exact(&mut hdr).is_err() || hdr[..8] != MAGIC {
            return Self::empty(db_path.to_path_buf());
        }
        let u64_at = |o: usize| u64::from_le_bytes(hdr[o..o + 8].try_into().unwrap_or([0; 8]));
        let updated_unix = u64_at(8);
        let sha256_count = u64_at(16);
        let md5_count = u64_at(24);
        let pe_sec_count = u64_at(32);
        let bloom_len = u64_at(40) as usize;
        let strings_off = u64_at(48);

        if bloom_len > BLOOM_MAX_BYTES * 2 || strings_off > file_len {
            return Self::empty(db_path.to_path_buf());
        }
        let mut bloom = vec![0u8; bloom_len];
        if !bloom.is_empty() && f.read_exact(&mut bloom).is_err() {
            return Self::empty(db_path.to_path_buf());
        }

        let sha256_off = HEADER_SIZE + bloom_len as u64;
        let md5_off = sha256_off + sha256_count * SHA256_REC_SIZE as u64;
        let pe_sec_off = md5_off + md5_count * MD5_REC_SIZE as u64;
        if pe_sec_off + pe_sec_count * PESEC_REC_SIZE as u64 > strings_off {
            return Self::empty(db_path.to_path_buf());
        }

        Self {
            db_path: db_path.to_path_buf(),
            stats: DbStats {
                sha256_count,
                md5_count,
                pe_sec_count,
                updated_unix,
                bloom_bytes: bloom_len,
                db_file_bytes: file_len,
                source_note: note.unwrap_or_else(|| "Custom Local Index (yuukaadb.bin)".into()),
            },
            bloom,
            sha256_off,
            md5_off,
            pe_sec_off,
            strings_off,
        }
    }

    pub fn lookup_sha256(&self, digest: &[u8; 32]) -> Option<String> {
        if *digest == EICAR_SHA256 {
            return Some("EICAR-Test-File (Standard AV Check)".into());
        }
        if self.stats.sha256_count == 0 || !bloom_might_contain(&self.bloom, digest) {
            return None;
        }
        self.bsearch_fixed(self.sha256_off, self.stats.sha256_count, SHA256_REC_SIZE, digest)
    }

    pub fn lookup_md5(&self, digest: &[u8; 16]) -> Option<String> {
        if self.stats.md5_count == 0 || !bloom_might_contain(&self.bloom, digest) {
            return None;
        }
        self.bsearch_fixed(self.md5_off, self.stats.md5_count, MD5_REC_SIZE, digest)
    }

    pub fn lookup_pe_section(&self, md5: &[u8; 16], sec_size: u64) -> Option<String> {
        if self.stats.pe_sec_count == 0 || !bloom_might_contain(&self.bloom, md5) {
            return None;
        }
        let mut key = [0u8; 24];
        key[..16].copy_from_slice(md5);
        key[16..24].copy_from_slice(&sec_size.to_le_bytes());
        self.bsearch_fixed(self.pe_sec_off, self.stats.pe_sec_count, PESEC_REC_SIZE, &key)
    }

    fn bsearch_fixed(&self, base_off: u64, count: u64, rec_size: usize, key: &[u8]) -> Option<String> {
        let mut f = File::open(&self.db_path).ok()?;
        let mut lo = 0u64;
        let mut hi = count;
        let mut rec = vec![0u8; rec_size];
        let klen = key.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let pos = base_off + mid * rec_size as u64;
            f.seek(SeekFrom::Start(pos)).ok()?;
            f.read_exact(&mut rec).ok()?;
            match rec[..klen].cmp(key) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let off = u32::from_le_bytes(rec[klen..klen + 4].try_into().ok()?) as u64;
                    let len = u16::from_le_bytes(rec[klen + 4..klen + 6].try_into().ok()?) as usize;
                    f.seek(SeekFrom::Start(self.strings_off + off)).ok()?;
                    let mut name = vec![0u8; len.min(256)];
                    f.read_exact(&mut name).ok()?;
                    return Some(String::from_utf8_lossy(&name).to_string());
                }
            }
        }
        None
    }
}

/// Returns base data directory (`%ProgramData%\YuukaaGuard`, falling back to `%LOCALAPPDATA%\YuukaaGuard` when not writable).
pub fn data_dir() -> PathBuf {
    if let Some(pd) = env::var_os("ProgramData") {
        let dir = PathBuf::from(pd).join("YuukaaGuard");
        if fs::create_dir_all(dir.join("db")).is_ok() {
            return dir;
        }
    }
    let local = env::var_os("LOCALAPPDATA").unwrap_or_else(|| r"C:\Temp".into());
    let dir = PathBuf::from(local).join("YuukaaGuard");
    let _ = fs::create_dir_all(dir.join("db"));
    dir
}

pub fn default_db_path() -> PathBuf {
    data_dir().join("db").join("yuukaadb.bin")
}

pub fn auth_key_path() -> PathBuf {
    data_dir().join("malwarebazaar_key.txt")
}

pub fn load_auth_key() -> Option<String> {
    fs::read_to_string(auth_key_path())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn save_auth_key(key: &str) -> Result<(), String> {
    let p = auth_key_path();
    if let Some(par) = p.parent() {
        fs::create_dir_all(par).map_err(|e| e.to_string())?;
    }
    fs::write(p, key.trim()).map_err(|e| e.to_string())
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// ---------- Bloom Filter Helpers ----------

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn bloom_bits(digest: &[u8], total_bits: u64) -> [u64; 3] {
    let a = u64::from_le_bytes(digest[0..8].try_into().unwrap_or([0; 8]));
    let b = if digest.len() >= 16 {
        u64::from_le_bytes(digest[8..16].try_into().unwrap_or([0; 8]))
    } else {
        splitmix64(a)
    };
    let c = if digest.len() >= 24 {
        u64::from_le_bytes(digest[16..24].try_into().unwrap_or([0; 8]))
    } else {
        splitmix64(a ^ b)
    };
    [
        splitmix64(a) % total_bits,
        splitmix64(b ^ 0xA5A5_5A5A_1234_5678) % total_bits,
        splitmix64(c ^ 0xDEAD_BEEF_CAFE_BABE) % total_bits,
    ]
}

fn bloom_insert(bloom: &mut [u8], digest: &[u8]) {
    if bloom.is_empty() {
        return;
    }
    let total_bits = (bloom.len() as u64) * 8;
    for bit in bloom_bits(digest, total_bits) {
        bloom[(bit / 8) as usize] |= 1u8 << (bit % 8);
    }
}

fn bloom_might_contain(bloom: &[u8], digest: &[u8]) -> bool {
    if bloom.is_empty() {
        return true;
    }
    let total_bits = (bloom.len() as u64) * 8;
    bloom_bits(digest, total_bits)
        .into_iter()
        .all(|bit| (bloom[(bit / 8) as usize] & (1u8 << (bit % 8))) != 0)
}

// ---------- Database Builder & Signature Parsers ----------

#[derive(Default)]
pub struct DbBuilder {
    pub sha256: Vec<([u8; 32], String)>,
    pub md5: Vec<([u8; 16], String)>,
    pub pe_sec: Vec<([u8; 16], u64, String)>,
}

fn decode_hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let trimmed = s.trim();
    if trimmed.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    let bytes = trimmed.as_bytes();
    for i in 0..N {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SigFileKind {
    Hdb,
    Hsb,
    Mdb,
    HashList,
}

impl DbBuilder {
    /// Parses a single signature line from ClamAV `.hdb`/`.hsb`/`.mdb` or MalwareBazaar `.txt`/`.csv`.
    pub fn ingest_line(&mut self, line: &str, kind: SigFileKind) {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with('"') && t.contains("sha256_hash") {
            return;
        }
        match kind {
            SigFileKind::Hdb => {
                let mut parts = t.split(':');
                let Some(hex) = parts.next() else { return };
                let Some(_sz) = parts.next() else { return };
                let Some(name) = parts.next() else { return };
                if let Some(d) = decode_hex::<16>(hex) {
                    self.md5.push((d, sanitize_name(name)));
                }
            }
            SigFileKind::Hsb => {
                let mut parts = t.split(':');
                let Some(hex) = parts.next() else { return };
                let Some(_sz) = parts.next() else { return };
                let Some(name) = parts.next() else { return };
                if let Some(d) = decode_hex::<32>(hex) {
                    self.sha256.push((d, sanitize_name(name)));
                }
            }
            SigFileKind::Mdb => {
                let mut parts = t.split(':');
                let Some(sz_s) = parts.next() else { return };
                let Some(hex) = parts.next() else { return };
                let Some(name) = parts.next() else { return };
                if let (Ok(sz), Some(d)) = (sz_s.trim().parse::<u64>(), decode_hex::<16>(hex)) {
                    self.pe_sec.push((d, sz, sanitize_name(name)));
                }
            }
            SigFileKind::HashList => {
                // Handles plain SHA-256 lines (`abcdef...`), `sha256,FamilyName`, or MalwareBazaar quoted CSV.
                let cols: Vec<&str> = t.split(',').map(|c| c.trim().trim_matches('"')).collect();
                if cols.len() >= 2 {
                    if let Some(d) = decode_hex::<32>(cols[0]) {
                        let nm = if cols[1].is_empty() { "MalwareBazaar.Threat" } else { cols[1] };
                        self.sha256.push((d, sanitize_name(nm)));
                        return;
                    }
                    if let Some(d) = decode_hex::<32>(cols[1]) {
                        let nm = cols.get(8).copied().filter(|s| !s.is_empty()).unwrap_or("MalwareBazaar.Threat");
                        self.sha256.push((d, sanitize_name(nm)));
                        return;
                    }
                }
                if let Some(d) = decode_hex::<32>(cols[0]) {
                    self.sha256.push((d, "MalwareBazaar.ListedHash".into()));
                } else if let Some(d) = decode_hex::<16>(cols[0]) {
                    self.md5.push((d, "Malware.ListedMD5".into()));
                }
            }
        }
    }

    /// Merges existing records from `db_path` so incremental updates preserve previously imported signatures.
    pub fn merge_existing(&mut self, db_path: &Path) {
        let Ok(mut f) = File::open(db_path) else { return };
        let mut hdr = [0u8; HEADER_SIZE as usize];
        if f.read_exact(&mut hdr).is_err() || hdr[..8] != MAGIC {
            return;
        }
        let u64_at = |o: usize| u64::from_le_bytes(hdr[o..o + 8].try_into().unwrap_or([0; 8]));
        let sha_cnt = u64_at(16) as usize;
        let md5_cnt = u64_at(24) as usize;
        let sec_cnt = u64_at(32) as usize;
        let bloom_len = u64_at(40);
        let strings_off = u64_at(48);

        let mut str_pool = Vec::new();
        if f.seek(SeekFrom::Start(strings_off)).is_err() || f.read_to_end(&mut str_pool).is_err() {
            return;
        }
        let read_str = |off: u32, len: u16| -> String {
            let s = off as usize;
            let e = s.saturating_add(len as usize).min(str_pool.len());
            if s < e { String::from_utf8_lossy(&str_pool[s..e]).to_string() } else { "Threat".into() }
        };

        if f.seek(SeekFrom::Start(HEADER_SIZE + bloom_len)).is_ok() {
            let mut rec = [0u8; SHA256_REC_SIZE];
            for _ in 0..sha_cnt {
                if f.read_exact(&mut rec).is_err() { break; }
                let d: [u8; 32] = rec[0..32].try_into().unwrap();
                let off = u32::from_le_bytes(rec[32..36].try_into().unwrap());
                let len = u16::from_le_bytes(rec[36..38].try_into().unwrap());
                self.sha256.push((d, read_str(off, len)));
            }
            let mut rec = [0u8; MD5_REC_SIZE];
            for _ in 0..md5_cnt {
                if f.read_exact(&mut rec).is_err() { break; }
                let d: [u8; 16] = rec[0..16].try_into().unwrap();
                let off = u32::from_le_bytes(rec[16..20].try_into().unwrap());
                let len = u16::from_le_bytes(rec[20..22].try_into().unwrap());
                self.md5.push((d, read_str(off, len)));
            }
            let mut rec = [0u8; PESEC_REC_SIZE];
            for _ in 0..sec_cnt {
                if f.read_exact(&mut rec).is_err() { break; }
                let d: [u8; 16] = rec[0..16].try_into().unwrap();
                let sz = u64::from_le_bytes(rec[16..24].try_into().unwrap());
                let off = u32::from_le_bytes(rec[24..28].try_into().unwrap());
                let len = u16::from_le_bytes(rec[28..30].try_into().unwrap());
                self.pe_sec.push((d, sz, read_str(off, len)));
            }
        }
    }

    /// Writes a sorted, deduplicated compact `yuukaadb.bin` + Bloom filter atomically.
    pub fn build_to_file(mut self, out_path: &Path, source_note: &str) -> Result<DbStats, String> {
        self.sha256.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        self.sha256.dedup_by(|a, b| a.0 == b.0);
        self.md5.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        self.md5.dedup_by(|a, b| a.0 == b.0);
        self.pe_sec.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        self.pe_sec.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);

        let total = self.sha256.len() + self.md5.len() + self.pe_sec.len();
        let target_bits = (total * 10).max(BLOOM_MIN_BYTES * 8);
        let bloom_len = (target_bits / 8).next_power_of_two().clamp(BLOOM_MIN_BYTES, BLOOM_MAX_BYTES);
        let mut bloom = vec![0u8; bloom_len];

        let mut str_map: HashMap<String, (u32, u16)> = HashMap::new();
        let mut str_pool: Vec<u8> = Vec::new();
        let mut intern = |s: &str| -> (u32, u16) {
            if let Some(&v) = str_map.get(s) {
                return v;
            }
            let bytes = s.as_bytes();
            let capped = &bytes[..bytes.len().min(200)];
            let off = str_pool.len() as u32;
            let len = capped.len() as u16;
            str_pool.extend_from_slice(capped);
            str_map.insert(s.to_string(), (off, len));
            (off, len)
        };

        for (d, _) in &self.sha256 {
            bloom_insert(&mut bloom, d);
        }
        for (d, _) in &self.md5 {
            bloom_insert(&mut bloom, d);
        }
        for (d, _, _) in &self.pe_sec {
            bloom_insert(&mut bloom, d);
        }

        if let Some(par) = out_path.parent() {
            fs::create_dir_all(par).map_err(|e| e.to_string())?;
        }
        let tmp = out_path.with_extension("tmp");
        let sha_cnt = self.sha256.len() as u64;
        let md5_cnt = self.md5.len() as u64;
        let sec_cnt = self.pe_sec.len() as u64;
        let strings_off = HEADER_SIZE
            + bloom_len as u64
            + sha_cnt * SHA256_REC_SIZE as u64
            + md5_cnt * MD5_REC_SIZE as u64
            + sec_cnt * PESEC_REC_SIZE as u64;
        let now = unix_now();

        {
            let f = File::create(&tmp).map_err(|e| e.to_string())?;
            let mut w = BufWriter::new(f);
            let mut hdr = [0u8; HEADER_SIZE as usize];
            hdr[..8].copy_from_slice(&MAGIC);
            hdr[8..16].copy_from_slice(&now.to_le_bytes());
            hdr[16..24].copy_from_slice(&sha_cnt.to_le_bytes());
            hdr[24..32].copy_from_slice(&md5_cnt.to_le_bytes());
            hdr[32..40].copy_from_slice(&sec_cnt.to_le_bytes());
            hdr[40..48].copy_from_slice(&(bloom_len as u64).to_le_bytes());
            hdr[48..56].copy_from_slice(&strings_off.to_le_bytes());
            w.write_all(&hdr).map_err(|e| e.to_string())?;
            w.write_all(&bloom).map_err(|e| e.to_string())?;

            for (d, name) in &self.sha256 {
                let (off, len) = intern(name);
                w.write_all(d).map_err(|e| e.to_string())?;
                w.write_all(&off.to_le_bytes()).map_err(|e| e.to_string())?;
                w.write_all(&len.to_le_bytes()).map_err(|e| e.to_string())?;
            }
            for (d, name) in &self.md5 {
                let (off, len) = intern(name);
                w.write_all(d).map_err(|e| e.to_string())?;
                w.write_all(&off.to_le_bytes()).map_err(|e| e.to_string())?;
                w.write_all(&len.to_le_bytes()).map_err(|e| e.to_string())?;
            }
            for (d, sz, name) in &self.pe_sec {
                let (off, len) = intern(name);
                w.write_all(d).map_err(|e| e.to_string())?;
                w.write_all(&sz.to_le_bytes()).map_err(|e| e.to_string())?;
                w.write_all(&off.to_le_bytes()).map_err(|e| e.to_string())?;
                w.write_all(&len.to_le_bytes()).map_err(|e| e.to_string())?;
            }
            w.write_all(&str_pool).map_err(|e| e.to_string())?;
            w.flush().map_err(|e| e.to_string())?;
        }

        if out_path.exists() {
            let _ = fs::remove_file(out_path);
        }
        fs::rename(&tmp, out_path).map_err(|e| e.to_string())?;
        let _ = fs::write(out_path.with_extension("meta"), source_note);
        let db_file_bytes = fs::metadata(out_path).map(|m| m.len()).unwrap_or(0);

        Ok(DbStats {
            sha256_count: sha_cnt,
            md5_count: md5_cnt,
            pe_sec_count: sec_cnt,
            updated_unix: now,
            bloom_bytes: bloom_len,
            db_file_bytes,
            source_note: source_note.to_string(),
        })
    }
}

fn sanitize_name(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() { "Generic.Malware".into() } else { s.chars().take(120).collect() }
}

fn ingest_file(path: &Path, kind: SigFileKind, builder: &mut DbBuilder) -> Result<(), String> {
    let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let reader = BufReader::new(f);
    for line in reader.lines().map_while(Result::ok) {
        builder.ingest_line(&line, kind);
    }
    Ok(())
}

/// Imports a ClamAV `.cvd` file (512-byte `ClamAV-VDB:...` header + `tar.gz` payload) or a plain `.hsb/.hdb/.mdb/.txt/.csv` signature file.
pub fn import_signature_file(src: &Path, db_path: &Path, merge: bool) -> Result<DbStats, String> {
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let mut builder = DbBuilder::default();
    if merge {
        builder.merge_existing(db_path);
    }

    let label = if ext == "cvd" || ext == "cld" {
        extract_and_ingest_cvd(src, &mut builder)?
    } else if ext == "json" {
        let json = fs::read_to_string(src).map_err(|e| format!("{}: {e}", src.display()))?;
        builder.ingest_tweetfeed_json(&json);
        if builder.sha256.is_empty() {
            extract_json_sha256_pairs(&json, &mut builder);
        }
        format!("Imported JSON {}", src.file_name().and_then(|n| n.to_str()).unwrap_or("feed"))
    } else {
        let kind = match ext.as_str() {
            "hdb" => SigFileKind::Hdb,
            "hsb" => SigFileKind::Hsb,
            "mdb" => SigFileKind::Mdb,
            _ => SigFileKind::HashList,
        };
        ingest_file(src, kind, &mut builder)?;
        format!("Imported {}", src.file_name().and_then(|n| n.to_str()).unwrap_or("local file"))
    };

    builder.build_to_file(db_path, &label)
}

fn extract_and_ingest_cvd(cvd_path: &Path, builder: &mut DbBuilder) -> Result<String, String> {
    let mut f = File::open(cvd_path).map_err(|e| e.to_string())?;
    let mut hdr = [0u8; 512];
    f.read_exact(&mut hdr).map_err(|_| "Invalid CVD file (too small)".to_string())?;
    let hdr_txt = String::from_utf8_lossy(&hdr);
    if !hdr_txt.starts_with("ClamAV-VDB:") {
        return Err("Not a valid ClamAV .cvd file (missing ClamAV-VDB header)".into());
    }
    let ver = hdr_txt.split(':').nth(2).unwrap_or("?");

    let work = env::temp_dir().join(format!("yuukaaguard_cvd_{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let tgz = work.join("db.tar.gz");
    {
        let mut out = BufWriter::new(File::create(&tgz).map_err(|e| e.to_string())?);
        std::io::copy(&mut f, &mut out).map_err(|e| e.to_string())?;
    }

    // Use built-in Windows tar.exe (`C:\Windows\System32\tar.exe`) to extract streaming without large RAM allocation.
    let status = Command::new("tar.exe")
        .args(["-xzf", "db.tar.gz"])
        .current_dir(&work)
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("tar.exe: {e}"))?;
    if !status.status.success() {
        let _ = fs::remove_dir_all(&work);
        return Err(format!("CVD extract failed: {}", String::from_utf8_lossy(&status.stderr).trim()));
    }

    if let Ok(rd) = fs::read_dir(&work) {
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_file() {
                continue;
            }
            match p.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()).as_deref() {
                Some("hdb") => { let _ = ingest_file(&p, SigFileKind::Hdb, builder); }
                Some("hsb") => { let _ = ingest_file(&p, SigFileKind::Hsb, builder); }
                Some("mdb") => { let _ = ingest_file(&p, SigFileKind::Mdb, builder); }
                _ => {}
            }
        }
    }
    let _ = fs::remove_dir_all(&work);
    Ok(format!("ClamAV CVD v{ver}"))
}

// ---------- Native WinHTTP Online Sync ----------

#[link(name = "winhttp")]
unsafe extern "system" {
    fn WinHttpOpen(agent: *const u16, access: u32, proxy: *const u16, bypass: *const u16, flags: u32) -> *mut c_void;
    fn WinHttpConnect(session: *mut c_void, server: *const u16, port: u16, reserved: u32) -> *mut c_void;
    fn WinHttpOpenRequest(conn: *mut c_void, verb: *const u16, obj: *const u16, ver: *const u16, ref_: *const u16, accept: *const *const u16, flags: u32) -> *mut c_void;
    fn WinHttpSendRequest(req: *mut c_void, hdrs: *const u16, hdrs_len: u32, opt: *const c_void, opt_len: u32, total_len: u32, ctx: usize) -> i32;
    fn WinHttpReceiveResponse(req: *mut c_void, reserved: *mut c_void) -> i32;
    fn WinHttpQueryHeaders(req: *mut c_void, level: u32, name: *const u16, buf: *mut c_void, len: *mut u32, idx: *mut u32) -> i32;
    fn WinHttpReadData(req: *mut c_void, buf: *mut c_void, to_read: u32, read: *mut u32) -> i32;
    fn WinHttpCloseHandle(h: *mut c_void) -> i32;
}

const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn winhttp_request(host: &str, path: &str, verb: &str, extra_hdr: Option<&str>, body: Option<&[u8]>, max_bytes: usize) -> Result<Vec<u8>, String> {
    unsafe {
        let ses = WinHttpOpen(wide("YuukaaGuard/0.1 (Windows)").as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, std::ptr::null(), std::ptr::null(), 0);
        if ses.is_null() {
            return Err("WinHttpOpen failed".into());
        }
        let conn = WinHttpConnect(ses, wide(host).as_ptr(), 443, 0);
        if conn.is_null() {
            WinHttpCloseHandle(ses);
            return Err(format!("Cannot connect to {host}"));
        }
        let req = WinHttpOpenRequest(conn, wide(verb).as_ptr(), wide(path).as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
        if req.is_null() {
            WinHttpCloseHandle(conn);
            WinHttpCloseHandle(ses);
            return Err("WinHttpOpenRequest failed".into());
        }

        let hdr_w = extra_hdr.map(wide);
        let (hptr, hlen) = hdr_w.as_ref().map_or((std::ptr::null(), 0u32), |w| (w.as_ptr(), (w.len() - 1) as u32));
        let (bptr, blen) = body.map_or((std::ptr::null(), 0u32), |b| (b.as_ptr().cast(), b.len() as u32));

        let sent = WinHttpSendRequest(req, hptr, hlen, bptr, blen, blen, 0);
        if sent == 0 || WinHttpReceiveResponse(req, std::ptr::null_mut()) == 0 {
            WinHttpCloseHandle(req);
            WinHttpCloseHandle(conn);
            WinHttpCloseHandle(ses);
            return Err(format!("HTTPS request to {host}{path} failed (check internet connection)"));
        }

        let mut status = 0u32;
        let mut sz = 4u32;
        let _ = WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), (&mut status as *mut u32).cast(), &mut sz, std::ptr::null_mut());
        if status >= 400 {
            WinHttpCloseHandle(req);
            WinHttpCloseHandle(conn);
            WinHttpCloseHandle(ses);
            return Err(format!("{host}{path} returned HTTP {status}"));
        }

        let mut out = Vec::new();
        let mut chunk = [0u8; 32768];
        loop {
            let mut got = 0u32;
            if WinHttpReadData(req, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut got) == 0 || got == 0 {
                break;
            }
            if out.len() + got as usize > max_bytes {
                WinHttpCloseHandle(req);
                WinHttpCloseHandle(conn);
                WinHttpCloseHandle(ses);
                return Err("Downloaded feed exceeds max safety limit".into());
            }
            out.extend_from_slice(&chunk[..got as usize]);
        }

        WinHttpCloseHandle(req);
        WinHttpCloseHandle(conn);
        WinHttpCloseHandle(ses);
        Ok(out)
    }
}

impl DbBuilder {
    /// Parses TweetFeed API JSON or CSV (`date,user,type,value,tags,tweet`), extracting SHA-256 and MD5 hashes.
    pub fn ingest_tweetfeed_json(&mut self, data: &str) {
        if data.trim_start().starts_with('[') {
            for obj in data.split('{') {
                let Some(val_pos) = obj.find("\"value\"") else { continue };
                let after_val = &obj[val_pos + 7..];
                let Some(q1) = after_val.find('"') else { continue };
                let rest = &after_val[q1 + 1..];
                let Some(q2) = rest.find('"') else { continue };
                let raw_val = &rest[..q2];

                let mut best_tag: Option<String> = None;
                if let Some(tag_pos) = obj.find("\"tags\"") {
                    let after_tags = &obj[tag_pos + 6..];
                    if let (Some(b1), Some(b2)) = (after_tags.find('['), after_tags.find(']'))
                        && b1 < b2
                    {
                        let inner = &after_tags[b1 + 1..b2];
                        for tok in inner.split('"') {
                            let clean = tok.trim().trim_start_matches('#');
                            if clean.is_empty() || clean.contains(',') || clean.chars().all(|c| c.is_whitespace()) {
                                continue;
                            }
                            if best_tag.is_none() || (best_tag.as_deref() == Some("malware") && !clean.eq_ignore_ascii_case("malware")) {
                                best_tag = Some(clean.to_string());
                            }
                        }
                    }
                }
                let threat = match best_tag {
                    Some(t) => sanitize_name(&format!("TweetFeed.{t}")),
                    None => "TweetFeed.Malware".into(),
                };
                if let Some(d) = decode_hex::<32>(raw_val) {
                    self.sha256.push((d, threat));
                } else if let Some(d) = decode_hex::<16>(raw_val) {
                    self.md5.push((d, threat));
                }
            }
            return;
        }

        for line in data.lines() {
            let cols: Vec<&str> = line.split(',').map(|c| c.trim().trim_matches('"')).collect();
            if cols.len() >= 4 {
                let kind = cols[2].to_ascii_lowercase();
                let val = cols[3];
                let raw_tag = cols.get(4).copied().unwrap_or("").trim().trim_start_matches('#');
                let threat = if raw_tag.is_empty() {
                    "TweetFeed.Malware".into()
                } else {
                    sanitize_name(&format!("TweetFeed.{raw_tag}"))
                };
                if kind == "sha256"
                    && let Some(d) = decode_hex::<32>(val)
                {
                    self.sha256.push((d, threat));
                } else if kind == "md5"
                    && let Some(d) = decode_hex::<16>(val)
                {
                    self.md5.push((d, threat));
                }
            }
        }
    }
}

/// Syncs free open public malware feeds (`api.tweetfeed.live` SHA-256 + `threatview.io` MD5) with zero API key needed.
pub fn sync_public_feeds(db_path: &Path, full_year: bool) -> Result<DbStats, String> {
    let tf_path = if full_year { "/v1/year/sha256" } else { "/v1/month/sha256" };
    let tf_bytes = winhttp_request("api.tweetfeed.live", tf_path, "GET", None, None, 64 * 1024 * 1024)?;
    let tf_txt = String::from_utf8_lossy(&tf_bytes);

    let mut builder = DbBuilder::default();
    builder.merge_existing(db_path);
    builder.ingest_tweetfeed_json(&tf_txt);

    let mut md5_ok = false;
    if let Ok(tv_bytes) = winhttp_request("threatview.io", "/Downloads/MD5-HASH-ALL.txt", "GET", None, None, 16 * 1024 * 1024) {
        let tv_txt = String::from_utf8_lossy(&tv_bytes);
        for line in tv_txt.lines() {
            builder.ingest_line(line, SigFileKind::HashList);
        }
        md5_ok = true;
    }

    if builder.sha256.is_empty() && builder.md5.is_empty() {
        return Err("Public threat feeds returned 0 hashes".into());
    }
    let note = match (full_year, md5_ok) {
        (true, true) => "TweetFeed (Year SHA-256) + ThreatView MD5",
        (true, false) => "TweetFeed (Year SHA-256)",
        (false, true) => "TweetFeed (Month SHA-256) + ThreatView MD5",
        (false, false) => "TweetFeed (Month SHA-256)",
    };
    builder.build_to_file(db_path, note)
}

/// Syncs recent malware SHA-256 hashes from MalwareBazaar (`mb-api.abuse.ch`, requires free Auth-Key).
pub fn sync_malwarebazaar(db_path: &Path) -> Result<DbStats, String> {
    let Some(key) = load_auth_key() else {
        return Err("MalwareBazaar requires a free Auth-Key (auth.abuse.ch). Save key first, or click Sync Public Feeds!".into());
    };
    let hdrs = format!("Content-Type: application/x-www-form-urlencoded\r\nAuth-Key: {key}\r\n");
    let json_bytes = winhttp_request("mb-api.abuse.ch", "/api/v1/", "POST", Some(&hdrs), Some(b"query=get_recent&selector=100"), 16 * 1024 * 1024)?;
    let raw_txt = String::from_utf8_lossy(&json_bytes);

    let mut builder = DbBuilder::default();
    builder.merge_existing(db_path);
    let before = builder.sha256.len();
    extract_json_sha256_pairs(&raw_txt, &mut builder);

    if builder.sha256.len() == before && builder.sha256.is_empty() {
        return Err("MalwareBazaar API returned 0 hashes (check Auth-Key validity)".into());
    }
    builder.build_to_file(db_path, "MalwareBazaar API (Recent 100)")
}

fn find_freshclam() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from(r"C:\Program Files\ClamAV\freshclam.exe"),
        PathBuf::from(r"C:\Program Files (x86)\ClamAV\freshclam.exe"),
    ];
    if let Some(p) = candidates.into_iter().find(|p| p.is_file()) {
        return Some(p);
    }
    env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|d| d.join("freshclam.exe"))
            .find(|p| p.is_file())
    })
}

/// Runs official ClamAV `freshclam.exe` (when installed) to fetch `daily.cvd`/`main.cvd` without CDN HTTP 403, then indexes into `db_path`.
pub fn sync_clamav_official(db_path: &Path) -> Result<DbStats, String> {
    let Some(fc) = find_freshclam() else {
        return Err("ClamAV (freshclam.exe) not found. Install 'winget install Cisco.ClamAV' or use Sync Public Feeds / Import Local (.cvd).".into());
    };
    let clam_dir = data_dir().join("clamav");
    fs::create_dir_all(&clam_dir).map_err(|e| e.to_string())?;
    let conf = clam_dir.join("freshclam.conf");
    let conf_body = format!(
        "DatabaseMirror database.clamav.net\nDatabaseDirectory {}\nChecks 24\n",
        clam_dir.display()
    );
    fs::write(&conf, conf_body).map_err(|e| e.to_string())?;

    let out = Command::new(&fc)
        .args(["--config-file", conf.to_string_lossy().as_ref()])
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("freshclam failed: {e}"))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let out_msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if msg.is_empty() { out_msg } else { msg };
        return Err(format!("freshclam error: {detail}"));
    }

    let mut builder = DbBuilder::default();
    builder.merge_existing(db_path);
    let mut labels = Vec::new();
    for fname in ["daily.cvd", "daily.cld", "main.cvd", "main.cld"] {
        let p = clam_dir.join(fname);
        if p.is_file() {
            if let Ok(lbl) = extract_and_ingest_cvd(&p, &mut builder) {
                labels.push(lbl);
            }
        }
    }
    if labels.is_empty() {
        return Err("freshclam finished but no .cvd database files were found".into());
    }
    builder.build_to_file(db_path, &format!("Official ClamAV ({})", labels.join(" + ")))
}

fn extract_json_sha256_pairs(json: &str, builder: &mut DbBuilder) {
    let mut cur_hash: Option<[u8; 32]> = None;
    let mut cur_sig: Option<String> = None;
    for chunk in json.split('"') {
        if let Some(d) = decode_hex::<32>(chunk) {
            if let Some(prev) = cur_hash.take() {
                builder.sha256.push((prev, cur_sig.take().unwrap_or_else(|| "MalwareBazaar.Threat".into())));
            }
            cur_hash = Some(d);
            cur_sig = None;
        } else if cur_hash.is_some()
            && !chunk.trim().is_empty()
            && !chunk.contains(':')
            && !chunk.contains('{')
            && !chunk.contains('[')
            && !matches!(chunk, "ok" | "sha256_hash" | "signature" | "file_name" | "query_status" | "data" | "null")
            && cur_sig.is_none()
            && chunk.len() <= 48
            && chunk.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
        {
            cur_sig = Some(chunk.to_string());
        }
    }
    if let Some(last) = cur_hash {
        builder.sha256.push((last, cur_sig.unwrap_or_else(|| "MalwareBazaar.Threat".into())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn parses_hdb_hsb_mdb_and_malwarebazaar_lines() {
        let mut b = DbBuilder::default();
        b.ingest_line("44d88612fea8a8f36de82e1278abb02f:68:Eicar-Test-Signature", SigFileKind::Hdb);
        b.ingest_line("275a021bbfb6489e54d471899f7db9d1663fc695ec2fe2a2c4538aabf651fd0f:68:Win.Test.EICAR_HDB-1", SigFileKind::Hsb);
        b.ingest_line("4096:0123456789abcdef0123456789abcdef:Win.Packed.SectionX", SigFileKind::Mdb);
        b.ingest_line("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa,RedLineStealer", SigFileKind::HashList);
        b.ingest_line("# comment skipped", SigFileKind::HashList);

        assert_eq!(b.md5.len(), 1);
        assert_eq!(b.sha256.len(), 2);
        assert_eq!(b.pe_sec.len(), 1);
        assert_eq!(b.pe_sec[0].1, 4096);
        assert_eq!(b.sha256[1].1, "RedLineStealer");
    }

    #[test]
    fn compiles_bloom_and_binary_db_with_exact_lookups() {
        let tmp = env::temp_dir().join(format!("yuukaadb_test_{}.bin", std::process::id()));
        let mut b = DbBuilder::default();
        let sample_hash = decode_hex::<32>("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").unwrap();
        let miss_hash = decode_hex::<32>("cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc").unwrap();
        let sample_md5 = decode_hex::<16>("11223344556677889900aabbccddeeff").unwrap();
        let sec_md5 = decode_hex::<16>("ffeeddccbbaa00998877665544332211").unwrap();

        b.sha256.push((sample_hash, "Trojan.AgentTesla".into()));
        b.md5.push((sample_md5, "Adware.Generic".into()));
        b.pe_sec.push((sec_md5, 8192, "PE.SectionDropper".into()));

        let stats = b.build_to_file(&tmp, "UnitTest DB").unwrap();
        assert_eq!(stats.sha256_count, 1);
        assert_eq!(stats.md5_count, 1);
        assert_eq!(stats.pe_sec_count, 1);

        let loaded = SignatureDb::load(&tmp);
        assert_eq!(loaded.lookup_sha256(&sample_hash).as_deref(), Some("Trojan.AgentTesla"));
        assert_eq!(loaded.lookup_sha256(&miss_hash), None);
        assert_eq!(loaded.lookup_md5(&sample_md5).as_deref(), Some("Adware.Generic"));
        assert_eq!(loaded.lookup_pe_section(&sec_md5, 8192).as_deref(), Some("PE.SectionDropper"));
        assert_eq!(loaded.lookup_pe_section(&sec_md5, 4096), None);

        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_file(tmp.with_extension("meta"));
    }

    #[test]
    fn eicar_built_in_signature_matches() {
        let eicar = b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
        let digest: [u8; 32] = Sha256::digest(eicar).into();
        let db = SignatureDb::empty(PathBuf::from("nonexistent.bin"));
        assert!(db.lookup_sha256(&digest).is_some());
    }

    #[test]
    fn parses_tweetfeed_json_sha256_and_tags() {
        let sample = r##"[
            {"date":"2026-12-23","type":"sha256","value":"deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef","tags":["#malware","#LummaStealer"]},
            {"date":"2026-12-23","type":"sha256","value":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","tags":[]}
        ]"##;
        let csv = "2026-12-23,user,sha256,1111111111111111111111111111111111111111111111111111111111111111,#ransomware,url\n2026-12-23,user,md5,22222222222222222222222222222222,#stealer,url\n2026-12-23,user,domain,bad.example,#phishing,url\n";
        let mut b = DbBuilder::default();
        b.ingest_tweetfeed_json(sample);
        b.ingest_tweetfeed_json(csv);
        assert_eq!(b.sha256.len(), 3);
        assert_eq!(b.md5.len(), 1);
        assert_eq!(b.sha256[0].1, "TweetFeed.LummaStealer");
        assert_eq!(b.sha256[1].1, "TweetFeed.Malware");
        assert_eq!(b.sha256[2].1, "TweetFeed.ransomware");
        assert_eq!(b.md5[0].1, "TweetFeed.stealer");
    }
}
