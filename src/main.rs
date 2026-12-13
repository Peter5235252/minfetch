//! minfetch — a tiny, fast system information tool.
//!
//! Philosophy: read /proc and /sys directly, print, exit.
//! No config files, no daemon, no dependencies, no shelling out.

use std::borrow::Cow;
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

mod logos;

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

fn parse_hex_u16(s: &[u8]) -> Option<u16> {
    u16::from_str_radix(std::str::from_utf8(s).ok()?, 16).ok()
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

fn path_with_name(base: &str, name: &[u8]) -> PathBuf {
    Path::new(base).join(std::ffi::OsString::from_vec(name.to_vec()))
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

/// Resolve a symlink. Used for /sbin/init, /etc/localtime and GPU driver links.
fn read_link(path: &Path) -> Option<Vec<u8>> {
    let target = fs::read_link(path).ok()?;
    Some(target.as_os_str().as_bytes().to_vec())
}

fn is_dir(path: &str) -> bool {
    Path::new(path).is_dir()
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

fn count_files_ending(path: &Path, suffix: &[u8]) -> Option<u64> {
    let dir = fs::read_dir(path).ok()?;
    let mut count: u64 = 0;
    for entry in dir {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => break,
        };
        let name = entry.file_name();
        if entry.file_type().map(|t| t.is_file()).unwrap_or(false)
            && name.as_bytes().ends_with(suffix)
        {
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
        return Some(PathBuf::from(std::ffi::OsString::from_vec(path)));
    }
    if let Some(base) = env_value("XDG_CONFIG_HOME") {
        let mut path = base;
        path.extend_from_slice(b"/minfetch/config");
        return Some(PathBuf::from(std::ffi::OsString::from_vec(path)));
    }
    if let Some(home) = env_value("HOME") {
        let mut path = home;
        path.extend_from_slice(b"/.config/minfetch/config");
        return Some(PathBuf::from(std::ffi::OsString::from_vec(path)));
    }
    None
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
const LOGO_ALIASES: [(&str, &str); 4] = [
    ("alma", "almalinux"),
    ("manjaro-arm", "manjaro"),
    ("pika", "pikaos"),
    ("redhat", "rhel"),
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

/// Raspberry Pi OS reports `ID=debian`, but ships /etc/rpi-issue.
fn is_raspberry_pi_os(id: &[u8]) -> bool {
    eql(id, b"debian") && Path::new("/etc/rpi-issue").exists()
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

// ── System data ──────────────────────────────────────────────────────────────

struct OsInfo {
    id: Vec<u8>,
    pretty: Vec<u8>,
    ansi: Vec<u8>,
}

fn read_os_info() -> OsInfo {
    let data = read_file(Path::new("/etc/os-release"))
        .or_else(|| read_file(Path::new("/usr/lib/os-release")));
    let data = match data {
        Some(data) => data,
        None => {
            return OsInfo {
                id: Vec::new(),
                pretty: b"Linux".to_vec(),
                ansi: b"36".to_vec(),
            }
        }
    };
    OsInfo {
        id: find_field(&data, b"ID")
            .map(|v| v.to_vec())
            .unwrap_or_default(),
        pretty: find_field(&data, b"PRETTY_NAME")
            .map(|v| v.to_vec())
            .unwrap_or_else(|| b"Linux".to_vec()),
        ansi: find_field(&data, b"ANSI_COLOR")
            .map(|v| v.to_vec())
            .unwrap_or_else(|| b"36".to_vec()),
    }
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

fn cpu_field<'a>(line: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    if !line.starts_with(key) {
        return None;
    }
    let colon = line.iter().position(|&b| b == b':')?;
    Some(trim(&line[colon + 1..]))
}

fn read_cpu_info() -> CpuInfo {
    let mut info = CpuInfo::new();
    let data = match read_file(Path::new("/proc/cpuinfo")) {
        Some(data) => data,
        None => return info,
    };

    let mut sockets: Vec<u32> = Vec::with_capacity(16);
    let mut cores_per_socket: u64 = 0;

    for line in data.split(|&b| b == b'\n') {
        if line.starts_with(b"processor") {
            info.threads += 1;
        }
        if let Some(model) = cpu_field(line, b"model name") {
            info.model = model.to_vec();
        }
        if let Some(cores) = cpu_field(line, b"cpu cores") {
            if let Some(value) = parse_u64(cores) {
                cores_per_socket = value;
            }
        }
        if let Some(id) = cpu_field(line, b"physical id") {
            let socket = match parse_u64(id).and_then(|value| u32::try_from(value).ok()) {
                Some(socket) => socket,
                None => continue,
            };
            if !sockets.contains(&socket) && sockets.len() < 16 {
                sockets.push(socket);
            }
        }
    }

    let sockets_n: u64 = if sockets.is_empty() {
        1
    } else {
        sockets.len() as u64
    };
    if cores_per_socket > 0 {
        info.physical = (cores_per_socket * sockets_n).min(info.threads);
    } else {
        info.physical = info.threads;
    }

    if let Some(freq) = read_line(Path::new(
        "/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq",
    )) {
        info.max_khz = parse_u64(trim(&freq)).unwrap_or(0);
    }
    if let Some(freq) = read_line(Path::new(
        "/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_min_freq",
    )) {
        info.min_khz = parse_u64(trim(&freq)).unwrap_or(0);
    }
    info.governor = read_line(Path::new(
        "/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor",
    ));

    // "Intel(R) Core(TM) i5-8500 CPU @ 3.00GHz" -> "Intel(R) Core(TM) i5-8500"
    // The advertised base clock is redundant next to the real max clock.
    if let Some(at) = find_subslice(&info.model, b" @ ") {
        info.model = trim_spaces_end(&info.model[..at]).to_vec();
    }
    if info.model.ends_with(b" CPU") {
        let len = info.model.len() - 4;
        info.model.truncate(len);
    }
    info
}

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

/// Cache sizes of CPU 0, e.g. "L1d 32 KiB · L1i 32 KiB · L2 256 KiB · L3 9 MiB".
fn read_caches() -> Option<Vec<u8>> {
    let mut parts: Vec<Vec<u8>> = Vec::new();

    let mut index: usize = 0;
    while index < 12 && parts.len() < 8 {
        let base = format!("/sys/devices/system/cpu/cpu0/cache/index{index}");
        index += 1;
        let level = match read_line_fmt(PathBuf::from(&base).join("level")) {
            Some(level) => level,
            None => continue,
        };
        let kind = match read_line_fmt(PathBuf::from(&base).join("type")) {
            Some(kind) => kind,
            None => continue,
        };
        let size = match read_line_fmt(PathBuf::from(&base).join("size")) {
            Some(size) => size,
            None => continue,
        };
        let bytes = match parse_cache_size(&size) {
            Some(bytes) => bytes,
            None => continue,
        };
        let suffix: &[u8] = if eql(&kind, b"Instruction") {
            b"i"
        } else if eql(&kind, b"Data") {
            b"d"
        } else {
            b""
        };
        let mut part = b"L".to_vec();
        part.extend_from_slice(&level);
        part.extend_from_slice(suffix);
        part.push(b' ');
        part.extend_from_slice(human_size(bytes).as_bytes());
        parts.push(part);
    }
    if parts.is_empty() {
        return None;
    }
    Some(join_bytes(&parts, b" \xc2\xb7 "))
}

struct MemInfo {
    total: u64,
    available: u64,
    swap_total: u64,
    swap_free: u64,
}

fn mem_value(data: &[u8], key: &[u8]) -> Option<u64> {
    for line in data.split(|&b| b == b'\n') {
        if !line.starts_with(key) {
            continue;
        }
        if line.len() <= key.len() || line[key.len()] != b':' {
            continue;
        }
        let rest = trim(&line[key.len() + 1..]);
        let end = rest.iter().position(|&b| b == b' ').unwrap_or(rest.len());
        return parse_u64(&rest[..end]);
    }
    None
}

fn read_mem_info() -> Option<MemInfo> {
    let data = read_file(Path::new("/proc/meminfo"))?;
    let total = mem_value(&data, b"MemTotal")? * 1024;
    let mut info = MemInfo {
        total,
        available: mem_value(&data, b"MemAvailable").unwrap_or(0) * 1024,
        swap_total: mem_value(&data, b"SwapTotal").unwrap_or(0) * 1024,
        swap_free: mem_value(&data, b"SwapFree").unwrap_or(0) * 1024,
    };
    if info.available > info.total {
        info.available = info.total;
    }
    Some(info)
}

struct PciNames<'a> {
    vendor: Option<&'a [u8]>,
    device: Option<&'a [u8]>,
}

fn parse_hex_id(s: &[u8]) -> Option<u16> {
    let mut v = trim(s);
    if v.starts_with(b"0x") {
        v = &v[2..];
    }
    if v.len() < 4 {
        return None;
    }
    parse_hex_u16(&v[..4])
}

fn lookup_pci<'a>(ids: &'a [u8], vendor: u16, device: u16) -> PciNames<'a> {
    let mut result = PciNames {
        vendor: None,
        device: None,
    };
    let mut in_vendor = false;
    for line in ids.split(|&b| b == b'\n') {
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        if line[0] == b'\t' {
            if !in_vendor || line.len() < 7 {
                continue;
            }
            let id = match parse_hex_id(&line[1..5]) {
                Some(id) => id,
                None => continue,
            };
            if id != device {
                continue;
            }
            result.device = Some(trim(&line[5..]));
            break;
        }
        if in_vendor {
            break;
        }
        if line.len() < 7 {
            continue;
        }
        if let Some(id) = parse_hex_id(&line[0..4]) {
            if id != vendor {
                continue;
            }
            in_vendor = true;
            result.vendor = Some(trim(&line[5..]));
        }
    }
    result
}

fn fallback_vendor(id: u16) -> Option<&'static [u8]> {
    match id {
        0x10de => Some(b"NVIDIA"),
        0x1002 => Some(b"AMD"),
        0x8086 => Some(b"Intel"),
        0x1af4 => Some(b"Red Hat"),
        0x1b36 => Some(b"Red Hat"),
        0x15ad => Some(b"VMware"),
        0x1234 => Some(b"QEMU"),
        0x1414 => Some(b"Microsoft"),
        _ => None,
    }
}

const PCI_ID_PATHS: [&str; 3] = [
    "/usr/share/hwdata/pci.ids",
    "/usr/share/misc/pci.ids",
    "/usr/share/pci.ids",
];

fn read_gpu_names() -> Option<Vec<u8>> {
    let dir = match fs::read_dir("/sys/class/drm") {
        Ok(dir) => dir,
        Err(_) => return None,
    };

    let mut ids_data: Option<Vec<u8>> = None;
    for path in PCI_ID_PATHS {
        ids_data = read_file(Path::new(path));
        if ids_data.is_some() {
            break;
        }
    }

    let mut names: Vec<Vec<u8>> = Vec::new();

    for entry in dir {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => break,
        };
        let name = entry.file_name().as_bytes().to_vec();
        if !name.starts_with(b"card") {
            continue;
        }
        if name.len() < 5 || !name[4].is_ascii_digit() {
            continue;
        }
        if name.contains(&b'-') {
            continue;
        }
        if names.len() >= 8 {
            break;
        }

        let device_dir = path_with_name("/sys/class/drm", &name).join("device");
        let vendor = match read_line(&device_dir.join("vendor")).and_then(|v| parse_hex_id(&v)) {
            Some(vendor) => vendor,
            None => continue,
        };
        let device = match read_line(&device_dir.join("device")).and_then(|v| parse_hex_id(&v)) {
            Some(device) => device,
            None => continue,
        };

        let pci = match ids_data.as_deref() {
            Some(ids) => lookup_pci(ids, vendor, device),
            None => PciNames {
                vendor: None,
                device: None,
            },
        };
        let vendor_name = pci.vendor.or_else(|| fallback_vendor(vendor));

        let mut gpu_name: Vec<u8> = if let Some(dev_name) = pci.device {
            match vendor_name {
                Some(ven_name) => {
                    if !dev_name.starts_with(ven_name) {
                        let mut out = ven_name.to_vec();
                        out.push(b' ');
                        out.extend_from_slice(dev_name);
                        out
                    } else {
                        dev_name.to_vec()
                    }
                }
                None => dev_name.to_vec(),
            }
        } else if let Some(ven_name) = vendor_name {
            let mut out = ven_name.to_vec();
            out.extend_from_slice(b" Device ");
            out.extend_from_slice(format!("{device:04X}").as_bytes());
            out
        } else {
            let mut out = b"GPU ".to_vec();
            out.extend_from_slice(format!("{vendor:04X}:{device:04X}").as_bytes());
            out
        };

        if let Some(target) = read_link(&device_dir.join("driver")) {
            let driver = basename(&target);
            if !driver.is_empty() {
                let mut out = gpu_name;
                out.extend_from_slice(b" [");
                out.extend_from_slice(driver);
                out.push(b']');
                gpu_name = out;
            }
        }

        names.push(gpu_name);
    }

    if names.is_empty() {
        return None;
    }
    Some(join_bytes(&names, b", "))
}

