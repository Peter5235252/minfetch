//! minfetch — a tiny, fast system information tool.
//!
//! Philosophy: read /proc and /sys directly, print, exit.
//! No config files, no daemon, no dependencies, no shelling out.

use std::borrow::Cow;
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

mod logos;
mod sys;

use logos::Logo;

const VERSION: &str = env!("CARGO_PKG_VERSION");

// ── Small helpers ────────────────────────────────────────────────────────────

fn eql(a: &[u8], b: &[u8]) -> bool {
    a == b
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

fn trim(s: &[u8]) -> &[u8] {
    let mut start = 0;
    let mut end = s.len();
    while start < end && is_space(s[start]) {
        start += 1;
    }
    while end > start && is_space(s[end - 1]) {
        end -= 1;
    }
    &s[start..end]
}

fn trim_end(s: &[u8]) -> &[u8] {
    let mut end = s.len();
    while end > 0 && is_space(s[end - 1]) {
        end -= 1;
    }
    &s[..end]
}

fn trim_spaces_end(s: &[u8]) -> &[u8] {
    let mut end = s.len();
    while end > 0 && s[end - 1] == b' ' {
        end -= 1;
    }
    &s[..end]
}

/// Split on any of `delims`, skipping empty tokens.
fn split_tokens<'a>(s: &'a [u8], delims: &[u8]) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, &b) in s.iter().enumerate() {
        if delims.contains(&b) {
            if let Some(st) = start.take() {
                out.push(&s[st..i]);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(st) = start {
        out.push(&s[st..]);
    }
    out
}

fn parse_u64(s: &[u8]) -> Option<u64> {
    std::str::from_utf8(s).ok()?.parse::<u64>().ok()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn basename(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|&b| b == b'/') {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

/// Read a whole file from /proc or /sys. Returns None on any error.
///
/// procfs reports a size of 0, so stream instead of trusting stat().
fn read_file(path: &Path) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    let mut data = Vec::new();
    file.take(8u64 << 20).read_to_end(&mut data).ok()?;
    Some(data)
}

/// Read a small file and trim its trailing whitespace.
fn read_line(path: &Path) -> Option<Vec<u8>> {
    let data = read_file(path)?;
    Some(trim_end(&data).to_vec())
}

fn read_line_fmt(path: PathBuf) -> Option<Vec<u8>> {
    read_line(&path)
}

/// Turn bytes from `OsStr::as_encoded_bytes` (plus ASCII fragments) back into an OsString.
fn os_string_from_bytes(bytes: Vec<u8>) -> std::ffi::OsString {
    // SAFETY: callers only pass bytes obtained from `as_encoded_bytes()` or
    // ASCII fragments appended to them.
    unsafe { std::ffi::OsString::from_encoded_bytes_unchecked(bytes) }
}

fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(os_string_from_bytes(bytes.to_vec()))
}

/// Resolve a symlink. Used for /sbin/init, /etc/localtime and GPU driver links.
#[cfg_attr(windows, allow(dead_code))]
fn read_link(path: &Path) -> Option<Vec<u8>> {
    let target = fs::read_link(path).ok()?;
    Some(target.as_os_str().as_encoded_bytes().to_vec())
}

fn count_subdirs(path: &Path) -> Option<u64> {
    let dir = fs::read_dir(path).ok()?;
    let mut count: u64 = 0;
    for entry in dir {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => break,
        };
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            count += 1;
        }
    }
    Some(count)
}

fn join_bytes(parts: &[Vec<u8>], sep: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(sep);
        }
        out.extend_from_slice(part);
    }
    out
}

fn find_field<'a>(data: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    for line in data.split(|&b| b == b'\n') {
        if !line.starts_with(key) {
            continue;
        }
        if line.len() <= key.len() || line[key.len()] != b'=' {
            continue;
        }
        let mut value = trim(&line[key.len() + 1..]);
        if value.len() >= 2 && value[0] == b'"' && value[value.len() - 1] == b'"' {
            value = &value[1..value.len() - 1];
        }
        return Some(value);
    }
    None
}

fn human_size(bytes: u64) -> String {
    const UNITS: [(&str, u64); 3] = [
        ("GiB", 1u64 << 30),
        ("MiB", 1u64 << 20),
        ("KiB", 1u64 << 10),
    ];
    for (name, size) in UNITS {
        if bytes < size {
            continue;
        }
        let whole = bytes / size;
        let tenths = (bytes % size) * 10 / size;
        if tenths == 0 {
            return format!("{whole} {name}");
        }
        return format!("{whole}.{tenths} {name}");
    }
    format!("{bytes} B")
}

fn percent(used: u64, total: u64) -> u64 {
    if total == 0 {
        return 0;
    }
    used * 100 / total
}

fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = secs % 86_400 / 3_600;
    let mins = secs % 3_600 / 60;
    if days > 0 {
        return format!("{days}d {hours}h {mins}m");
    }
    if hours > 0 {
        return format!("{hours}h {mins}m");
    }
    if mins > 0 {
        return format!("{mins}m");
    }
    "<1m".to_string()
}

fn format_ghz(khz: u64) -> String {
    let hundredths = khz / 10_000;
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

// ── Output ───────────────────────────────────────────────────────────────────

struct Palette {
    /// Escape sequence that starts the accent style, e.g. "\x1b[1;36m".
    accent: Option<Vec<u8>>,
}

impl Palette {
    fn reset(&self) -> &'static [u8] {
        if self.accent.is_some() {
            b"\x1b[0m"
        } else {
            b""
        }
    }
}

fn make_accent(raw: &[u8]) -> Vec<u8> {
    let mut color = trim(raw);
    // Some distros write "0;34"; the leading reset would cancel our bold.
    if color.starts_with(b"0;") {
        color = &color[2..];
    }
    if color.iter().any(|&c| !c.is_ascii_digit() && c != b';') {
        color = b"36";
    }
    if color.is_empty() {
        color = b"36";
    }
    let mut out = b"\x1b[".to_vec();
    if !color.starts_with(b"1;") {
        out.extend_from_slice(b"1;");
    }
    out.extend_from_slice(color);
    out.push(b'm');
    out
}

struct Line {
    key: &'static str,
    value: Vec<u8>,
}

struct Report {
    lines: Vec<Line>,
}

impl Report {
    fn new() -> Self {
        Report { lines: Vec::new() }
    }

    fn add(&mut self, key: &'static str, value: Vec<u8>) {
        if self.lines.len() >= 32 {
            return;
        }
        self.lines.push(Line { key, value });
    }
}

// ── Configuration ────────────────────────────────────────────────────────────
// minfetch runs without a config file. On the first interactive run it offers
// a setup screen and saves the choices; `--setup` reopens it at any time.

struct Field {
    /// Lowercase name used in the config file.
    id: &'static str,
    /// Label used by the report and the setup screen.
    label: &'static str,
}

