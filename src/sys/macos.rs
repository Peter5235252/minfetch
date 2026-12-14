//! macOS system readers: sysctl, libproc, CoreGraphics, CoreFoundation and IOKit.

use crate::*;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::path::Path;

extern "C" {
    fn sysctlbyname(
        name: *const c_char,
        oldp: *mut c_void,
        oldlenp: *mut usize,
        newp: *mut c_void,
        newlen: usize,
    ) -> c_int;
    fn getloadavg(loadavg: *mut f64, nelem: c_int) -> c_int;
    fn proc_listpids(type_: u32, typeinfo: u32, buffer: *mut c_void, buffersize: c_int) -> c_int;
    fn mach_host_self() -> u32;
    fn host_statistics64(
        host_priv: u32,
        flavor: c_int,
        host_info64_out: *mut c_int,
        host_info64_out_cnt: *mut u32,
    ) -> c_int;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGDisplayPixelsWide(display: u32) -> usize;
    fn CGDisplayPixelsHigh(display: u32) -> usize;
}

type CfRef = *mut c_void;

const CF_UTF8: u32 = 0x0800_0100;
const KCF_NUMBER_SINT32: c_int = 3;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: CfRef);
    fn CFGetTypeID(cf: CfRef) -> usize;
    fn CFDataGetTypeID() -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: CfRef) -> u8;
    fn CFStringCreateWithCString(alloc: *mut c_void, s: *const c_char, encoding: u32) -> CfRef;
    fn CFStringGetCString(cf: CfRef, buf: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFDataGetBytePtr(data: CfRef) -> *const u8;
    fn CFDataGetLength(data: CfRef) -> isize;
    fn CFArrayGetCount(array: CfRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CfRef, index: isize) -> CfRef;
    fn CFDictionaryGetValue(dict: CfRef, key: CfRef) -> CfRef;
    fn CFNumberGetValue(number: CfRef, kind: c_int, value: *mut c_void) -> u8;
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOServiceMatching(name: *const c_char) -> CfRef;
    fn IOServiceGetMatchingServices(main_port: u32, matching: CfRef, existing: *mut u32) -> c_int;
    fn IOIteratorNext(iterator: u32) -> u32;
    fn IOObjectRelease(object: u32) -> c_int;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: CfRef,
        allocator: *mut c_void,
        options: u32,
    ) -> CfRef;
    fn IOPSCopyPowerSourcesInfo() -> CfRef;
    fn IOPSCopyPowerSourcesList(blob: CfRef) -> CfRef;
    fn IOPSGetPowerSourceDescription(blob: CfRef, ps: CfRef) -> CfRef;
}