fn read_display() -> Option<Vec<u8>> {
    let dir = match fs::read_dir("/sys/class/drm") {
        Ok(dir) => dir,
        Err(_) => return None,
    };

    let mut parts: Vec<Vec<u8>> = Vec::new();

    for entry in dir {
        if parts.len() >= 4 {
            break;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => break,
        };
        let name = entry.file_name().as_bytes().to_vec();
        let dash = match name.iter().position(|&b| b == b'-') {
            Some(dash) => dash,
            None => continue,
        };
        let connector = &name[dash + 1..];
        if connector.is_empty() {
            continue;
        }

        let modes_path = path_with_name("/sys/class/drm", &name).join("modes");
        let modes = match read_file(&modes_path) {
            Some(modes) => modes,
            None => continue,
        };
        let first_line = match modes.iter().position(|&b| b == b'\n') {
            Some(end) => &modes[..end],
            None => &modes[..],
        };
        let mode = trim(first_line);
        if mode.is_empty() {
            continue;
        }

        let mut part = mode.to_vec();
        part.extend_from_slice(b" (");
        part.extend_from_slice(connector);
        part.push(b')');
        parts.push(part);
    }
    if parts.is_empty() {
        return None;
    }
    Some(join_bytes(&parts, b", "))
}

fn count_lines(data: &[u8], prefix: &[u8]) -> u64 {
    let mut count = 0;
    for line in data.split(|&b| b == b'\n') {
        if line.starts_with(prefix) {
            count += 1;
        }
    }
    count
}