const ALL_FIELDS: [Field; 26] = [
    Field {
        id: "os",
        label: "OS",
    },
    Field {
        id: "host",
        label: "Host",
    },
    Field {
        id: "board",
        label: "Board",
    },
    Field {
        id: "bios",
        label: "BIOS",
    },
    Field {
        id: "kernel",
        label: "Kernel",
    },
    Field {
        id: "init",
        label: "Init",
    },
    Field {
        id: "uptime",
        label: "Uptime",
    },
    Field {
        id: "load",
        label: "Load",
    },
    Field {
        id: "processes",
        label: "Processes",
    },
    Field {
        id: "packages",
        label: "Packages",
    },
    Field {
        id: "shell",
        label: "Shell",
    },
    Field {
        id: "desktop",
        label: "Desktop",
    },
    Field {
        id: "session",
        label: "Session",
    },
    Field {
        id: "terminal",
        label: "Terminal",
    },
    Field {
        id: "locale",
        label: "Locale",
    },
    Field {
        id: "timezone",
        label: "Timezone",
    },
    Field {
        id: "display",
        label: "Display",
    },
    Field {
        id: "cpu",
        label: "CPU",
    },
    Field {
        id: "cache",
        label: "Cache",
    },
    Field {
        id: "gpu",
        label: "GPU",
    },
    Field {
        id: "memory",
        label: "Memory",
    },
    Field {
        id: "swap",
        label: "Swap",
    },
    Field {
        id: "disk",
        label: "Disk",
    },
    Field {
        id: "network",
        label: "Network",
    },
    Field {
        id: "battery",
        label: "Battery",
    },
    Field {
        id: "temp",
        label: "Temp",
    },
];

#[derive(Clone, Copy)]
struct Config {
    enabled: [bool; ALL_FIELDS.len()],
    logo: bool,
    color: bool,
}

impl Config {
    fn defaults() -> Config {
        Config {
            enabled: [true; ALL_FIELDS.len()],
            logo: true,
            color: true,
        }
    }
}

fn field_index_by_id(id: &[u8]) -> Option<usize> {
    ALL_FIELDS
        .iter()
        .position(|field| eql(field.id.as_bytes(), id))
}

fn field_enabled(config: &Config, label: &str) -> bool {
    for (field, &enabled) in ALL_FIELDS.iter().zip(config.enabled.iter()) {
        if field.label == label {
            return enabled;
        }
    }
    true
}

fn parse_bool(value: &[u8]) -> Option<bool> {
    if eql(value, b"true") || eql(value, b"1") || eql(value, b"yes") || eql(value, b"on") {
        return Some(true);
    }
    if eql(value, b"false") || eql(value, b"0") || eql(value, b"no") || eql(value, b"off") {
        return Some(false);
    }
    None
}

fn config_path() -> Option<PathBuf> {
    if let Some(path) = env_value("MINFETCH_CONFIG") {
        return Some(path_from_bytes(&path));
    }
    if let Some(base) = env_value("XDG_CONFIG_HOME") {
        return Some(path_from_bytes(&base).join("minfetch").join("config"));
    }
    #[cfg(windows)]
    if let Some(base) = env_value("APPDATA") {
        return Some(path_from_bytes(&base).join("minfetch").join("config"));
    }
    let home = env_value("HOME").or_else(|| env_value("USERPROFILE"))?;
    Some(
        path_from_bytes(&home)
            .join(".config")
            .join("minfetch")
            .join("config"),
    )
}

fn load_config(path: &Path) -> Option<Config> {
    let data = read_file(path)?;
    let mut config = Config::defaults();

    for raw_line in data.split(|&b| b == b'\n') {
        let line = trim(raw_line);
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        let equals = match line.iter().position(|&b| b == b'=') {
            Some(index) => index,
            None => continue,
        };
        let key = trim(&line[..equals]);
        let value = trim(&line[equals + 1..]);

        if eql(key, b"logo") {
            if let Some(enabled) = parse_bool(value) {
                config.logo = enabled;
            }
        } else if eql(key, b"color") {
            if let Some(enabled) = parse_bool(value) {
                config.color = enabled;
            }
        } else if eql(key, b"fields") {
            config.enabled.fill(false);
            for id in split_tokens(value, b", \t") {
                if let Some(index) = field_index_by_id(id) {
                    config.enabled[index] = true;
                }
            }
        }
    }
    Some(config)
}

fn save_config(path: &Path, config: &Config) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            let _ = fs::create_dir(dir);
        }
    }

    let mut text = Vec::with_capacity(512);
    text.extend_from_slice(b"# minfetch configuration\n");
    text.extend_from_slice(b"# Reopen this screen with: minfetch --setup\n\n");
    text.extend_from_slice(if config.logo {
        b"logo = true\n"
    } else {
        b"logo = false\n"
    });
    text.extend_from_slice(if config.color {
        b"color = true\n"
    } else {
        b"color = false\n"
    });
    text.extend_from_slice(b"fields = ");
    let mut first = true;
    for (field, &enabled) in ALL_FIELDS.iter().zip(config.enabled.iter()) {
        if !enabled {
            continue;
        }
        if !first {
            text.push(b',');
        }
        text.extend_from_slice(field.id.as_bytes());
        first = false;
    }
    text.push(b'\n');

    let mut file = fs::File::create(path)?;
    file.write_all(&text)
}

// ── Logos ────────────────────────────────────────────────────────────────────
// Full-size, colored distro art lives in logos.rs. Add new distros there.

/// Every selectable logo. `id` is the `/etc/os-release` ID (plus the "tux"
/// fallback), so `--logo <id>` accepts exactly what this table lists.
struct LogoEntry {
    id: &'static str,
    name: &'static str,
    art: Logo,
}