pub(crate) fn sysctl_bytes(name: &str) -> Option<Vec<u8>> {
    let cname = CString::new(name).ok()?;
    let mut len: usize = 0;
    let rc = unsafe {
        sysctlbyname(
            cname.as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len];
    let rc = unsafe {
        sysctlbyname(
            cname.as_ptr(),
            buf.as_mut_ptr() as *mut c_void,
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

pub(crate) fn sysctl_string(name: &str) -> Option<Vec<u8>> {
    let mut data = sysctl_bytes(name)?;
    while data.last() == Some(&0) {
        data.pop();
    }
    Some(data)
}

pub(crate) fn sysctl_u64(name: &str) -> Option<u64> {
    let data = sysctl_bytes(name)?;
    match data.len() {
        8 => {
            let mut b = [0u8; 8];
            b.copy_from_slice(&data[..8]);
            Some(u64::from_ne_bytes(b))
        }
        4 => {
            let mut b = [0u8; 4];
            b.copy_from_slice(&data[..4]);
            Some(u32::from_ne_bytes(b) as u64)
        }
        _ => None,
    }
}

pub(crate) fn read_os_info() -> OsInfo {
    let mut pretty = b"macOS".to_vec();
    if let Some(version) = sysctl_string("kern.osproductversion") {
        if !version.is_empty() {
            pretty.push(b' ');
            pretty.extend_from_slice(&version);
        }
    }
    OsInfo {
        id: b"macos".to_vec(),
        pretty,
        ansi: b"36".to_vec(),
    }
}

pub(crate) fn read_host() -> Option<Vec<u8>> {
    sysctl_string("hw.model")
}

pub(crate) fn read_board() -> Option<Vec<u8>> {
    None
}

pub(crate) fn read_bios() -> Option<Vec<u8>> {
    None
}

pub(crate) fn read_kernel() -> Option<Vec<u8>> {
    let mut release = sysctl_string("kern.osrelease")?;
    release.push(b' ');
    release.extend_from_slice(std::env::consts::ARCH.as_bytes());
    Some(release)
}

pub(crate) fn read_init() -> Option<Vec<u8>> {
    Some(b"launchd".to_vec())
}

pub(crate) fn read_uptime() -> Option<u64> {
    let data = sysctl_bytes("kern.boottime")?;
    if data.len() < 8 {
        return None;
    }
    let mut boot = [0u8; 8];
    boot.copy_from_slice(&data[..8]);
    let boot = i64::from_ne_bytes(boot);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    if boot <= 0 || now < boot {
        return None;
    }
    Some((now - boot) as u64)
}

pub(crate) fn read_load() -> Option<Vec<u8>> {
    let mut loads = [0f64; 3];
    let rc = unsafe { getloadavg(loads.as_mut_ptr(), 3) };
    if rc < 3 {
        return None;
    }
    Some(format!("{:.2} {:.2} {:.2}", loads[0], loads[1], loads[2]).into_bytes())
}

pub(crate) fn count_processes() -> Option<u64> {
    let bytes = unsafe { proc_listpids(1, 0, std::ptr::null_mut(), 0) };
    if bytes <= 0 {
        return None;
    }
    Some((bytes as u64) / 4)
}

pub(crate) fn read_packages() -> Option<Vec<u8>> {
    let mut parts: Vec<Vec<u8>> = Vec::new();

    let mut brew = 0u64;
    for path in ["/opt/homebrew/Cellar", "/usr/local/Cellar"] {
        if let Some(count) = count_subdirs(Path::new(path)) {
            brew += count;
        }
    }
    push_package(&mut parts, brew, "brew");

    let mut casks = 0u64;
    for path in ["/opt/homebrew/Caskroom", "/usr/local/Caskroom"] {
        if let Some(count) = count_subdirs(Path::new(path)) {
            casks += count;
        }
    }
    push_package(&mut parts, casks, "cask");

    if let Some(count) = count_subdirs(Path::new("/opt/local/var/macports/software")) {
        push_package(&mut parts, count, "macports");
    }

    if parts.is_empty() {
        return None;
    }
    Some(join_bytes(&parts, b", "))
}

pub(crate) fn read_shell() -> Option<Vec<u8>> {
    let shell = env_value("SHELL")?;
    Some(basename(&shell).to_vec())
}

pub(crate) fn read_desktop() -> Option<Vec<u8>> {
    Some(b"Aqua".to_vec())
}

pub(crate) fn read_session() -> Option<Vec<u8>> {
    Some(b"Quartz".to_vec())
}

pub(crate) fn detect_terminal() -> Option<Vec<u8>> {
    env_value("TERM_PROGRAM")
}

pub(crate) fn read_locale() -> Option<Vec<u8>> {
    env_value("LC_ALL").or_else(|| env_value("LANG"))
}

pub(crate) fn read_timezone() -> Option<Vec<u8>> {
    if let Some(target) = read_link(Path::new("/etc/localtime")) {
        let prefixes: [&[u8]; 4] = [
            b"/usr/share/zoneinfo/",
            b"../usr/share/zoneinfo/",
            b"/usr/lib/zoneinfo/",
            b"/var/db/timezone/zoneinfo/",
        ];
        for prefix in prefixes {
            if target.starts_with(prefix) {
                return Some(target[prefix.len()..].to_vec());
            }
        }
    }
    env_value("TZ")
}

pub(crate) fn read_display() -> Option<Vec<u8>> {
    let id = unsafe { CGMainDisplayID() };
    let width = unsafe { CGDisplayPixelsWide(id) };
    let height = unsafe { CGDisplayPixelsHigh(id) };
    if width == 0 || height == 0 {
        return None;
    }
    Some(format!("{width}x{height}").into_bytes())
}

pub(crate) fn read_cpu_info() -> CpuInfo {
    let mut info = CpuInfo::new();
    let model =
        sysctl_string("machdep.cpu.brand_string").unwrap_or_else(|| b"Unknown CPU".to_vec());
    info.model = clean_cpu_model(model);
    info.threads = sysctl_u64("hw.ncpu").unwrap_or(0);
    info.physical = sysctl_u64("hw.physicalcpu").unwrap_or(info.threads);
    if info.physical == 0 || info.physical > info.threads {
        info.physical = info.threads;
    }
    if let Some(hz) = sysctl_u64("hw.cpufrequency_max") {
        info.max_khz = hz / 1000;
    }
    if let Some(hz) = sysctl_u64("hw.cpufrequency_min") {
        info.min_khz = hz / 1000;
    }
    if info.max_khz == 0 {
        if let Some(hz) = sysctl_u64("hw.cpufrequency") {
            info.max_khz = hz / 1000;
        }
    }
    info
}

pub(crate) fn read_caches() -> Option<Vec<u8>> {
    let entries: [(&str, &str); 4] = [
        ("hw.l1dcachesize", "L1d"),
        ("hw.l1icachesize", "L1i"),
        ("hw.l2cachesize", "L2"),
        ("hw.l3cachesize", "L3"),
    ];
    let mut parts: Vec<Vec<u8>> = Vec::new();
    for (name, label) in entries {
        if let Some(bytes) = sysctl_u64(name) {
            if bytes > 0 {
                parts.push(format!("{label} {}", human_size(bytes)).into_bytes());
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(join_bytes(&parts, b" \xc2\xb7 "))
}

pub(crate) fn cf_string_from_str(s: &str) -> Option<CfRef> {
    let c = CString::new(s).ok()?;
    let cf = unsafe { CFStringCreateWithCString(std::ptr::null_mut(), c.as_ptr(), CF_UTF8) };
    if cf.is_null() {
        None
    } else {
        Some(cf)
    }
}

pub(crate) fn cf_string_bytes(cf: CfRef) -> Option<Vec<u8>> {
    if cf.is_null() {
        return None;
    }
    let mut buf = [0i8; 256];
    let ok = unsafe { CFStringGetCString(cf, buf.as_mut_ptr(), buf.len() as isize, CF_UTF8) };
    if ok == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let bytes: Vec<u8> = buf[..len].iter().map(|&c| c as u8).collect();
    if bytes.is_empty() {
        None
    } else {
        Some(bytes)
    }
}

pub(crate) fn cf_data_bytes(cf: CfRef) -> Option<Vec<u8>> {
    if cf.is_null() {
        return None;
    }
    let ptr = unsafe { CFDataGetBytePtr(cf) };
    let len = unsafe { CFDataGetLength(cf) };
    if ptr.is_null() || len <= 0 {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    let mut bytes = slice.to_vec();
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    if bytes.is_empty() {
        None
    } else {
        Some(bytes)
    }
}

pub(crate) fn iokit_gpu_models(class_name: &str, require_display_class: bool) -> Vec<Vec<u8>> {
    let mut names: Vec<Vec<u8>> = Vec::new();
    let class = match CString::new(class_name) {
        Ok(c) => c,
        Err(_) => return names,
    };
    unsafe {
        let matching = IOServiceMatching(class.as_ptr());
        if matching.is_null() {
            return names;
        }
        let mut iterator: u32 = 0;
        if IOServiceGetMatchingServices(0, matching, &mut iterator) != 0 {
            return names;
        }
        let class_key = cf_string_from_str("class-code");
        let model_key = cf_string_from_str("model");
        if model_key.is_none() {
            if let Some(k) = class_key {
                CFRelease(k);
            }
            IOObjectRelease(iterator);
            return names;
        }
        let model_key = model_key.unwrap();
        loop {
            let entry = IOIteratorNext(iterator);
            if entry == 0 {
                break;
            }
            let mut is_display = !require_display_class;
            if require_display_class {
                if let Some(key) = class_key {
                    let prop = IORegistryEntryCreateCFProperty(entry, key, std::ptr::null_mut(), 0);
                    if !prop.is_null() {
                        if CFGetTypeID(prop) == CFDataGetTypeID() {
                            if let Some(bytes) = cf_data_bytes(prop) {
                                if bytes.len() >= 3
                                    && (bytes[2] == 0x03 || bytes[3.min(bytes.len() - 1)] == 0x03)
                                {
                                    is_display = true;
                                }
                            }
                        }
                        CFRelease(prop);
                    }
                }
            }
            if is_display {
                let prop =
                    IORegistryEntryCreateCFProperty(entry, model_key, std::ptr::null_mut(), 0);
                if !prop.is_null() {
                    let tid = CFGetTypeID(prop);
                    let bytes = if tid == CFStringGetTypeID() {
                        cf_string_bytes(prop)
                    } else if tid == CFDataGetTypeID() {
                        cf_data_bytes(prop)
                    } else {
                        None
                    };
                    if let Some(b) = bytes {
                        let trimmed = trim(&b).to_vec();
                        if !trimmed.is_empty()
                            && names.len() < 8
                            && !names.iter().any(|n| n == &trimmed)
                        {
                            names.push(trimmed);
                        }
                    }
                    CFRelease(prop);
                }
            }
            IOObjectRelease(entry);
        }
        if let Some(k) = class_key {
            CFRelease(k);
        }
        CFRelease(model_key);
        IOObjectRelease(iterator);
    }
    names
}

pub(crate) fn read_gpu_names() -> Option<Vec<u8>> {
    let mut names = iokit_gpu_models("IOPCIDevice", true);
    if names.is_empty() {
        names = iokit_gpu_models("IOAccelerator", false);
    }
    if names.is_empty() {
        if let Some(cpu) = sysctl_string("machdep.cpu.brand_string") {
            if cpu.starts_with(b"Apple") {
                names.push(cpu);
            }
        }
    }
    if names.is_empty() {
        return None;
    }
    Some(join_bytes(&names, b", "))
}

pub(crate) fn read_mem_info() -> Option<MemInfo> {
    let total = sysctl_u64("hw.memsize")?;
    let page_size = sysctl_u64("hw.pagesize").unwrap_or(4096);

    #[repr(C, align(8))]
    struct Aligned([u8; 256]);
    let mut stats = Aligned([0u8; 256]);
    let mut count: u32 = 44;
    let kr = unsafe {
        host_statistics64(
            mach_host_self(),
            4,
            stats.0.as_mut_ptr() as *mut c_int,
            &mut count,
        )
    };
    let (free, inactive) = if kr == 0 {
        let free = u32::from_ne_bytes([stats.0[0], stats.0[1], stats.0[2], stats.0[3]]) as u64;
        let inactive =
            u32::from_ne_bytes([stats.0[8], stats.0[9], stats.0[10], stats.0[11]]) as u64;
        (free, inactive)
    } else {
        (0, 0)
    };
    let available = ((free + inactive) * page_size).min(total);

    let mut swap_total = 0u64;
    let mut swap_free = 0u64;
    if let Some(data) = sysctl_bytes("vm.swapusage") {
        if data.len() >= 16 {
            let mut t = [0u8; 8];
            t.copy_from_slice(&data[0..8]);
            swap_total = u64::from_ne_bytes(t);
            let mut a = [0u8; 8];
            a.copy_from_slice(&data[8..16]);
            swap_free = u64::from_ne_bytes(a).min(swap_total);
        }
    }

    Some(MemInfo {
        total,
        available,
        swap_total,
        swap_free,
    })
}

pub(crate) fn read_disk_usage(path: &[u8]) -> Option<DiskUsage> {
    let mut c_path = path.to_vec();
    c_path.push(0);
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statfs(c_path.as_ptr() as *const c_char, &mut st) };
    if rc != 0 {
        return None;
    }
    let block_size = if st.f_bsize > 0 { st.f_bsize as u64 } else { 0 };
    if block_size == 0 {
        return None;
    }
    Some(DiskUsage {
        used: st.f_blocks.saturating_sub(st.f_bfree) * block_size,
        free: st.f_bavail * block_size,
        total: st.f_blocks * block_size,
    })
}

pub(crate) fn read_fs_type(path: &[u8]) -> Option<Vec<u8>> {
    let mut c_path = path.to_vec();
    c_path.push(0);
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statfs(c_path.as_ptr() as *const c_char, &mut st) };
    if rc != 0 {
        return None;
    }
    let name: Vec<u8> = st
        .f_fstypename
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

pub(crate) fn disk_root() -> Vec<u8> {
    b"/".to_vec()
}

pub(crate) fn read_network() -> Option<Vec<u8>> {
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut ifap) } != 0 {
        return None;
    }

    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut cur = ifap;
    while !cur.is_null() && parts.len() < 8 {
        let ifa = unsafe { &*cur };
        cur = ifa.ifa_next;
        if ifa.ifa_addr.is_null() {
            continue;
        }
        let family = unsafe { (*ifa.ifa_addr).sa_family } as i32;
        if family != libc::AF_INET {
            continue;
        }
        let flags = ifa.ifa_flags as u32;
        if flags & libc::IFF_UP as u32 == 0 || flags & libc::IFF_LOOPBACK as u32 != 0 {
            continue;
        }
        let name = unsafe { CStr::from_ptr(ifa.ifa_name) }.to_bytes().to_vec();
        if name == b"lo0" || name.is_empty() {
            continue;
        }
        let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
        let octets = sin.sin_addr.s_addr.to_ne_bytes();
        let mut part = name;
        part.push(b' ');
        part.extend_from_slice(
            format!("{}.{}.{}.{}", octets[0], octets[1], octets[2], octets[3]).as_bytes(),
        );
        parts.push(part);
    }
    unsafe {
        libc::freeifaddrs(ifap);
    }

    if parts.is_empty() {
        return None;
    }
    Some(join_bytes(&parts, b", "))
}

pub(crate) fn cf_dict_i32(dict: CfRef, key: &str) -> Option<i32> {
    unsafe {
        let cf_key = cf_string_from_str(key)?;
        let value = CFDictionaryGetValue(dict, cf_key);
        let result = if value.is_null() || CFGetTypeID(value) != CFNumberGetTypeID() {
            None
        } else {
            let mut out: i32 = 0;
            let ok = CFNumberGetValue(
                value,
                KCF_NUMBER_SINT32,
                &mut out as *mut i32 as *mut c_void,
            );
            if ok != 0 {
                Some(out)
            } else {
                None
            }
        };
        CFRelease(cf_key);
        result
    }
}

pub(crate) fn cf_dict_bool(dict: CfRef, key: &str) -> Option<bool> {
    unsafe {
        let cf_key = cf_string_from_str(key)?;
        let value = CFDictionaryGetValue(dict, cf_key);
        let result = if value.is_null() || CFGetTypeID(value) != CFBooleanGetTypeID() {
            None
        } else {
            Some(CFBooleanGetValue(value) != 0)
        };
        CFRelease(cf_key);
        result
    }
}

pub(crate) fn read_battery() -> Option<Vec<u8>> {
    unsafe {
        let blob = IOPSCopyPowerSourcesInfo();
        if blob.is_null() {
            return None;
        }
        let list = IOPSCopyPowerSourcesList(blob);
        if list.is_null() {
            CFRelease(blob);
            return None;
        }
        let count = CFArrayGetCount(list);
        let mut parts: Vec<Vec<u8>> = Vec::new();
        let mut i: isize = 0;
        while i < count && parts.len() < 4 {
            let ps = CFArrayGetValueAtIndex(list, i);
            i += 1;
            if ps.is_null() {
                continue;
            }
            let desc = IOPSGetPowerSourceDescription(blob, ps);
            if desc.is_null() {
                continue;
            }
            let current = cf_dict_i32(desc, "Current Capacity");
            let max = cf_dict_i32(desc, "Max Capacity");
            let charging = cf_dict_bool(desc, "Is Charging").unwrap_or(false);
            let charged = cf_dict_bool(desc, "Is Charged").unwrap_or(false);
            let status: &[u8] = if charging {
                b"Charging"
            } else if charged {
                b"Charged"
            } else {
                b"Discharging"
            };
            let pct = match (current, max) {
                (Some(c), Some(m)) if m > 0 => Some((c * 100 / m).clamp(0, 100)),
                (Some(c), _) if (0..=100).contains(&c) => Some(c),
                _ => None,
            };
            if let Some(pct) = pct {
                let mut out = format!("{pct}%").into_bytes();
                out.extend_from_slice(b" (");
                out.extend_from_slice(status);
                out.push(b')');
                parts.push(out);
            } else {
                parts.push(status.to_vec());
            }
        }
        CFRelease(list);
        CFRelease(blob);
        if parts.is_empty() {
            None
        } else {
            Some(join_bytes(&parts, b", "))
        }
    }
}

pub(crate) fn read_temperature() -> Option<Vec<u8>> {
    None
}

pub(crate) fn is_raspberry_pi_os(_id: &[u8]) -> bool {
    false
}

pub(crate) fn user_name() -> Option<Vec<u8>> {
    env_value("USER").or_else(|| env_value("LOGNAME"))
}

pub(crate) fn host_name() -> Option<Vec<u8>> {
    let mut buf = [0u8; 256];
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if rc != 0 {
        return None;
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    if len == 0 {
        None
    } else {
        Some(buf[..len].to_vec())
    }
}
