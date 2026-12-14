//! Windows system readers: Win32 API and the registry, no external crates.

use crate::*;
use std::io;
use std::os::raw::{c_char, c_void};
use std::path::Path;

type Handle = isize;
type Hkey = isize;
type Bool = i32;

const HKEY_LOCAL_MACHINE: Hkey = -2147483646isize; // 0x80000002 sign-extended
const KEY_READ: u32 = 0x20019;

const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
const STD_ERROR_HANDLE: u32 = (-12i32) as u32;

const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
const ENABLE_LINE_INPUT: u32 = 0x0002;
const ENABLE_ECHO_INPUT: u32 = 0x0004;
const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;
const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
const CP_UTF8: u32 = 65001;

#[link(name = "kernel32")]
extern "system" {
    fn GetStdHandle(n_std_handle: u32) -> Handle;
    fn GetConsoleMode(h_console_handle: Handle, lp_mode: *mut u32) -> Bool;
    fn SetConsoleMode(h_console_handle: Handle, dw_mode: u32) -> Bool;
    fn SetConsoleOutputCP(w_code_page_id: u32) -> Bool;
    fn SetConsoleCP(w_code_page_id: u32) -> Bool;
    fn WaitForSingleObject(h_handle: Handle, dw_milliseconds: u32) -> u32;
    fn GetTickCount64() -> u64;
    fn GetSystemPowerStatus(lp_status: *mut SystemPowerStatus) -> Bool;
    fn GetActiveProcessorCount(group_number: u16) -> u32;
    fn GetLogicalProcessorInformation(
        buffer: *mut LogicalProcessorInformation,
        return_length: *mut u32,
    ) -> Bool;
    fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> Bool;
    fn GetDiskFreeSpaceExW(
        lp_directory_name: *const u16,
        lp_free_bytes_available_to_caller: *mut u64,
        lp_total_number_of_bytes: *mut u64,
        lp_total_number_of_free_bytes: *mut u64,
    ) -> Bool;
    #[allow(clippy::too_many_arguments)]
    fn GetVolumeInformationW(
        lp_root_path_name: *const u16,
        lp_volume_name_buffer: *mut u16,
        n_volume_name_size: u32,
        lp_volume_serial_number: *mut u32,
        lp_maximum_component_length: *mut u32,
        lp_file_system_flags: *mut u32,
        lp_file_system_name_buffer: *mut u16,
        n_file_system_name_size: u32,
    ) -> Bool;
    fn GetUserDefaultLocaleName(lp_locale_name: *mut u16, cch_locale_name: i32) -> i32;
    fn GetDynamicTimeZoneInformation(p: *mut DynamicTimeZoneInformation) -> u32;
    fn GetSystemMetrics(n_index: i32) -> i32;
    fn K32EnumProcesses(lpid_process: *mut u32, cb: u32, lpcb_needed: *mut u32) -> Bool;
}

#[link(name = "user32")]
extern "system" {
    fn SetProcessDPIAware() -> Bool;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(
        hkey: Hkey,
        lp_sub_key: *const u16,
        ul_options: u32,
        sam_desired: u32,
        phk_result: *mut Hkey,
    ) -> i32;
    fn RegQueryValueExW(
        hkey: Hkey,
        lp_value_name: *const u16,
        lp_reserved: *mut u32,
        lp_type: *mut u32,
        lp_data: *mut u8,
        lpcb_data: *mut u32,
    ) -> i32;
    fn RegCloseKey(hkey: Hkey) -> i32;
    fn RegEnumKeyExW(
        hkey: Hkey,
        dw_index: u32,
        lp_name: *mut u16,
        lpcch_name: *mut u32,
        lp_reserved: *mut u32,
        lp_class: *mut u16,
        lpcch_class: *mut u32,
        lpft_last_write_time: *mut c_void,
    ) -> i32;
}

#[link(name = "ntdll")]
extern "system" {
    fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
}

#[link(name = "iphlpapi")]
extern "system" {
    fn GetAdaptersInfo(adapter_info: *mut IpAdapterInfo, size_pointer: *mut u32) -> u32;
}