const LOGO_TABLE: &[LogoEntry] = &[
    LogoEntry {
        id: "almalinux",
        name: "AlmaLinux",
        art: logos::almalinux,
    },
    LogoEntry {
        id: "alpine",
        name: "Alpine Linux",
        art: logos::alpine,
    },
    LogoEntry {
        id: "anduinos",
        name: "AnduinOS",
        art: logos::anduinos,
    },
    LogoEntry {
        id: "arch",
        name: "Arch Linux",
        art: logos::arch,
    },
    LogoEntry {
        id: "artix",
        name: "Artix Linux",
        art: logos::artix,
    },
    LogoEntry {
        id: "bazzite",
        name: "Bazzite",
        art: logos::bazzite,
    },
    LogoEntry {
        id: "biglinux",
        name: "BigLinux",
        art: logos::biglinux,
    },
    LogoEntry {
        id: "cachyos",
        name: "CachyOS",
        art: logos::cachyos,
    },
    LogoEntry {
        id: "centos",
        name: "CentOS",
        art: logos::centos,
    },
    LogoEntry {
        id: "chimera",
        name: "Chimera Linux",
        art: logos::chimera,
    },
    LogoEntry {
        id: "debian",
        name: "Debian",
        art: logos::debian,
    },
    LogoEntry {
        id: "devuan",
        name: "Devuan",
        art: logos::devuan,
    },
    LogoEntry {
        id: "endeavouros",
        name: "EndeavourOS",
        art: logos::endeavouros,
    },
    LogoEntry {
        id: "fedora",
        name: "Fedora",
        art: logos::fedora,
    },
    LogoEntry {
        id: "garuda",
        name: "Garuda Linux",
        art: logos::garuda,
    },
    LogoEntry {
        id: "gentoo",
        name: "Gentoo",
        art: logos::gentoo,
    },
    LogoEntry {
        id: "kali",
        name: "Kali Linux",
        art: logos::kali,
    },
    LogoEntry {
        id: "neon",
        name: "KDE neon",
        art: logos::kdeneon,
    },
    LogoEntry {
        id: "linuxmint",
        name: "Linux Mint",
        art: logos::linuxmint,
    },
    LogoEntry {
        id: "lmde",
        name: "LMDE",
        art: logos::lmde,
    },
    LogoEntry {
        id: "macos",
        name: "macOS",
        art: logos::macos,
    },
    LogoEntry {
        id: "manjaro",
        name: "Manjaro",
        art: logos::manjaro,
    },
    LogoEntry {
        id: "mx",
        name: "MX Linux",
        art: logos::mx,
    },
    LogoEntry {
        id: "nixos",
        name: "NixOS",
        art: logos::nixos,
    },
    LogoEntry {
        id: "nobara",
        name: "Nobara Project",
        art: logos::nobara,
    },
    LogoEntry {
        id: "omarchy",
        name: "Omarchy",
        art: logos::omarchy,
    },
    LogoEntry {
        id: "parrot",
        name: "Parrot OS",
        art: logos::parrot,
    },
    LogoEntry {
        id: "pikaos",
        name: "PikaOS",
        art: logos::pikaos,
    },
    LogoEntry {
        id: "pop",
        name: "Pop!_OS",
        art: logos::pop,
    },
    LogoEntry {
        id: "proxmox",
        name: "Proxmox",
        art: logos::proxmox,
    },
    LogoEntry {
        id: "qubes",
        name: "Qubes OS",
        art: logos::qubes,
    },
    LogoEntry {
        id: "raspbian",
        name: "Raspberry Pi OS",
        art: logos::raspbian,
    },
    LogoEntry {
        id: "rhel",
        name: "Red Hat Enterprise Linux",
        art: logos::rhel,
    },
    LogoEntry {
        id: "rocky",
        name: "Rocky Linux",
        art: logos::rocky,
    },
    LogoEntry {
        id: "slackware",
        name: "Slackware",
        art: logos::slackware,
    },
    LogoEntry {
        id: "solus",
        name: "Solus",
        art: logos::solus,
    },
    LogoEntry {
        id: "steamos",
        name: "SteamOS",
        art: logos::steamos,
    },
    LogoEntry {
        id: "tuxedo",
        name: "TUXEDO OS",
        art: logos::tuxedo,
    },
    LogoEntry {
        id: "ubuntu",
        name: "Ubuntu",
        art: logos::ubuntu,
    },
    LogoEntry {
        id: "void",
        name: "Void Linux",
        art: logos::voidlinux,
    },
    LogoEntry {
        id: "windows",
        name: "Windows",
        art: logos::windows,
    },
    LogoEntry {
        id: "zorin",
        name: "Zorin OS",
        art: logos::zorin,
    },
    LogoEntry {
        id: "tux",
        name: "Linux (fallback)",
        art: logos::tux,
    },
];

/// Extra IDs that should resolve to an existing table entry.
const LOGO_ALIASES: [(&str, &str); 6] = [
    ("alma", "almalinux"),
    ("manjaro-arm", "manjaro"),
    ("osx", "macos"),
    ("pika", "pikaos"),
    ("redhat", "rhel"),
    ("win", "windows"),
];

fn find_logo(id: &[u8]) -> Option<&'static LogoEntry> {
    if let Some(entry) = LOGO_TABLE.iter().find(|entry| eql(entry.id.as_bytes(), id)) {
        return Some(entry);
    }
    let (_, canonical) = LOGO_ALIASES
        .iter()
        .find(|(alias, _)| eql(alias.as_bytes(), id))?;
    LOGO_TABLE
        .iter()
        .find(|entry| eql(entry.id.as_bytes(), canonical.as_bytes()))
}

fn select_logo(id: &[u8]) -> Logo {
    match find_logo(id) {
        Some(entry) => entry.art,
        None => logos::tux,
    }
}

/// The table ID that will be used for an os-release ID, for --debug.
fn resolve_logo_id(id: &[u8]) -> &[u8] {
    if find_logo(id).is_some() {
        id
    } else {
        b"tux"
    }
}

/// Length of a logo line in terminal cells, ignoring ANSI escapes.
fn visible_len(line: &[u8]) -> usize {
    let mut i = 0;
    let mut cells = 0;
    while i < line.len() {
        if line[i] == 0x1b && i + 1 < line.len() && line[i + 1] == b'[' {
            i += 2;
            while i < line.len() && !(0x40..=0x7e).contains(&line[i]) {
                i += 1;
            }
            if i < line.len() {
                i += 1;
            }
            continue;
        }
        if (line[i] & 0xc0) != 0x80 {
            cells += 1;
        }
        i += 1;
    }
    cells
}

fn logo_width(logo: Logo) -> usize {
    let mut width = 0;
    for line in logo.lines {
        width = width.max(visible_len(line.as_bytes()));
    }
    width
}