fn push_package(parts: &mut Vec<Vec<u8>>, count: u64, manager: &str) {
    if count == 0 || parts.len() >= 6 {
        return;
    }
    parts.push(format!("{count} ({manager})").into_bytes());
}

fn read_packages() -> Option<Vec<u8>> {
    let mut parts: Vec<Vec<u8>> = Vec::new();

    if let Some(count) = count_subdirs(Path::new("/var/lib/pacman/local")) {
        push_package(&mut parts, count, "pacman");
    } else if let Some(data) = read_file(Path::new("/var/lib/dpkg/status")) {
        push_package(&mut parts, count_lines(&data, b"Package:"), "dpkg");
    } else if let Some(data) = read_file(Path::new("/lib/apk/db/installed")) {
        push_package(&mut parts, count_lines(&data, b"P:"), "apk");
    }

    let mut flatpak: u64 = 0;
    if let Some(count) = count_subdirs(Path::new("/var/lib/flatpak/app")) {
        flatpak += count;
    }
    if let Some(home) = env_value("HOME") {
        let mut path = home;
        path.extend_from_slice(b"/.local/share/flatpak/app");
        let path = PathBuf::from(std::ffi::OsString::from_vec(path));
        if let Some(count) = count_subdirs(&path) {
            flatpak += count;
        }
    }
    push_package(&mut parts, flatpak, "flatpak");

    if let Some(count) = count_files_ending(Path::new("/var/lib/snapd/snaps"), b".snap") {
        push_package(&mut parts, count, "snap");
    }

    if parts.is_empty() {
        return None;
    }
    Some(join_bytes(&parts, b", "))
}

