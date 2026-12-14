//! Linux system readers: /proc, /sys, statfs, ioctl and termios.
//!
//! The logic here is unchanged from the original Linux-only minfetch.

use crate::*;
use std::fs;
use std::os::raw::{c_char, c_int, c_ulong};
use std::path::{Path, PathBuf};

pub(crate) fn parse_hex_u16(s: &[u8]) -> Option<u16> {
    u16::from_str_radix(std::str::from_utf8(s).ok()?, 16).ok()
}

pub(crate) fn is_dir(path: &str) -> bool {
    Path::new(path).is_dir()
}

pub(crate) fn count_files_ending(path: &Path, suffix: &[u8]) -> Option<u64> {
    let dir = fs::read_dir(path).ok()?;
    let mut count: u64 = 0;
    for entry in dir {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => break,
        };
        let name = entry.file_name();
        if entry.file_type().map(|t| t.is_file()).unwrap_or(false)
            && name.as_encoded_bytes().ends_with(suffix)
        {
            count += 1;
        }
    }
    Some(count)
}

pub(crate) fn path_with_name(base: &str, name: &[u8]) -> PathBuf {
    Path::new(base).join(os_string_from_bytes(name.to_vec()))
}

pub(crate) fn join_bytes_slices(parts: &[&[u8]], sep: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(sep);
        }
        out.extend_from_slice(part);
    }
    out
}

pub(crate) fn read_os_info() -> OsInfo {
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

pub(crate) fn cpu_field<'a>(line: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    if !line.starts_with(key) {
        return None;
    }
    let colon = line.iter().position(|&b| b == b':')?;
    Some(trim(&line[colon + 1..]))
}

pub(crate) fn read_cpu_info() -> CpuInfo {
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

    info.model = clean_cpu_model(info.model);
    info
}