/// Write a logo line, keeping its own colors or stripping them.
fn write_logo_line<W: Write>(w: &mut W, line: &[u8], colors_on: bool) -> io::Result<()> {
    if colors_on {
        return w.write_all(line);
    }
    let mut i = 0;
    while i < line.len() {
        if line[i] == 0x1b && i + 1 < line.len() && line[i + 1] == b'[' {
            i += 2;
            while i < line.len() && !(0x40..=0x7e).contains(&line[i]) {
                i += 1;
            }
            if i < line.len() {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < line.len() && line[i] != 0x1b {
            i += 1;
        }
        w.write_all(&line[start..i])?;
    }
    Ok(())
}

// ── System data types ────────────────────────────────────────────────────────

struct OsInfo {
    id: Vec<u8>,
    pretty: Vec<u8>,
    ansi: Vec<u8>,
}

struct CpuInfo {
    model: Vec<u8>,
    threads: u64,
    physical: u64,
    max_khz: u64,
    min_khz: u64,
    governor: Option<Vec<u8>>,
}

impl CpuInfo {
    fn new() -> CpuInfo {
        CpuInfo {
            model: b"Unknown CPU".to_vec(),
            threads: 0,
            physical: 0,
            max_khz: 0,
            min_khz: 0,
            governor: None,
        }
    }
}

struct MemInfo {
    total: u64,
    available: u64,
    swap_total: u64,
    swap_free: u64,
}

struct DiskUsage {
    used: u64,
    free: u64,
    total: u64,
}

/// "Intel(R) Core(TM) i5-8500 CPU @ 3.00GHz" -> "Intel(R) Core(TM) i5-8500".
/// The advertised base clock is redundant next to the real max clock.
fn clean_cpu_model(model: Vec<u8>) -> Vec<u8> {
    let mut model = model;
    if let Some(at) = find_subslice(&model, b" @ ") {
        model = trim_spaces_end(&model[..at]).to_vec();
    }
    if model.ends_with(b" CPU") {
        let len = model.len() - 4;
        model.truncate(len);
    }
    model
}

/// Format a BIOS version and release date as "version (date)".
#[cfg_attr(not(any(target_os = "linux", windows, test)), allow(dead_code))]
fn format_bios(version: Option<Vec<u8>>, date: Option<Vec<u8>>) -> Option<Vec<u8>> {
    if let Some(version) = version {
        if let Some(date) = date {
            let mut value = version;
            value.extend_from_slice(b" (");
            value.extend_from_slice(&date);
            value.push(b')');
            return Some(value);
        }
        return Some(version);
    }
    date
}

/// "ASUSTeK COMPUTER INC." + "PRIME H310M-R R2.0", without repeating a prefix.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn combine_names(first: Option<&[u8]>, second: Option<&[u8]>) -> Option<Vec<u8>> {
    let name = match second {
        Some(name) => name,
        None => return first.map(|f| f.to_vec()),
    };
    if let Some(prefix) = first {
        if prefix.is_empty() || name.starts_with(prefix) {
            return Some(name.to_vec());
        }
        let mut out = prefix.to_vec();
        out.push(b' ');
        out.extend_from_slice(name);
        return Some(out);
    }
    Some(name.to_vec())
}

fn push_package(parts: &mut Vec<Vec<u8>>, count: u64, manager: &str) {
    if count == 0 || parts.len() >= 6 {
        return;
    }
    parts.push(format!("{count} ({manager})").into_bytes());
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn parse_cache_size(s: &[u8]) -> Option<u64> {
    let mut value = trim(s);
    if value.is_empty() {
        return None;
    }
    let mut multiplier: u64 = 1;
    match value[value.len() - 1] {
        b'K' => {
            multiplier = 1 << 10;
            value = &value[..value.len() - 1];
        }
        b'M' => {
            multiplier = 1 << 20;
            value = &value[..value.len() - 1];
        }
        b'G' => {
            multiplier = 1 << 30;
            value = &value[..value.len() - 1];
        }
        _ => {}
    }
    let count = parse_u64(value)?;
    Some(count * multiplier)
}

fn env_value(key: &str) -> Option<Vec<u8>> {
    let value = env::var_os(key)?;
    let bytes = value.as_encoded_bytes();
    if bytes.is_empty() {
        return None;
    }
    Some(bytes.to_vec())
}

// ── Render ───────────────────────────────────────────────────────────────────

fn render(report: &Report, logo: Logo, palette: &Palette, config: &Config) -> io::Result<()> {
    let stdout = io::stdout();
    let mut w = io::BufWriter::new(stdout.lock());

    let user = sys::user_name().unwrap_or_else(|| b"user".to_vec());
    let hostname = sys::host_name().unwrap_or_else(|| b"localhost".to_vec());
    let mut title = user;
    title.push(b'@');
    title.extend_from_slice(&hostname);

    let visible: Vec<&Line> = report
        .lines
        .iter()
        .filter(|line| field_enabled(config, line.key))
        .collect();

    let mut key_width: usize = 0;
    for line in &visible {
        key_width = key_width.max(line.key.len());
    }

    let logo_width = logo_width(logo);
    let rows = logo.lines.len().max(visible.len() + 2);
    let accent = palette.accent.as_deref().unwrap_or(b"");
    let reset = palette.reset();

    for i in 0..rows {
        // Left column: logo, padded to a common width.
        if !logo.lines.is_empty() {
            if i < logo.lines.len() {
                let line = logo.lines[i].as_bytes();
                write_logo_line(&mut w, line, palette.accent.is_some())?;
                let pad = logo_width - visible_len(line);
                for _ in 0..pad {
                    w.write_all(b" ")?;
                }
            } else {
                for _ in 0..logo_width {
                    w.write_all(b" ")?;
                }
            }
            w.write_all(b"   ")?;
        }

        // Right column: title, separator, then one key/value line.
        if i == 0 {
            w.write_all(accent)?;
            w.write_all(&title)?;
            w.write_all(reset)?;
            w.write_all(b"\n")?;
        } else if i == 1 {
            w.write_all(accent)?;
            for _ in 0..title.len() {
                w.write_all(b"\xe2\x94\x80")?;
            }
            w.write_all(reset)?;
            w.write_all(b"\n")?;
        } else if i - 2 < visible.len() {
            let line = visible[i - 2];
            w.write_all(accent)?;
            w.write_all(line.key.as_bytes())?;
            w.write_all(reset)?;
            let pad = key_width - line.key.len() + 3;
            for _ in 0..pad {
                w.write_all(b" ")?;
            }
            w.write_all(&line.value)?;
            w.write_all(b"\n")?;
        } else {
            w.write_all(reset)?;
            w.write_all(b"\n")?;
        }
    }

    w.flush()
}

// ── CLI ──────────────────────────────────────────────────────────────────────

const HELP: &str = "\
minfetch — a tiny, fast system information tool.

Usage: minfetch [options]

Options:
  -h, --help       Show this help text
  -v, --version    Show the version
      --no-color   Disable colors
      --no-logo    Hide the distro logo
      --logo <id>  Force a logo by ID, or \"none\" to hide it
      --list-logos List the available logo IDs
      --test-logos Print every logo once for inspection
      --debug      Show detected values on stderr
      --setup      Reopen the interactive setup screen

The logo ID is the distro ID from /etc/os-release on Linux,
\"macos\", \"windows\", or \"tux\".
The first interactive run opens a setup screen; choices are saved to
your config file and can be changed with --setup.
minfetch reads system data directly. No daemon, no dependencies.
";

fn print_help() -> io::Result<()> {
    let stdout = io::stdout();
    let mut w = stdout.lock();
    w.write_all(HELP.as_bytes())?;
    w.flush()
}

fn print_version() -> io::Result<()> {
    let stdout = io::stdout();
    let mut w = stdout.lock();
    w.write_all(format!("minfetch {VERSION}\n").as_bytes())?;
    w.flush()
}

fn print_message(message: &[u8]) -> io::Result<()> {
    let stdout = io::stdout();
    let mut w = stdout.lock();
    w.write_all(message)?;
    w.flush()
}

fn print_error(message: &str, arg: Option<&[u8]>) {
    let stderr = io::stderr();
    let mut w = stderr.lock();
    match arg {
        Some(arg) => {
            let mut line = b"minfetch: ".to_vec();
            line.extend_from_slice(message.as_bytes());
            line.extend_from_slice(b": ");
            line.extend_from_slice(arg);
            line.push(b'\n');
            let _ = w.write_all(&line);
        }
        None => {
            let _ = w.write_all(format!("minfetch: {message}\n").as_bytes());
        }
    }
    let _ = w.write_all(b"Try 'minfetch --help' for more information.\n");
    let _ = w.flush();
}

// ── Setup TUI ────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum SetupKey {
    Up,
    Down,
    Left,
    Right,
    Toggle,
    Save,
    Cancel,
    All,
    None,
    Other,
}

fn read_setup_key() -> Option<SetupKey> {
    let mut byte = [0u8; 1];
    let n = sys::read_stdin(&mut byte)?;
    if n == 0 {
        return None; // VTIME expired
    }

    Some(match byte[0] {
        b'k' | b'K' => SetupKey::Up,
        b'j' | b'J' => SetupKey::Down,
        b'h' | b'H' => SetupKey::Left,
        b'l' | b'L' => SetupKey::Right,
        b' ' => SetupKey::Toggle,
        b'\r' | b'\n' => SetupKey::Save,
        b'q' | b'Q' | 3 => SetupKey::Cancel, // 3 = Ctrl-C, handled here because ISIG is off
        b'a' | b'A' => SetupKey::All,
        b'n' | b'N' => SetupKey::None,
        0x1b => read_setup_escape(),
        _ => SetupKey::Other,
    })
}

fn read_setup_escape() -> SetupKey {
    let mut seq = [0u8; 2];
    let n1 = match sys::read_stdin(&mut seq[..1]) {
        Some(n1) => n1,
        None => return SetupKey::Cancel,
    };
    if n1 == 0 || seq[0] != b'[' {
        return SetupKey::Cancel;
    }
    let n2 = match sys::read_stdin(&mut seq[1..]) {
        Some(n2) => n2,
        None => return SetupKey::Cancel,
    };
    if n2 == 0 {
        return SetupKey::Cancel;
    }
    match seq[1] {
        b'A' => SetupKey::Up,
        b'B' => SetupKey::Down,
        b'C' => SetupKey::Right,
        b'D' => SetupKey::Left,
        _ => SetupKey::Other,
    }
}

/// Rows used by the two field columns; the last row holds Logo and Colors.
const SETUP_ROWS: usize = ALL_FIELDS.len().div_ceil(2);

struct SetupCell {
    row: usize,
    col: usize,
}

fn setup_cell(cursor: usize) -> SetupCell {
    if cursor < ALL_FIELDS.len() {
        return SetupCell {
            row: cursor % SETUP_ROWS,
            col: cursor / SETUP_ROWS,
        };
    }
    SetupCell {
        row: SETUP_ROWS,
        col: cursor - ALL_FIELDS.len(),
    }
}

fn setup_cursor(row: usize, col: usize) -> usize {
    if row == SETUP_ROWS {
        return ALL_FIELDS.len() + col.min(1);
    }
    col * SETUP_ROWS + row
}

fn draw_setup_cell<W: Write>(
    w: &mut W,
    selected: bool,
    checked: bool,
    label: &str,
) -> io::Result<()> {
    if selected {
        w.write_all(b"\x1b[7m")?;
    }
    let mark = if checked { 'x' } else { ' ' };
    write!(w, "  [{mark}] {label:<10}")?;
    if selected {
        w.write_all(b"\x1b[0m")?;
    }
    Ok(())
}

fn draw_setup<W: Write>(
    w: &mut W,
    config: &Config,
    cursor: usize,
    path: &Path,
    first_run: bool,
) -> io::Result<()> {
    w.write_all(b"\x1b[2J\x1b[H")?;
    if config.color {
        w.write_all(b"\x1b[1;36m")?;
    }
    w.write_all(b"minfetch setup")?;
    if config.color {
        w.write_all(b"\x1b[0m")?;
    }
    w.write_all(b"\n")?;
    if first_run {
        w.write_all(b"First run: choose what minfetch shows.\n")?;
    }
    w.write_all(
        "\u{2190}\u{2191}\u{2193}\u{2192} or hjkl move \u{00b7} space toggle \
         \u{00b7} a all \u{00b7} n none \u{00b7} enter save \u{00b7} q cancel\n\n"
            .as_bytes(),
    )?;

    let active = setup_cell(cursor);
    for row in 0..=SETUP_ROWS {
        if row == SETUP_ROWS {
            w.write_all(b"\n")?;
        }

        let left = setup_cursor(row, 0);
        draw_setup_cell(
            w,
            active.row == row && active.col == 0,
            setup_checked(config, left),
            setup_label(left),
        )?;
        w.write_all(b"   ")?;
        let right = setup_cursor(row, 1);
        draw_setup_cell(
            w,
            active.row == row && active.col == 1,
            setup_checked(config, right),
            setup_label(right),
        )?;
        w.write_all(b"\n")?;
    }

    w.write_all(b"\nConfig: ")?;
    w.write_all(path.as_os_str().as_encoded_bytes())?;
    w.write_all(b"\n")
}

fn setup_label(cursor: usize) -> &'static str {
    if cursor < ALL_FIELDS.len() {
        return ALL_FIELDS[cursor].label;
    }
    if cursor == ALL_FIELDS.len() {
        "Logo"
    } else {
        "Colors"
    }
}