struct DiskUsage {
    used: u64,
    free: u64,
    total: u64,
}

fn read_disk_usage(path: &[u8]) -> Option<DiskUsage> {
    let mut c_path = path.to_vec();
    c_path.push(0);
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statfs(c_path.as_ptr() as *const libc::c_char, &mut st) };
    if rc != 0 {
        return None;
    }

    let frsize: u64 = if st.f_frsize > 0 {
        st.f_frsize as u64
    } else {
        st.f_bsize as u64
    };
    Some(DiskUsage {
        used: (st.f_blocks - st.f_bfree) * frsize,
        free: st.f_bavail * frsize,
        total: st.f_blocks * frsize,
    })
}

/// Filesystem type of a mount point, from /proc/mounts.
fn read_fs_type(mountpoint: &[u8]) -> Option<Vec<u8>> {
    let data = read_file(Path::new("/proc/mounts"))?;
    for line in data.split(|&b| b == b'\n') {
        let mut fields = line.split(|&b| b == b' ').filter(|f| !f.is_empty());
        let _device = fields.next()?;
        let mount = fields.next()?;
        if !eql(mount, mountpoint) {
            continue;
        }
        return fields.next().map(|f| f.to_vec());
    }
    None
}

// ── Extra detail readers ────────────────────────────────────────────────────