#[repr(C)]
pub(crate) struct SystemPowerStatus {
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
    system_status_flag: u8,
    battery_life_time: u32,
    battery_full_life_time: u32,
}

#[repr(C)]
pub(crate) struct MemoryStatusEx {
    length: u32,
    memory_load: u32,
    total_phys: u64,
    avail_phys: u64,
    total_page_file: u64,
    avail_page_file: u64,
    total_virtual: u64,
    avail_virtual: u64,
    avail_extended_virtual: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct CacheDescriptor {
    level: u8,
    associativity: u8,
    line_size: u16,
    size: u32,
    cache_type: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
union LogicalProcessorUnion {
    cache: CacheDescriptor,
    reserved: [u64; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct LogicalProcessorInformation {
    processor_mask: usize,
    relationship: u32,
    union: LogicalProcessorUnion,
}

#[repr(C)]
pub(crate) struct OsVersionInfoW {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform_id: u32,
    csd_version: [u16; 128],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct SystemTimeW {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[repr(C)]
pub(crate) struct DynamicTimeZoneInformation {
    bias: i32,
    standard_name: [u16; 32],
    standard_date: SystemTimeW,
    standard_bias: i32,
    daylight_name: [u16; 32],
    daylight_date: SystemTimeW,
    daylight_bias: i32,
    time_zone_key_name: [u16; 128],
    dynamic_daylight_time_disabled: u8,
}

#[repr(C)]
pub(crate) struct IpAddrString {
    next: *mut IpAddrString,
    ip_address: [c_char; 16],
}

#[repr(C)]
pub(crate) struct IpAdapterInfo {
    next: *mut IpAdapterInfo,
    combo_index: u32,
    adapter_name: [c_char; 260],
    description: [c_char; 132],
    address_length: u32,
    address: [u8; 8],
    index: u32,
    type_: u32,
    dhcp_enabled: u32,
    current_ip_address: *mut IpAddrString,
    ip_address_list: IpAddrString,
    gateway_list: IpAddrString,
    dhcp_server: IpAddrString,
    have_wins: i32,
    primary_wins_server: IpAddrString,
    secondary_wins_server: IpAddrString,
    lease_obtained: i64,
    lease_expires: i64,
}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn utf16_to_bytes(units: &[u16]) -> Vec<u8> {
    let len = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..len]).into_bytes()
}

pub(crate) fn reg_open(subkey: &str) -> Option<Hkey> {
    let sub = wide(subkey);
    let mut hk: Hkey = 0;
    let rc = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, sub.as_ptr(), 0, KEY_READ, &mut hk) };
    if rc == 0 {
        Some(hk)
    } else {
        None
    }
}

pub(crate) fn reg_query_raw(hk: Hkey, name: &str) -> Option<(u32, Vec<u8>)> {
    let wname = wide(name);
    let mut typ: u32 = 0;
    let mut len: u32 = 0;
    let rc = unsafe {
        RegQueryValueExW(
            hk,
            wname.as_ptr(),
            std::ptr::null_mut(),
            &mut typ,
            std::ptr::null_mut(),
            &mut len,
        )
    };
    if rc != 0 || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    let rc = unsafe {
        RegQueryValueExW(
            hk,
            wname.as_ptr(),
            std::ptr::null_mut(),
            &mut typ,
            buf.as_mut_ptr(),
            &mut len,
        )
    };
    if rc != 0 {
        return None;
    }
    buf.truncate(len as usize);
    Some((typ, buf))
}

pub(crate) fn reg_string(hk: Hkey, name: &str) -> Option<Vec<u8>> {
    let (typ, buf) = reg_query_raw(hk, name)?;
    if typ != 1 && typ != 2 {
        return None;
    }
    let units: Vec<u16> = buf
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let s = String::from_utf16_lossy(&units);
    let trimmed = s.trim_end_matches('\0');
    let bytes = trim(trimmed.as_bytes()).to_vec();
    if bytes.is_empty() {
        None
    } else {
        Some(bytes)
    }
}

pub(crate) fn reg_u32(hk: Hkey, name: &str) -> Option<u32> {
    let (typ, buf) = reg_query_raw(hk, name)?;
    if typ == 4 && buf.len() >= 4 {
        let mut b = [0u8; 4];
        b.copy_from_slice(&buf[..4]);
        Some(u32::from_le_bytes(b))
    } else {
        None
    }
}

pub(crate) fn read_os_info() -> OsInfo {
    let mut pretty = b"Windows".to_vec();
    let mut is_win11 = false;
    if let Some(hk) = reg_open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion") {
        let build = reg_string(hk, "CurrentBuildNumber")
            .and_then(|b| parse_u64(&b))
            .or_else(|| reg_u32(hk, "CurrentBuildNumber").map(|v| v as u64))
            .unwrap_or(0);
        if build >= 22000 {
            is_win11 = true;
        }
        if let Some(mut product) = reg_string(hk, "ProductName") {
            if is_win11 && product.starts_with(b"Windows 10") && product.len() >= 10 {
                product[..10].copy_from_slice(b"Windows 11");
            }
            pretty = product;
        } else if is_win11 {
            pretty = b"Windows 11".to_vec();
        }
        if let Some(version) =
            reg_string(hk, "DisplayVersion").or_else(|| reg_string(hk, "ReleaseId"))
        {
            pretty.push(b' ');
            pretty.extend_from_slice(&version);
        }
        unsafe {
            RegCloseKey(hk);
        }
    }
    OsInfo {
        id: b"windows".to_vec(),
        pretty,
        ansi: b"34".to_vec(),
    }
}

pub(crate) fn read_host() -> Option<Vec<u8>> {
    let hk = reg_open(r"HARDWARE\DESCRIPTION\System\BIOS")?;
    let vendor = reg_string(hk, "SystemManufacturer");
    let product = reg_string(hk, "SystemProductName");
    unsafe {
        RegCloseKey(hk);
    }
    combine_names(vendor.as_deref(), product.as_deref())
}

pub(crate) fn read_board() -> Option<Vec<u8>> {
    let hk = reg_open(r"HARDWARE\DESCRIPTION\System\BIOS")?;
    let vendor = reg_string(hk, "BaseBoardManufacturer");
    let product = reg_string(hk, "BaseBoardProduct");
    unsafe {
        RegCloseKey(hk);
    }
    combine_names(vendor.as_deref(), product.as_deref())
}

pub(crate) fn read_bios() -> Option<Vec<u8>> {
    let hk = reg_open(r"HARDWARE\DESCRIPTION\System\BIOS")?;
    let version = reg_string(hk, "BIOSVersion");
    let date = reg_string(hk, "BIOSReleaseDate");
    unsafe {
        RegCloseKey(hk);
    }
    format_bios(version, date)
}

pub(crate) fn read_kernel() -> Option<Vec<u8>> {
    let mut info: OsVersionInfoW = unsafe { std::mem::zeroed() };
    info.size = std::mem::size_of::<OsVersionInfoW>() as u32;
    let status = unsafe { RtlGetVersion(&mut info) };
    if status != 0 {
        return None;
    }
    let mut out = format!("{}.{}.{} ", info.major, info.minor, info.build).into_bytes();
    out.extend_from_slice(std::env::consts::ARCH.as_bytes());
    Some(out)
}

pub(crate) fn read_init() -> Option<Vec<u8>> {
    None
}

pub(crate) fn read_uptime() -> Option<u64> {
    Some(unsafe { GetTickCount64() } / 1000)
}

pub(crate) fn read_load() -> Option<Vec<u8>> {
    None
}

pub(crate) fn count_processes() -> Option<u64> {
    let mut capacity: usize = 1024;
    for _ in 0..3 {
        let mut pids = vec![0u32; capacity];
        let mut needed: u32 = 0;
        let bytes = (pids.len() * std::mem::size_of::<u32>()) as u32;
        let ok = unsafe { K32EnumProcesses(pids.as_mut_ptr(), bytes, &mut needed) };
        if ok == 0 {
            return None;
        }
        if needed < bytes {
            return Some((needed / 4) as u64);
        }
        capacity = (needed as usize / 4) + 64;
    }
    None
}

pub(crate) fn read_packages() -> Option<Vec<u8>> {
    let mut parts: Vec<Vec<u8>> = Vec::new();

    let mut scoop = 0u64;
    if let Some(home) = env_value("USERPROFILE") {
        let path = std::path::PathBuf::from(String::from_utf8_lossy(&home).into_owned())
            .join("scoop")
            .join("apps");
        if let Some(count) = count_subdirs(&path) {
            scoop = count;
        }
    }
    push_package(&mut parts, scoop, "scoop");

    let mut choco = 0u64;
    if let Some(count) = count_subdirs(Path::new(r"C:\ProgramData\chocolatey\lib")) {
        choco = count;
    }
    push_package(&mut parts, choco, "choco");

    let mut winget = 0u64;
    if let Some(local) = env_value("LOCALAPPDATA") {
        let path = std::path::PathBuf::from(String::from_utf8_lossy(&local).into_owned())
            .join("Microsoft")
            .join("WinGet")
            .join("Packages");
        if let Some(count) = count_subdirs(&path) {
            winget = count;
        }
    }
    push_package(&mut parts, winget, "winget");

    if parts.is_empty() {
        return None;
    }
    Some(join_bytes(&parts, b", "))
}

pub(crate) fn read_shell() -> Option<Vec<u8>> {
    if let Some(shell) = env_value("SHELL") {
        return Some(basename(&shell).to_vec());
    }
    if let Some(mod_path) = env_value("PSModulePath") {
        if find_subslice(&mod_path, b"PowerShell\\7").is_some()
            || find_subslice(&mod_path, b"PowerShell/7").is_some()
        {
            return Some(b"pwsh.exe".to_vec());
        }
        return Some(b"powershell.exe".to_vec());
    }
    if let Some(comspec) = env_value("COMSPEC") {
        return Some(basename(&comspec).to_vec());
    }
    None
}

pub(crate) fn read_desktop() -> Option<Vec<u8>> {
    Some(b"Explorer".to_vec())
}

pub(crate) fn read_session() -> Option<Vec<u8>> {
    Some(env_value("SESSIONNAME").unwrap_or_else(|| b"Console".to_vec()))
}

pub(crate) fn detect_terminal() -> Option<Vec<u8>> {
    if env_value("WT_SESSION").is_some() {
        return Some(b"Windows Terminal".to_vec());
    }
    env_value("TERM_PROGRAM")
}

pub(crate) fn read_locale() -> Option<Vec<u8>> {
    let mut buf = [0u16; 85];
    let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if n > 0 {
        let bytes = utf16_to_bytes(&buf[..n as usize]);
        if !bytes.is_empty() {
            return Some(bytes);
        }
    }
    env_value("LC_ALL").or_else(|| env_value("LANG"))
}

pub(crate) fn read_timezone() -> Option<Vec<u8>> {
    let mut tz: DynamicTimeZoneInformation = unsafe { std::mem::zeroed() };
    let rc = unsafe { GetDynamicTimeZoneInformation(&mut tz) };
    if rc != 0xFFFF_FFFF {
        let key = utf16_to_bytes(&tz.time_zone_key_name);
        if !key.is_empty() {
            return Some(key);
        }
        let standard = utf16_to_bytes(&tz.standard_name);
        if !standard.is_empty() {
            return Some(standard);
        }
    }
    env_value("TZ")
}

pub(crate) fn read_display() -> Option<Vec<u8>> {
    unsafe {
        SetProcessDPIAware();
        let width = GetSystemMetrics(0);
        let height = GetSystemMetrics(1);
        if width <= 0 || height <= 0 {
            return None;
        }
        Some(format!("{width}x{height}").into_bytes())
    }
}

pub(crate) fn lpi_entries() -> Vec<LogicalProcessorInformation> {
    let mut len: u32 = 0;
    unsafe {
        GetLogicalProcessorInformation(std::ptr::null_mut(), &mut len);
    }
    if len == 0 {
        return Vec::new();
    }
    let size = std::mem::size_of::<LogicalProcessorInformation>();
    let count = (len as usize) / size;
    if count == 0 {
        return Vec::new();
    }
    let zero = LogicalProcessorInformation {
        processor_mask: 0,
        relationship: 0,
        union: LogicalProcessorUnion { reserved: [0, 0] },
    };
    let mut buf = vec![zero; count];
    let ok = unsafe { GetLogicalProcessorInformation(buf.as_mut_ptr(), &mut len) };
    if ok == 0 {
        return Vec::new();
    }
    let actual = (len as usize) / size;
    buf.truncate(actual.min(count));
    buf
}

pub(crate) fn read_cpu_info() -> CpuInfo {
    let mut info = CpuInfo::new();
    if let Some(hk) = reg_open(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") {
        if let Some(name) = reg_string(hk, "ProcessorNameString") {
            info.model = clean_cpu_model(name);
        }
        if let Some(mhz) = reg_u32(hk, "~MHz") {
            info.max_khz = mhz as u64 * 1000;
        }
        unsafe {
            RegCloseKey(hk);
        }
    }
    info.threads = unsafe { GetActiveProcessorCount(0xFFFF) } as u64;
    if info.threads == 0 {
        if let Some(n) = env_value("NUMBER_OF_PROCESSORS").and_then(|v| parse_u64(&v)) {
            info.threads = n;
        }
    }
    let mut physical = 0u64;
    for item in lpi_entries() {
        if item.relationship == 0 {
            physical += 1;
        }
    }
    info.physical = if physical > 0 && physical <= info.threads {
        physical
    } else {
        info.threads
    };
    info
}

pub(crate) fn read_caches() -> Option<Vec<u8>> {
    let mut seen: Vec<(u8, u32, u32)> = Vec::new();
    let mut entries: Vec<(u8, u8, u32, u32)> = Vec::new(); // level, rank, size, type
    for item in lpi_entries() {
        if item.relationship != 2 {
            continue;
        }
        let cache = unsafe { item.union.cache };
        if cache.level == 0 || cache.size == 0 {
            continue;
        }
        let key = (cache.level, cache.cache_type, cache.size);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let rank = match cache.cache_type {
            2 => 0, // Data
            1 => 1, // Instruction
            _ => 2, // Unified / other
        };
        entries.push((cache.level, rank, cache.size, cache.cache_type));
    }
    entries.sort_by_key(|&(level, rank, size, _)| (level, rank, size));
    let mut parts: Vec<Vec<u8>> = Vec::new();
    for (level, _rank, size, cache_type) in entries {
        let suffix: &str = match cache_type {
            1 => "i",
            2 => "d",
            _ => "",
        };
        parts.push(format!("L{level}{suffix} {}", human_size(size as u64)).into_bytes());
    }
    if parts.is_empty() {
        return None;
    }
    Some(join_bytes(&parts, b" \xc2\xb7 "))
}

pub(crate) fn read_gpu_names() -> Option<Vec<u8>> {
    const DISPLAY_CLASS: &str =
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
    let hk = reg_open(DISPLAY_CLASS)?;
    let mut names: Vec<Vec<u8>> = Vec::new();
    let mut index: u32 = 0;
    loop {
        let mut name_buf = [0u16; 256];
        let mut name_len = name_buf.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                hk,
                index,
                name_buf.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if rc != 0 {
            break;
        }
        index += 1;
        let key_name: String = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        if key_name.is_empty() || !key_name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let sub = format!(r"{DISPLAY_CLASS}\{key_name}");
        if let Some(sub_hk) = reg_open(&sub) {
            if let Some(desc) = reg_string(sub_hk, "DriverDesc") {
                if names.len() < 8 && !names.iter().any(|n| n == &desc) {
                    names.push(desc);
                }
            }
            unsafe {
                RegCloseKey(sub_hk);
            }
        }
    }
    unsafe {
        RegCloseKey(hk);
    }
    if names.is_empty() {
        return None;
    }
    Some(join_bytes(&names, b", "))
}

pub(crate) fn read_mem_info() -> Option<MemInfo> {
    let mut status: MemoryStatusEx = unsafe { std::mem::zeroed() };
    status.length = std::mem::size_of::<MemoryStatusEx>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    if ok == 0 {
        return None;
    }
    let total = status.total_phys;
    let available = status.avail_phys.min(total);
    let swap_total = status.total_page_file.saturating_sub(status.total_phys);
    let swap_free = status
        .avail_page_file
        .saturating_sub(status.avail_phys)
        .min(swap_total);
    Some(MemInfo {
        total,
        available,
        swap_total,
        swap_free,
    })
}

pub(crate) fn disk_root() -> Vec<u8> {
    let mut drive = env_value("SystemDrive").unwrap_or_else(|| b"C:".to_vec());
    if !drive.ends_with(b"\\") {
        drive.push(b'\\');
    }
    drive
}

pub(crate) fn read_disk_usage(path: &[u8]) -> Option<DiskUsage> {
    let path_str = String::from_utf8_lossy(path);
    let wpath = wide(path_str.as_ref());
    let mut free_available: u64 = 0;
    let mut total: u64 = 0;
    let mut total_free: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wpath.as_ptr(),
            &mut free_available,
            &mut total,
            &mut total_free,
        )
    };
    if ok == 0 || total == 0 {
        return None;
    }
    Some(DiskUsage {
        used: total.saturating_sub(total_free),
        free: free_available,
        total,
    })
}