fn setup_checked(config: &Config, cursor: usize) -> bool {
    if cursor < ALL_FIELDS.len() {
        return config.enabled[cursor];
    }
    if cursor == ALL_FIELDS.len() {
        config.logo
    } else {
        config.color
    }
}

fn toggle_setup(config: &mut Config, cursor: usize) {
    if cursor < ALL_FIELDS.len() {
        config.enabled[cursor] = !config.enabled[cursor];
    } else if cursor == ALL_FIELDS.len() {
        config.logo = !config.logo;
    } else {
        config.color = !config.color;
    }
}

/// Interactive setup. Returns the chosen config when the user saves, or None
/// when they cancel. The file is written only on save.
fn run_setup(path: &Path, initial: Config, first_run: bool) -> Option<Config> {
    let raw_mode = match sys::setup_raw_enter() {
        Some(mode) => mode,
        None => return None,
    };

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    let mut config = initial;
    let mut cursor: usize = 0;
    let mut saved = false;
    let mut failed = false;

    if out.write_all(b"\x1b[?1049h\x1b[?25l").is_err() {
        failed = true;
    }

    while !failed {
        if draw_setup(&mut out, &config, cursor, path, first_run).is_err() {
            failed = true;
            break;
        }
        if out.flush().is_err() {
            failed = true;
            break;
        }

        let key = match read_setup_key() {
            Some(key) => key,
            None => continue,
        };
        let cell = setup_cell(cursor);
        match key {
            SetupKey::Up => {
                cursor = setup_cursor(
                    if cell.row == 0 {
                        SETUP_ROWS
                    } else {
                        cell.row - 1
                    },
                    cell.col,
                )
            }
            SetupKey::Down => {
                cursor = setup_cursor(
                    if cell.row == SETUP_ROWS {
                        0
                    } else {
                        cell.row + 1
                    },
                    cell.col,
                )
            }
            SetupKey::Left | SetupKey::Right => cursor = setup_cursor(cell.row, 1 - cell.col),
            SetupKey::Toggle => toggle_setup(&mut config, cursor),
            SetupKey::All => config.enabled.fill(true),
            SetupKey::None => config.enabled.fill(false),
            SetupKey::Save => {
                saved = true;
                break;
            }
            SetupKey::Cancel => break,
            SetupKey::Other => {}
        }
    }

    let mut result: Option<Config> = None;
    if !failed && saved {
        match save_config(path, &config) {
            Ok(()) => result = Some(config),
            Err(err) => {
                let name = sys::io_error_name(&err);
                print_error("could not save configuration", Some(name.as_bytes()));
            }
        }
    }

    let _ = out.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l");
    let _ = out.flush();
    sys::setup_raw_leave(&raw_mode);

    result
}