fn read_dmi(field: &str) -> Option<Vec<u8>> {
    read_line_fmt(PathBuf::from(format!(
        "/sys/devices/virtual/dmi/id/{field}"
    )))
}

/// "ASUSTeK COMPUTER INC." + "PRIME H310M-R R2.0", without repeating a prefix.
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

fn read_init() -> Option<Vec<u8>> {
    for path in ["/sbin/init", "/usr/sbin/init"] {
        if let Some(target) = read_link(Path::new(path)) {
            let base = basename(&target);
            if !base.is_empty() && !eql(base, b"init") && !eql(base, b"busybox") {
                return Some(base.to_vec());
            }
        }
    }

    let checks: [(&str, &[u8]); 6] = [
        ("/run/systemd/system", b"systemd"),
        ("/run/openrc", b"OpenRC"),
        ("/run/runit", b"runit"),
        ("/run/dinit", b"dinit"),
        ("/run/s6-rc", b"s6"),
        ("/run/service", b"s6"),
    ];
    for (path, name) in checks {
        if is_dir(path) {
            return Some(name.to_vec());
        }
    }
    None
}

fn read_load() -> Option<Vec<u8>> {
    let data = read_line(Path::new("/proc/loadavg"))?;
    let tokens = split_tokens(&data, b" \t");
    if tokens.len() < 3 {
        return None;
    }
    Some(join_bytes_slices(&tokens[..3], b" "))
}

fn join_bytes_slices(parts: &[&[u8]], sep: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(sep);
        }
        out.extend_from_slice(part);
    }
    out
}

fn count_processes() -> Option<u64> {
    let dir = fs::read_dir("/proc").ok()?;
    let mut count: u64 = 0;
    for entry in dir {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => break,
        };
        let name = entry.file_name();
        let name = name.as_bytes();
        if name.is_empty() {
            continue;
        }
        if name.iter().all(|b| b.is_ascii_digit()) {
            count += 1;
        }
    }
    Some(count)
}

fn read_timezone() -> Option<Vec<u8>> {
    if let Some(target) = read_link(Path::new("/etc/localtime")) {
        let prefixes: [&[u8]; 3] = [
            b"/usr/share/zoneinfo/",
            b"../usr/share/zoneinfo/",
            b"/usr/lib/zoneinfo/",
        ];
        for prefix in prefixes {
            if target.starts_with(prefix) {
                return Some(target[prefix.len()..].to_vec());
            }
        }
    }
    read_line(Path::new("/etc/timezone"))
}

#[repr(C)]
struct SockaddrIn {
    family: u16,
    port: u16,
    addr: u32,
    zero: [u8; 8],
}

#[repr(C)]
struct IfReq {
    name: [u8; 16],
    sockaddr: SockaddrIn,
    pad: [u8; 8],
}

fn iface_ipv4(fd: libc::c_int, name: &[u8]) -> Option<[u8; 4]> {
    if name.len() >= 16 {
        return None;
    }
    let mut ifr: IfReq = unsafe { std::mem::zeroed() };
    ifr.name[..name.len()].copy_from_slice(name);
    let rc = unsafe {
        libc::ioctl(
            fd,
            libc::SIOCGIFADDR as libc::c_ulong,
            &mut ifr as *mut IfReq,
        )
    };
    if rc != 0 {
        return None;
    }
    Some(ifr.sockaddr.addr.to_ne_bytes())
}

fn read_network() -> Option<Vec<u8>> {
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0) };
    if fd < 0 {
        return None;
    }

    let result = (|| {
        let dir = fs::read_dir("/sys/class/net").ok()?;
        let mut parts: Vec<Vec<u8>> = Vec::new();

        for entry in dir {
            if parts.len() >= 8 {
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => break,
            };
            let name = entry.file_name().as_bytes().to_vec();
            if eql(&name, b"lo") {
                continue;
            }

            let state = read_line_fmt(path_with_name("/sys/class/net", &name).join("operstate"))
                .unwrap_or_else(|| b"unknown".to_vec());
            if eql(&state, b"down") {
                continue;
            }

            let octets = match iface_ipv4(fd, &name) {
                Some(octets) => octets,
                None => continue,
            };
            let mut part = name;
            part.push(b' ');
            part.extend_from_slice(
                format!("{}.{}.{}.{}", octets[0], octets[1], octets[2], octets[3]).as_bytes(),
            );
            parts.push(part);
        }
        if parts.is_empty() {
            return None;
        }
        Some(join_bytes(&parts, b", "))
    })();

    unsafe {
        libc::close(fd);
    }
    result
}