pub(crate) fn read_fs_type(path: &[u8]) -> Option<Vec<u8>> {
    let path_str = String::from_utf8_lossy(path);
    let wpath = wide(path_str.as_ref());
    let mut fs_name = [0u16; 128];
    let ok = unsafe {
        GetVolumeInformationW(
            wpath.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs_name.as_mut_ptr(),
            fs_name.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    let bytes = utf16_to_bytes(&fs_name);
    if bytes.is_empty() {
        None
    } else {
        Some(bytes)
    }
}

pub(crate) fn read_network() -> Option<Vec<u8>> {
    let mut size: u32 = 0;
    let rc = unsafe { GetAdaptersInfo(std::ptr::null_mut(), &mut size) };
    if rc != 111 || size == 0 {
        return None;
    }
    let words = (size as usize).div_ceil(8).max(64);
    let mut buf: Vec<u64> = vec![0; words];
    let rc = unsafe { GetAdaptersInfo(buf.as_mut_ptr() as *mut IpAdapterInfo, &mut size) };
    if rc != 0 {
        return None;
    }
    let mut current = buf.as_ptr() as *const IpAdapterInfo;
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut guard = 0;
    while !current.is_null() && guard < 128 && parts.len() < 8 {
        guard += 1;
        let adapter = unsafe { &*current };
        current = adapter.next as *const IpAdapterInfo;
        let desc: Vec<u8> = adapter
            .description
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as u8)
            .collect();
        if desc.is_empty() {
            continue;
        }
        let lower = desc.to_ascii_lowercase();
        if find_subslice(&lower, b"loopback").is_some() {
            continue;
        }
        let ip: Vec<u8> = adapter
            .ip_address_list
            .ip_address
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as u8)
            .collect();
        if ip.is_empty() || ip.as_slice() == b"0.0.0.0" || ip.starts_with(b"127.") {
            continue;
        }
        let mut part = desc;
        part.push(b' ');
        part.extend_from_slice(&ip);
        parts.push(part);
    }
    if parts.is_empty() {
        return None;
    }
    Some(join_bytes(&parts, b", "))
}