// ── Debug tools ──────────────────────────────────────────────────────────────

/// `--list-logos`: every ID accepted by `--logo`.
fn print_logo_list() -> io::Result<()> {
    let stdout = io::stdout();
    let mut w = io::BufWriter::new(stdout.lock());
    w.write_all(b"Supported logos (pass an ID to --logo):\n")?;
    for entry in LOGO_TABLE {
        writeln!(w, "  {:<12} {}", entry.id, entry.name)?;
    }
    w.flush()
}

/// `--test-logos`: print every logo art once, in order, for eyeballing.
fn print_all_logos(palette: &Palette) -> io::Result<()> {
    let stdout = io::stdout();
    let mut w = io::BufWriter::new(stdout.lock());
    let accent = palette.accent.as_deref().unwrap_or(b"");
    let reset = palette.reset();
    let colors_on = palette.accent.is_some();

    for entry in LOGO_TABLE {
        w.write_all(accent)?;
        write!(w, "{} ({})", entry.name, entry.id)?;
        w.write_all(reset)?;
        w.write_all(b"\n")?;
        for line in entry.art.lines {
            write_logo_line(&mut w, line.as_bytes(), colors_on)?;
            w.write_all(b"\n")?;
        }
        w.write_all(reset)?;
        w.write_all(b"\n")?;
    }
    w.flush()
}

/// `--debug`: explain what was detected, on stderr, without touching the report.
fn print_debug(
    os: &OsInfo,
    logo_id: &[u8],
    tty: bool,
    no_color_flag: bool,
    no_color_env: bool,
    color_on: bool,
) {
    let stderr = io::stderr();
    let mut w = stderr.lock();
    let mut out = b"minfetch debug\n".to_vec();
    out.extend_from_slice(b"  os-release ID : \"");
    out.extend_from_slice(&os.id);
    out.extend_from_slice(b"\"\n  PRETTY_NAME   : \"");
    out.extend_from_slice(&os.pretty);
    out.extend_from_slice(b"\"\n  ANSI_COLOR    : \"");
    out.extend_from_slice(&os.ansi);
    out.extend_from_slice(b"\"\n  logo          : ");
    out.extend_from_slice(logo_id);
    out.extend_from_slice(
        format!(
            "\n  stdout is tty : {tty}\n  --no-color    : {no_color_flag}\n  NO_COLOR set  : {no_color_env}\n  colors on     : {color_on}\n"
        )
        .as_bytes(),
    );
    let _ = w.write_all(&out);
    let _ = w.flush();
}

// ── Main ─────────────────────────────────────────────────────────────────────