fn read_battery() -> Option<Vec<u8>> {
    let dir = fs::read_dir("/sys/class/power_supply").ok()?;
    let mut parts: Vec<Vec<u8>> = Vec::new();

    for entry in dir {
        if parts.len() >= 4 {
            break;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => break,
        };
        let name = entry.file_name();
        let base = path_with_name("/sys/class/power_supply", name.as_bytes());
        let kind = match read_line_fmt(base.join("type")) {
            Some(kind) => kind,
            None => continue,
        };
        if !eql(&kind, b"Battery") {
            continue;
        }

        let capacity = read_line_fmt(base.join("capacity"));
        let status = read_line_fmt(base.join("status"));

        if let Some(percent_left) = capacity {
            let part = if let Some(battery_status) = status {
                let mut out = percent_left;
                out.extend_from_slice(b"% (");
                out.extend_from_slice(&battery_status);
                out.push(b')');
                out
            } else {
                let mut out = percent_left;
                out.push(b'%');
                out
            };
            parts.push(part);
        } else if let Some(battery_status) = status {
            parts.push(battery_status);
        } else {
            continue;
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(join_bytes(&parts, b", "))
}

fn is_cpu_temp_chip(name: &[u8]) -> bool {
    let names: [&[u8]; 6] = [
        b"coretemp",
        b"k10temp",
        b"zenpower",
        b"cpu_thermal",
        b"soc_thermal",
        b"cpu",
    ];
    names.iter().any(|candidate| eql(name, candidate))
}

fn read_temperature() -> Option<Vec<u8>> {
    let dir = fs::read_dir("/sys/class/hwmon").ok()?;

    let mut preferred: Option<Vec<u8>> = None;
    let mut fallback: Option<Vec<u8>> = None;

    for entry in dir {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => break,
        };
        let base = path_with_name("/sys/class/hwmon", entry.file_name().as_bytes());
        let chip = match read_line_fmt(base.join("name")) {
            Some(chip) => chip,
            None => continue,
        };

        let mut max_milli: i64 = 0;
        for index in 1..=16 {
            let raw = match read_line_fmt(base.join(format!("temp{index}_input"))) {
                Some(raw) => raw,
                None => continue,
            };
            let milli = match std::str::from_utf8(trim(&raw))
                .ok()
                .and_then(|s| s.parse::<i64>().ok())
            {
                Some(milli) => milli,
                None => continue,
            };
            if milli > max_milli {
                max_milli = milli;
            }
        }
        if max_milli == 0 {
            continue;
        }

        let mut value = format!("{} \u{00b0}C (", max_milli / 1000).into_bytes();
        value.extend_from_slice(&chip);
        value.push(b')');

        if is_cpu_temp_chip(&chip) {
            preferred = Some(value);
            break;
        }
        if fallback.is_none() {
            fallback = Some(value);
        }
    }
    preferred.or(fallback)
}

fn env_value(key: &str) -> Option<Vec<u8>> {
    let value = env::var_os(key)?;
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    Some(bytes.to_vec())
}

fn is_shell(name: &[u8]) -> bool {
    let shells: [&[u8]; 19] = [
        b"sh", b"bash", b"zsh", b"fish", b"dash", b"ksh", b"mksh", b"tcsh", b"csh", b"nu",
        b"elvish", b"xonsh", b"yash", b"ash", b"sudo", b"doas", b"pkexec", b"init", b"login",
    ];
    shells.iter().any(|shell| eql(name, shell))
}

/// Walk up the process tree looking for the terminal emulator.
fn detect_terminal() -> Option<Vec<u8>> {
    if let Some(program) = env_value("TERM_PROGRAM") {
        return Some(program);
    }

    let mut pid: Vec<u8> = b"self".to_vec();
    for _ in 0..8 {
        let mut stat_path = b"/proc/".to_vec();
        stat_path.extend_from_slice(&pid);
        stat_path.extend_from_slice(b"/stat");
        let stat = read_line(&PathBuf::from(std::ffi::OsString::from_vec(stat_path)))?;
        let close = stat.iter().rposition(|&b| b == b')')?;
        let fields = split_tokens(&stat[close + 1..], b" ");
        let _state = fields.first()?;
        let ppid = fields.get(1)?;

        let mut comm_path = b"/proc/".to_vec();
        comm_path.extend_from_slice(ppid);
        comm_path.extend_from_slice(b"/comm");
        let comm = read_line(&PathBuf::from(std::ffi::OsString::from_vec(comm_path)))?;
        if comm.is_empty() || eql(&comm, b"systemd") || eql(&comm, b"minfetch") || is_shell(&comm) {
            pid = ppid.to_vec();
            continue;
        }
        return Some(comm);
    }
    None
}

// ── Render ───────────────────────────────────────────────────────────────────

fn render(report: &Report, logo: Logo, palette: &Palette, config: &Config) -> io::Result<()> {
    let stdout = io::stdout();
    let mut w = io::BufWriter::new(stdout.lock());

    let user = env_value("USER")
        .or_else(|| env_value("LOGNAME"))
        .unwrap_or_else(|| b"user".to_vec());
    let hostname =
        read_line(Path::new("/proc/sys/kernel/hostname")).unwrap_or_else(|| b"localhost".to_vec());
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

The logo ID is the ID= field from /etc/os-release, or \"tux\".
The first interactive run opens a setup screen; choices are saved to
~/.config/minfetch/config and can be changed with --setup.
minfetch reads /proc and /sys directly. No daemon, no dependencies.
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

fn read_stdin(buf: &mut [u8]) -> Option<usize> {
    loop {
        let n = unsafe {
            libc::read(
                0,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len() as libc::size_t,
            )
        };
        if n < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return None;
        }
        return Some(n as usize);
    }
}

fn read_setup_key() -> Option<SetupKey> {
    let mut byte = [0u8; 1];
    let n = read_stdin(&mut byte)?;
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
    let n1 = match read_stdin(&mut seq[..1]) {
        Some(n1) => n1,
        None => return SetupKey::Cancel,
    };
    if n1 == 0 || seq[0] != b'[' {
        return SetupKey::Cancel;
    }
    let n2 = match read_stdin(&mut seq[1..]) {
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
    w.write_all(path.as_os_str().as_bytes())?;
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

fn io_error_name(err: &io::Error) -> String {
    match err.raw_os_error() {
        Some(code) if code == libc::EACCES || code == libc::EPERM => "AccessDenied".to_string(),
        Some(code) if code == libc::ENOENT => "FileNotFound".to_string(),
        Some(code) if code == libc::EROFS => "ReadOnlyFileSystem".to_string(),
        Some(code) if code == libc::ENOSPC => "NoSpaceLeft".to_string(),
        Some(code) if code == libc::ENOTDIR => "NotDir".to_string(),
        Some(code) if code == libc::EEXIST => "PathAlreadyExists".to_string(),
        _ => format!("{:?}", err.kind()),
    }
}

/// Interactive setup. Returns the chosen config when the user saves, or None
/// when they cancel. The file is written only on save.
fn run_setup(path: &Path, initial: Config, first_run: bool) -> Option<Config> {
    let mut original: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(0, &mut original) } != 0 {
        return None;
    }
    let mut raw = original;
    raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG);
    raw.c_cc[libc::VMIN] = 0;
    raw.c_cc[libc::VTIME] = 1;
    if unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw) } != 0 {
        return None;
    }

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
                let name = io_error_name(&err);
                print_error("could not save configuration", Some(name.as_bytes()));
            }
        }
    }

    let _ = out.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l");
    let _ = out.flush();
    unsafe {
        libc::tcsetattr(0, libc::TCSANOW, &original);
    }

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
        let arg = arg_os.as_bytes();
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
                Some(value) => logo_override = Some(value.as_bytes().to_vec()),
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
            message.extend_from_slice(path.as_os_str().as_bytes());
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

    let os = read_os_info();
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
        None if is_raspberry_pi_os(&os.id) => Cow::Borrowed(b"raspbian"),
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
        let vendor = read_dmi("sys_vendor");
        let product = read_dmi("product_name");
        if let Some(host) = product.or(vendor) {
            report.add("Host", host);
        }
    }

    if field_enabled(&config, "Board") {
        if let Some(board) = combine_names(
            read_dmi("board_vendor").as_deref(),
            read_dmi("board_name").as_deref(),
        ) {
            report.add("Board", board);
        }
    }

    if field_enabled(&config, "BIOS") {
        let bios_version = read_dmi("bios_version");
        let bios_date = read_dmi("bios_date");
        if let Some(version) = bios_version {
            if let Some(date) = bios_date {
                let mut value = version;
                value.extend_from_slice(b" (");
                value.extend_from_slice(&date);
                value.push(b')');
                report.add("BIOS", value);
            } else {
                report.add("BIOS", version);
            }
        } else if let Some(date) = bios_date {
            report.add("BIOS", date);
        }
    }

    if field_enabled(&config, "Kernel") {
        if let Some(kernel) = read_line(Path::new("/proc/sys/kernel/osrelease")) {
            let mut full = kernel;
            full.push(b' ');
            full.extend_from_slice(env::consts::ARCH.as_bytes());
            report.add("Kernel", full);
        }
    }

    if field_enabled(&config, "Init") {
        if let Some(init_name) = read_init() {
            report.add("Init", init_name);
        }
    }

    if field_enabled(&config, "Uptime") {
        if let Some(uptime) = read_line(Path::new("/proc/uptime")) {
            let whole = match uptime.iter().position(|&b| b == b'.') {
                Some(end) => &uptime[..end],
                None => &uptime[..],
            };
            let secs = parse_u64(whole).unwrap_or(0);
            report.add("Uptime", format_uptime(secs).into_bytes());
        }
    }

    if field_enabled(&config, "Load") {
        if let Some(load) = read_load() {
            report.add("Load", load);
        }
    }

    if field_enabled(&config, "Processes") {
        if let Some(procs) = count_processes() {
            report.add("Processes", procs.to_string().into_bytes());
        }
    }

    if field_enabled(&config, "Packages") {
        if let Some(pkgs) = read_packages() {
            report.add("Packages", pkgs);
        }
    }

    if field_enabled(&config, "Shell") {
        if let Some(shell) = env_value("SHELL") {
            report.add("Shell", basename(&shell).to_vec());
        }
    }

    if field_enabled(&config, "Desktop") {
        let desktop = env_value("XDG_CURRENT_DESKTOP").or_else(|| env_value("DESKTOP_SESSION"));
        if let Some(de) = desktop {
            let name = match de.iter().rposition(|&b| b == b':') {
                Some(colon) => de[colon + 1..].to_vec(),
                None => de,
            };
            report.add("Desktop", name);
        }
    }

    if field_enabled(&config, "Session") {
        if let Some(session) = env_value("XDG_SESSION_TYPE") {
            let pretty = if eql(&session, b"wayland") {
                b"Wayland".to_vec()
            } else if eql(&session, b"x11") {
                b"X11".to_vec()
            } else if eql(&session, b"tty") {
                b"TTY".to_vec()
            } else {
                session
            };
            report.add("Session", pretty);
        }
    }

    if field_enabled(&config, "Terminal") {
        if let Some(term) = detect_terminal().or_else(|| env_value("TERM")) {
            report.add("Terminal", term);
        }
    }

    if field_enabled(&config, "Locale") {
        if let Some(locale) = env_value("LC_ALL").or_else(|| env_value("LANG")) {
            report.add("Locale", locale);
        }
    }

    if field_enabled(&config, "Timezone") {
        if let Some(timezone) = read_timezone() {
            report.add("Timezone", timezone);
        }
    }

    if field_enabled(&config, "Display") {
        if let Some(display) = read_display() {
            report.add("Display", display);
        }
    }

    if field_enabled(&config, "CPU") {
        let cpu = read_cpu_info();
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
        if let Some(caches) = read_caches() {
            report.add("Cache", caches);
        }
    }

    if field_enabled(&config, "GPU") {
        if let Some(gpu) = read_gpu_names() {
            report.add("GPU", gpu);
        }
    }

    if field_enabled(&config, "Memory") || field_enabled(&config, "Swap") {
        if let Some(mem) = read_mem_info() {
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
        if let Some(disk) = read_disk_usage(b"/") {
            let mut value = format!(
                "{} / {} ({}%)",
                human_size(disk.used),
                human_size(disk.total),
                percent(disk.used, disk.used + disk.free),
            )
            .into_bytes();
            if let Some(fs_type) = read_fs_type(b"/") {
                value.extend_from_slice(b" - ");
                value.extend_from_slice(&fs_type);
            }
            report.add("Disk", value);
        }
    }

    if field_enabled(&config, "Network") {
        if let Some(network) = read_network() {
            report.add("Network", network);
        }
    }

    if field_enabled(&config, "Battery") {
        if let Some(battery) = read_battery() {
            report.add("Battery", battery);
        }
    }

    if field_enabled(&config, "Temp") {
        if let Some(temperature) = read_temperature() {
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