/// Cache sizes of CPU 0, e.g. "L1d 32 KiB · L1i 32 KiB · L2 256 KiB · L3 9 MiB".
pub(crate) fn read_caches() -> Option<Vec<u8>> {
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

pub(crate) fn mem_value(data: &[u8], key: &[u8]) -> Option<u64> {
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

pub(crate) fn read_mem_info() -> Option<MemInfo> {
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

pub(crate) struct PciNames<'a> {
    vendor: Option<&'a [u8]>,
    device: Option<&'a [u8]>,
}

pub(crate) fn parse_hex_id(s: &[u8]) -> Option<u16> {
    let mut v = trim(s);
    if v.starts_with(b"0x") {
        v = &v[2..];
    }
    if v.len() < 4 {
        return None;
    }
    parse_hex_u16(&v[..4])
}

pub(crate) fn lookup_pci<'a>(ids: &'a [u8], vendor: u16, device: u16) -> PciNames<'a> {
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

pub(crate) fn fallback_vendor(id: u16) -> Option<&'static [u8]> {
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

pub(crate) fn read_gpu_names() -> Option<Vec<u8>> {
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
        let name = entry.file_name().as_encoded_bytes().to_vec();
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

pub(crate) fn read_display() -> Option<Vec<u8>> {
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
        let name = entry.file_name().as_encoded_bytes().to_vec();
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

pub(crate) fn count_lines(data: &[u8], prefix: &[u8]) -> u64 {
    let mut count = 0;
    for line in data.split(|&b| b == b'\n') {
        if line.starts_with(prefix) {
            count += 1;
        }
    }
    count
}

pub(crate) fn read_packages() -> Option<Vec<u8>> {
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
        let path = PathBuf::from(os_string_from_bytes(path));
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

pub(crate) fn read_disk_usage(path: &[u8]) -> Option<DiskUsage> {
    let mut c_path = path.to_vec();
    c_path.push(0);
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statfs(c_path.as_ptr() as *const c_char, &mut st) };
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
pub(crate) fn read_fs_type(mountpoint: &[u8]) -> Option<Vec<u8>> {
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

pub(crate) fn read_dmi(field: &str) -> Option<Vec<u8>> {
    read_line_fmt(PathBuf::from(format!(
        "/sys/devices/virtual/dmi/id/{field}"
    )))
}

pub(crate) fn read_init() -> Option<Vec<u8>> {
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

pub(crate) fn read_load() -> Option<Vec<u8>> {
    let data = read_line(Path::new("/proc/loadavg"))?;
    let tokens = split_tokens(&data, b" \t");
    if tokens.len() < 3 {
        return None;
    }
    Some(join_bytes_slices(&tokens[..3], b" "))
}

pub(crate) fn count_processes() -> Option<u64> {
    let dir = fs::read_dir("/proc").ok()?;
    let mut count: u64 = 0;
    for entry in dir {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => break,
        };
        let name = entry.file_name();
        let name = name.as_encoded_bytes();
        if name.is_empty() {
            continue;
        }
        if name.iter().all(|b| b.is_ascii_digit()) {
            count += 1;
        }
    }
    Some(count)
}

pub(crate) fn read_timezone() -> Option<Vec<u8>> {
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
pub(crate) struct SockaddrIn {
    family: u16,
    port: u16,
    addr: u32,
    zero: [u8; 8],
}

#[repr(C)]
pub(crate) struct IfReq {
    name: [u8; 16],
    sockaddr: SockaddrIn,
    pad: [u8; 8],
}

pub(crate) fn iface_ipv4(fd: c_int, name: &[u8]) -> Option<[u8; 4]> {
    if name.len() >= 16 {
        return None;
    }
    let mut ifr: IfReq = unsafe { std::mem::zeroed() };
    ifr.name[..name.len()].copy_from_slice(name);
    let rc = unsafe { libc::ioctl(fd, libc::SIOCGIFADDR as c_ulong, &mut ifr as *mut IfReq) };
    if rc != 0 {
        return None;
    }
    Some(ifr.sockaddr.addr.to_ne_bytes())
}

pub(crate) fn read_network() -> Option<Vec<u8>> {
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
            let name = entry.file_name().as_encoded_bytes().to_vec();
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

pub(crate) fn read_battery() -> Option<Vec<u8>> {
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
        let base = path_with_name("/sys/class/power_supply", name.as_encoded_bytes());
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

pub(crate) fn is_cpu_temp_chip(name: &[u8]) -> bool {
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

pub(crate) fn read_temperature() -> Option<Vec<u8>> {
    let dir = fs::read_dir("/sys/class/hwmon").ok()?;

    let mut preferred: Option<Vec<u8>> = None;
    let mut fallback: Option<Vec<u8>> = None;

    for entry in dir {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => break,
        };
        let base = path_with_name("/sys/class/hwmon", entry.file_name().as_encoded_bytes());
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

pub(crate) fn is_shell(name: &[u8]) -> bool {
    let shells: [&[u8]; 19] = [
        b"sh", b"bash", b"zsh", b"fish", b"dash", b"ksh", b"mksh", b"tcsh", b"csh", b"nu",
        b"elvish", b"xonsh", b"yash", b"ash", b"sudo", b"doas", b"pkexec", b"init", b"login",
    ];
    shells.iter().any(|shell| eql(name, shell))
}

/// Walk up the process tree looking for the terminal emulator.
pub(crate) fn detect_terminal() -> Option<Vec<u8>> {
    if let Some(program) = env_value("TERM_PROGRAM") {
        return Some(program);
    }

    let mut pid: Vec<u8> = b"self".to_vec();
    for _ in 0..8 {
        let mut stat_path = b"/proc/".to_vec();
        stat_path.extend_from_slice(&pid);
        stat_path.extend_from_slice(b"/stat");
        let stat = read_line(&PathBuf::from(os_string_from_bytes(stat_path)))?;
        let close = stat.iter().rposition(|&b| b == b')')?;
        let fields = split_tokens(&stat[close + 1..], b" ");
        let _state = fields.first()?;
        let ppid = fields.get(1)?;

        let mut comm_path = b"/proc/".to_vec();
        comm_path.extend_from_slice(ppid);
        comm_path.extend_from_slice(b"/comm");
        let comm = read_line(&PathBuf::from(os_string_from_bytes(comm_path)))?;
        if comm.is_empty() || eql(&comm, b"systemd") || eql(&comm, b"minfetch") || is_shell(&comm) {
            pid = ppid.to_vec();
            continue;
        }
        return Some(comm);
    }
    None
}

// ── Field adapters used by the shared report builder ─────────────────────────

pub(crate) fn read_host() -> Option<Vec<u8>> {
    let vendor = read_dmi("sys_vendor");
    let product = read_dmi("product_name");
    product.or(vendor)
}

pub(crate) fn read_board() -> Option<Vec<u8>> {
    combine_names(
        read_dmi("board_vendor").as_deref(),
        read_dmi("board_name").as_deref(),
    )
}

pub(crate) fn read_bios() -> Option<Vec<u8>> {
    format_bios(read_dmi("bios_version"), read_dmi("bios_date"))
}

pub(crate) fn read_kernel() -> Option<Vec<u8>> {
    let kernel = read_line(Path::new("/proc/sys/kernel/osrelease"))?;
    let mut full = kernel;
    full.push(b' ');
    full.extend_from_slice(std::env::consts::ARCH.as_bytes());
    Some(full)
}

pub(crate) fn read_uptime() -> Option<u64> {
    let uptime = read_line(Path::new("/proc/uptime"))?;
    let whole = match uptime.iter().position(|&b| b == b'.') {
        Some(end) => &uptime[..end],
        None => &uptime[..],
    };
    Some(parse_u64(whole).unwrap_or(0))
}

pub(crate) fn read_shell() -> Option<Vec<u8>> {
    let shell = env_value("SHELL")?;
    Some(basename(&shell).to_vec())
}

pub(crate) fn read_desktop() -> Option<Vec<u8>> {
    let de = env_value("XDG_CURRENT_DESKTOP").or_else(|| env_value("DESKTOP_SESSION"))?;
    let name = match de.iter().rposition(|&b| b == b':') {
        Some(colon) => de[colon + 1..].to_vec(),
        None => de,
    };
    Some(name)
}

pub(crate) fn read_session() -> Option<Vec<u8>> {
    let session = env_value("XDG_SESSION_TYPE")?;
    if eql(&session, b"wayland") {
        Some(b"Wayland".to_vec())
    } else if eql(&session, b"x11") {
        Some(b"X11".to_vec())
    } else if eql(&session, b"tty") {
        Some(b"TTY".to_vec())
    } else {
        Some(session)
    }
}

pub(crate) fn read_locale() -> Option<Vec<u8>> {
    env_value("LC_ALL").or_else(|| env_value("LANG"))
}

pub(crate) fn disk_root() -> Vec<u8> {
    b"/".to_vec()
}

pub(crate) fn is_raspberry_pi_os(id: &[u8]) -> bool {
    eql(id, b"debian") && Path::new("/etc/rpi-issue").exists()
}

pub(crate) fn user_name() -> Option<Vec<u8>> {
    env_value("USER").or_else(|| env_value("LOGNAME"))
}

pub(crate) fn host_name() -> Option<Vec<u8>> {
    read_line(Path::new("/proc/sys/kernel/hostname"))
}