fn run() -> Result<u8, ()> {
    let mut no_color = false;
    let mut no_logo = false;
    let mut list_logos = false;
    let mut test_logos = false;
    let mut debug = false;
    let mut setup = false;
    let mut logo_override: Option<Vec<u8>> = None;

    let mut args = env::args_os().skip(1);
    while let Some(arg_os) = args.next() {
        let arg = arg_os.as_encoded_bytes();
        if eql(arg, b"-h") || eql(arg, b"--help") {
            print_help().map_err(|_| ())?;
            return Ok(0);
        } else if eql(arg, b"-v") || eql(arg, b"--version") {
            print_version().map_err(|_| ())?;
            return Ok(0);
        } else if eql(arg, b"--no-color") {
            no_color = true;
        } else if eql(arg, b"--no-logo") {
            no_logo = true;
        } else if eql(arg, b"--list-logos") {
            list_logos = true;
        } else if eql(arg, b"--test-logos") {
            test_logos = true;
        } else if eql(arg, b"--debug") {
            debug = true;
        } else if eql(arg, b"--setup") {
            setup = true;
        } else if eql(arg, b"--logo") {
            match args.next() {
                Some(value) => logo_override = Some(value.as_encoded_bytes().to_vec()),
                None => {
                    print_error("missing value for --logo", None);
                    return Ok(1);
                }
            }
        } else if arg.starts_with(b"--logo=") {
            logo_override = Some(arg[b"--logo=".len()..].to_vec());
        } else {
            print_error("unknown argument", Some(arg));
            return Ok(1);
        }
    }

    if list_logos {
        print_logo_list().map_err(|_| ())?;
        return Ok(0);
    }

    if let Some(over) = &logo_override {
        if eql(over, b"none") {
            no_logo = true;
        } else if find_logo(over).is_none() {
            print_error("unknown logo (try --list-logos)", Some(over));
            return Ok(1);
        }
    }

    let is_tty = io::stdout().is_terminal();
    let stdin_tty = io::stdin().is_terminal();
    let config_file = config_path();
    let mut config = Config::defaults();
    let mut config_exists = false;
    if let Some(path) = &config_file {
        if let Some(loaded) = load_config(path) {
            config = loaded;
            config_exists = true;
        }
    }

    if setup {
        if config_file.is_none() || !is_tty || !stdin_tty {
            print_error("setup needs an interactive terminal", None);
            return Ok(1);
        }
        let path = config_file.as_ref().unwrap();
        if run_setup(path, config, !config_exists).is_some() {
            let mut message = b"Saved configuration to ".to_vec();
            message.extend_from_slice(path.as_os_str().as_encoded_bytes());
            message.push(b'\n');
            print_message(&message).map_err(|_| ())?;
        } else {
            print_message(b"Setup cancelled; nothing saved.\n").map_err(|_| ())?;
        }
        return Ok(0);
    }

    // Ask on the first interactive run; utility and debug commands never block.
    if !config_exists
        && is_tty
        && stdin_tty
        && !debug
        && !test_logos
        && env_value("MINFETCH_NO_SETUP").is_none()
    {
        if let Some(path) = &config_file {
            if let Some(saved) = run_setup(path, config, true) {
                config = saved;
            }
        }
    }

    let os = sys::read_os_info();
    let no_color_env = env_value("NO_COLOR").is_some();
    let color_on = is_tty && !no_color && !no_color_env && config.color;
    let palette = Palette {
        accent: if color_on {
            Some(make_accent(&os.ansi))
        } else {
            None
        },
    };
    let logo_id: Cow<[u8]> = match &logo_override {
        Some(over) => Cow::Borrowed(over.as_slice()),
        None if sys::is_raspberry_pi_os(&os.id) => Cow::Borrowed(b"raspbian"),
        None => Cow::Borrowed(resolve_logo_id(&os.id)),
    };

    if debug {
        print_debug(
            &os,
            if no_logo {
                &b"none"[..]
            } else {
                logo_id.as_ref()
            },
            is_tty,
            no_color,
            no_color_env,
            color_on,
        );
    }

    if test_logos {
        print_all_logos(&palette).map_err(|_| ())?;
        return Ok(0);
    }

    let mut report = Report::new();

    report.add("OS", os.pretty.clone());

    if field_enabled(&config, "Host") {
        if let Some(host) = sys::read_host() {
            report.add("Host", host);
        }
    }

    if field_enabled(&config, "Board") {
        if let Some(board) = sys::read_board() {
            report.add("Board", board);
        }
    }

    if field_enabled(&config, "BIOS") {
        if let Some(bios) = sys::read_bios() {
            report.add("BIOS", bios);
        }
    }

    if field_enabled(&config, "Kernel") {
        if let Some(kernel) = sys::read_kernel() {
            report.add("Kernel", kernel);
        }
    }

    if field_enabled(&config, "Init") {
        if let Some(init_name) = sys::read_init() {
            report.add("Init", init_name);
        }
    }

    if field_enabled(&config, "Uptime") {
        if let Some(secs) = sys::read_uptime() {
            report.add("Uptime", format_uptime(secs).into_bytes());
        }
    }

    if field_enabled(&config, "Load") {
        if let Some(load) = sys::read_load() {
            report.add("Load", load);
        }
    }

    if field_enabled(&config, "Processes") {
        if let Some(procs) = sys::count_processes() {
            report.add("Processes", procs.to_string().into_bytes());
        }
    }

    if field_enabled(&config, "Packages") {
        if let Some(pkgs) = sys::read_packages() {
            report.add("Packages", pkgs);
        }
    }

    if field_enabled(&config, "Shell") {
        if let Some(shell) = sys::read_shell() {
            report.add("Shell", shell);
        }
    }

    if field_enabled(&config, "Desktop") {
        if let Some(desktop) = sys::read_desktop() {
            report.add("Desktop", desktop);
        }
    }

    if field_enabled(&config, "Session") {
        if let Some(session) = sys::read_session() {
            report.add("Session", session);
        }
    }

    if field_enabled(&config, "Terminal") {
        if let Some(term) = sys::detect_terminal().or_else(|| env_value("TERM")) {
            report.add("Terminal", term);
        }
    }

    if field_enabled(&config, "Locale") {
        if let Some(locale) = sys::read_locale() {
            report.add("Locale", locale);
        }
    }

    if field_enabled(&config, "Timezone") {
        if let Some(timezone) = sys::read_timezone() {
            report.add("Timezone", timezone);
        }
    }

    if field_enabled(&config, "Display") {
        if let Some(display) = sys::read_display() {
            report.add("Display", display);
        }
    }

    if field_enabled(&config, "CPU") {
        let cpu = sys::read_cpu_info();
        let cores = if cpu.physical > 0 {
            format!("{}C/{}T", cpu.physical, cpu.threads)
        } else {
            format!("{}T", cpu.threads)
        };

        let mut freq = String::new();
        if cpu.max_khz > 0 {
            let max_ghz = format_ghz(cpu.max_khz);
            if cpu.min_khz > 0 && cpu.min_khz < cpu.max_khz {
                let min_ghz = format_ghz(cpu.min_khz);
                freq = format!(" @ {min_ghz}-{max_ghz} GHz");
            } else {
                freq = format!(" @ {max_ghz} GHz");
            }
        }

        let mut value = cpu.model;
        value.extend_from_slice(b" (");
        value.extend_from_slice(cores.as_bytes());
        value.push(b')');
        value.extend_from_slice(freq.as_bytes());
        if let Some(governor) = cpu.governor {
            value.extend_from_slice(b" [");
            value.extend_from_slice(&governor);
            value.push(b']');
        }
        report.add("CPU", value);
    }

    if field_enabled(&config, "Cache") {
        if let Some(caches) = sys::read_caches() {
            report.add("Cache", caches);
        }
    }

    if field_enabled(&config, "GPU") {
        if let Some(gpu) = sys::read_gpu_names() {
            report.add("GPU", gpu);
        }
    }

    if field_enabled(&config, "Memory") || field_enabled(&config, "Swap") {
        if let Some(mem) = sys::read_mem_info() {
            let used = mem.total - mem.available;
            let value = format!(
                "{} / {} ({}%)",
                human_size(used),
                human_size(mem.total),
                percent(used, mem.total),
            )
            .into_bytes();
            if field_enabled(&config, "Memory") {
                report.add("Memory", value);
            }

            if field_enabled(&config, "Swap") && mem.swap_total > 0 {
                let swap_used = mem.swap_total - mem.swap_free;
                let swap_value =
                    format!("{} / {}", human_size(swap_used), human_size(mem.swap_total),)
                        .into_bytes();
                report.add("Swap", swap_value);
            }
        }
    }

    if field_enabled(&config, "Disk") {
        let root = sys::disk_root();
        if let Some(disk) = sys::read_disk_usage(&root) {
            let mut value = format!(
                "{} / {} ({}%)",
                human_size(disk.used),
                human_size(disk.total),
                percent(disk.used, disk.used + disk.free),
            )
            .into_bytes();
            if let Some(fs_type) = sys::read_fs_type(&root) {
                value.extend_from_slice(b" - ");
                value.extend_from_slice(&fs_type);
            }
            report.add("Disk", value);
        }
    }

    if field_enabled(&config, "Network") {
        if let Some(network) = sys::read_network() {
            report.add("Network", network);
        }
    }

    if field_enabled(&config, "Battery") {
        if let Some(battery) = sys::read_battery() {
            report.add("Battery", battery);
        }
    }

    if field_enabled(&config, "Temp") {
        if let Some(temperature) = sys::read_temperature() {
            report.add("Temp", temperature);
        }
    }

    let show_logo = !no_logo && (config.logo || logo_override.is_some());
    let logo = if show_logo {
        select_logo(&logo_id)
    } else {
        Logo { lines: &[] }
    };
    render(&report, logo, &palette, &config).map_err(|_| ())?;
    Ok(0)
}