pub(crate) fn read_battery() -> Option<Vec<u8>> {
    let mut status: SystemPowerStatus = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetSystemPowerStatus(&mut status) };
    if ok == 0 {
        return None;
    }
    if status.battery_flag & 128 != 0 {
        return None;
    }
    let label: &[u8] = if status.battery_flag & 8 != 0 {
        b"Charging"
    } else if status.ac_line_status == 1 {
        b"Full"
    } else if status.battery_flag & 4 != 0 {
        b"Critical"
    } else {
        b"Discharging"
    };
    let mut out: Vec<u8> = Vec::new();
    if status.battery_life_percent != 255 {
        out.extend_from_slice(format!("{}%", status.battery_life_percent).as_bytes());
        out.extend_from_slice(b" (");
        out.extend_from_slice(label);
        out.push(b')');
    } else {
        out.extend_from_slice(label);
    }
    Some(out)
}

pub(crate) fn read_temperature() -> Option<Vec<u8>> {
    None
}

pub(crate) fn is_raspberry_pi_os(_id: &[u8]) -> bool {
    false
}

pub(crate) fn user_name() -> Option<Vec<u8>> {
    env_value("USERNAME").or_else(|| env_value("USER"))
}

pub(crate) fn host_name() -> Option<Vec<u8>> {
    env_value("COMPUTERNAME")
}

pub(crate) fn init() {
    unsafe {
        for std_id in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let handle = GetStdHandle(std_id);
            let mut mode: u32 = 0;
            if handle != -1 && GetConsoleMode(handle, &mut mode) != 0 {
                SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
                SetConsoleOutputCP(CP_UTF8);
            }
        }
        let stdin = GetStdHandle(STD_INPUT_HANDLE);
        let mut mode: u32 = 0;
        if stdin != -1 && GetConsoleMode(stdin, &mut mode) != 0 {
            SetConsoleCP(CP_UTF8);
        }
    }
}

pub(crate) struct RawMode {
    input: Handle,
    output: Handle,
    in_mode: u32,
    out_mode: u32,
}

pub(crate) fn setup_raw_enter() -> Option<RawMode> {
    unsafe {
        let input = GetStdHandle(STD_INPUT_HANDLE);
        let output = GetStdHandle(STD_OUTPUT_HANDLE);
        if input == -1 || output == -1 {
            return None;
        }
        let mut in_mode: u32 = 0;
        let mut out_mode: u32 = 0;
        if GetConsoleMode(input, &mut in_mode) == 0 {
            return None;
        }
        if GetConsoleMode(output, &mut out_mode) == 0 {
            return None;
        }
        let new_out = out_mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        let new_in = (in_mode & !(ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT))
            | ENABLE_VIRTUAL_TERMINAL_INPUT;
        if SetConsoleMode(output, new_out) == 0 {
            return None;
        }
        if SetConsoleMode(input, new_in) == 0 {
            return None;
        }
        Some(RawMode {
            input,
            output,
            in_mode,
            out_mode,
        })
    }
}