fn main() {
    sys::init();
    let code = run().unwrap_or(1);
    std::process::exit(code as i32);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_size_units() {
        assert_eq!(human_size(1 << 30), "1 GiB");
        assert_eq!(human_size((1 << 30) + (1 << 29)), "1.5 GiB");
        assert_eq!(human_size(512 << 20), "512 MiB");
    }

    #[test]
    fn format_uptime_units() {
        assert_eq!(format_uptime(86_400 + 2 * 3_600 + 3 * 60), "1d 2h 3m");
        assert_eq!(format_uptime(300), "5m");
    }

    #[test]
    fn logo_table_is_well_formed() {
        for (i, entry) in LOGO_TABLE.iter().enumerate() {
            assert!(!entry.id.is_empty());
            assert!(!entry.name.is_empty());
            assert!(!entry.art.lines.is_empty());
            for other in &LOGO_TABLE[i + 1..] {
                assert!(entry.id != other.id);
            }
        }
    }

    #[test]
    fn logo_lookup_and_fallback() {
        assert!(find_logo(b"cachyos").is_some());
        assert!(find_logo(b"void").is_some());
        assert!(find_logo(b"nope").is_none());

        assert_eq!(resolve_logo_id(b"arch"), &b"arch"[..]);
        assert_eq!(resolve_logo_id(b"plan9"), &b"tux"[..]);

        assert_eq!(select_logo(b"arch").lines.len(), logos::arch.lines.len());
        assert_eq!(select_logo(b"plan9").lines.len(), logos::tux.lines.len());
    }

    #[test]
    fn every_distro_id_has_a_logo() {
        let ids = [
            "almalinux",
            "alpine",
            "anduinos",
            "arch",
            "artix",
            "bazzite",
            "biglinux",
            "cachyos",
            "centos",
            "chimera",
            "debian",
            "devuan",
            "endeavouros",
            "fedora",
            "garuda",
            "gentoo",
            "kali",
            "neon",
            "linuxmint",
            "lmde",
            "macos",
            "manjaro",
            "mx",
            "nixos",
            "nobara",
            "omarchy",
            "parrot",
            "pikaos",
            "pop",
            "proxmox",
            "qubes",
            "raspbian",
            "rhel",
            "rocky",
            "slackware",
            "solus",
            "steamos",
            "tuxedo",
            "ubuntu",
            "void",
            "windows",
            "zorin",
        ];
        for id in ids {
            assert!(find_logo(id.as_bytes()).is_some(), "missing logo for {id}");
        }
        assert_eq!(LOGO_TABLE.len(), ids.len() + 1); // + tux
    }

    #[test]
    fn logo_aliases_resolve() {
        assert_eq!(find_logo(b"manjaro-arm").unwrap().id, "manjaro");
        assert_eq!(find_logo(b"alma").unwrap().id, "almalinux");
        assert_eq!(find_logo(b"pika").unwrap().id, "pikaos");
        assert_eq!(find_logo(b"redhat").unwrap().id, "rhel");
        assert_eq!(resolve_logo_id(b"manjaro-arm"), &b"manjaro-arm"[..]);
        assert_eq!(find_logo(b"osx").unwrap().id, "macos");
        assert_eq!(find_logo(b"win").unwrap().id, "windows");
    }

    #[test]
    fn cpu_model_is_cleaned() {
        assert_eq!(
            clean_cpu_model(b"Intel(R) Core(TM) i5-8500 CPU @ 3.00GHz".to_vec()),
            b"Intel(R) Core(TM) i5-8500".to_vec()
        );
        assert_eq!(clean_cpu_model(b"Apple M2".to_vec()), b"Apple M2".to_vec());
        assert_eq!(
            clean_cpu_model(b"AMD Ryzen 7 5800X 8-Core Processor".to_vec()),
            b"AMD Ryzen 7 5800X 8-Core Processor".to_vec()
        );
    }

    #[test]
    fn visible_len_ignores_ansi_escapes() {
        assert_eq!(visible_len(b"\x1b[38;5;6mabc"), 3);
        assert_eq!(visible_len(b"a\x1b[1;31mb\x1b[0mc"), 3);
        assert_eq!(visible_len(b"\x1b[0m"), 0);
        assert_eq!(visible_len("─".as_bytes()), 1);
    }

    #[test]
    fn parse_cache_size_units() {
        assert_eq!(parse_cache_size(b"32K"), Some(32 * 1024));
        assert_eq!(parse_cache_size(b"9M"), Some(9 * 1024 * 1024));
        assert_eq!(parse_cache_size(b"1024"), Some(1024));
        assert!(parse_cache_size(b"").is_none());
    }

    #[test]
    fn format_ghz_precision() {
        assert_eq!(format_ghz(4_100_000), "4.10");
        assert_eq!(format_ghz(800_000), "0.80");
    }

    #[test]
    fn combine_names_prefixes() {
        let combined =
            combine_names(Some(b"ASUSTeK COMPUTER INC."), Some(b"PRIME H310M-R R2.0")).unwrap();
        assert_eq!(
            combined.as_slice(),
            &b"ASUSTeK COMPUTER INC. PRIME H310M-R R2.0"[..]
        );

        let already = combine_names(Some(b"ASUSTeK"), Some(b"ASUSTeK PRIME")).unwrap();
        assert_eq!(already.as_slice(), &b"ASUSTeK PRIME"[..]);
    }

    #[test]
    fn field_registry() {
        for (i, field) in ALL_FIELDS.iter().enumerate() {
            assert!(!field.id.is_empty());
            assert!(!field.label.is_empty());
            for other in &ALL_FIELDS[i + 1..] {
                assert!(field.id != other.id);
                assert!(field.label != other.label);
            }
        }

        let mut config = Config::defaults();
        assert!(config.enabled.iter().all(|&enabled| enabled));
        assert!(field_enabled(&config, "CPU"));

        config.enabled[field_index_by_id(b"cpu").unwrap()] = false;
        assert!(!field_enabled(&config, "CPU"));
        assert!(field_enabled(&config, "OS"));
    }

    #[test]
    fn setup_grid_round_trips_every_cursor() {
        let mut seen = [false; ALL_FIELDS.len() + 2];
        for cursor in 0..ALL_FIELDS.len() + 2 {
            let cell = setup_cell(cursor);
            assert!(cell.row <= SETUP_ROWS);
            assert!(cell.col <= 1);
            assert_eq!(cursor, setup_cursor(cell.row, cell.col));

            let slot = cell.row * 2 + cell.col;
            assert!(!seen[slot]);
            seen[slot] = true;
        }
        assert!(seen.iter().all(|&occupied| occupied));
    }

    #[test]
    fn parse_bool_values() {
        assert_eq!(parse_bool(b"true"), Some(true));
        assert_eq!(parse_bool(b"1"), Some(true));
        assert_eq!(parse_bool(b"off"), Some(false));
        assert!(parse_bool(b"maybe").is_none());
    }
}