pub(crate) fn setup_raw_leave(mode: &RawMode) {
    unsafe {
        SetConsoleMode(mode.input, mode.in_mode);
        SetConsoleMode(mode.output, mode.out_mode);
    }
}

pub(crate) fn read_stdin(buf: &mut [u8]) -> Option<usize> {
    if buf.is_empty() {
        return Some(0);
    }
    let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let wait = unsafe { WaitForSingleObject(input, 100) };
    if wait == 258 {
        return Some(0); // WAIT_TIMEOUT, same as VMIN=0/VTIME=1 on Unix
    }
    if wait != 0 {
        return None;
    }
    use std::io::Read;
    let n = io::stdin().read(&mut buf[..1]).ok()?;
    if n == 0 {
        None
    } else {
        Some(n)
    }
}

pub(crate) fn io_error_name(err: &io::Error) -> String {
    match err.raw_os_error() {
        Some(2) | Some(3) => "FileNotFound".to_string(),
        Some(5) => "AccessDenied".to_string(),
        Some(17) | Some(80) | Some(183) => "PathAlreadyExists".to_string(),
        Some(19) => "ReadOnlyFileSystem".to_string(),
        Some(112) => "NoSpaceLeft".to_string(),
        Some(267) => "NotDir".to_string(),
        _ => format!("{:?}", err.kind()),
    }
}
