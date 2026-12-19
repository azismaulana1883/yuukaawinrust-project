//! Physical Drive & SMART Health Reader (NVMe, SATA SSD, SATA HDD).
use std::ffi::c_void;
use windows_sys::Win32::{
    Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
    System::{
        IO::DeviceIoControl,
        Ioctl::{
            IOCTL_DISK_GET_LENGTH_INFO, IOCTL_STORAGE_PREDICT_FAILURE, IOCTL_STORAGE_QUERY_PROPERTY,
            PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR, STORAGE_PREDICT_FAILURE, STORAGE_PROPERTY_QUERY,
            StorageDeviceProperty, StorageDeviceSeekPenaltyProperty,
        },
    },
};

const IOCTL_SMART_RCV_DRIVE_DATA: u32 = 0x0007_C088;
const STORAGE_DEVICE_PROTOCOL_SPECIFIC_PROPERTY: u32 = 49;
const PROTOCOL_TYPE_NVME: u32 = 3;
const NVME_DATA_TYPE_LOG_PAGE: u32 = 2;
const NVME_LOG_PAGE_HEALTH_INFO: u32 = 0x02;

#[derive(Clone, Debug)]
pub struct DiskHealth {
    pub index: u32,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub bus_type: String,
    pub kind: String,
    pub capacity_bytes: u64,
    pub health_pct: Option<u8>,
    pub temp_c: Option<i32>,
    pub power_on_hours: Option<u64>,
    pub unsafe_shutdowns: Option<u64>,
    pub media_errors: Option<u64>,
    pub reallocated_sectors: Option<u64>,
    pub pending_sectors: Option<u64>,
    pub data_written_gb: Option<u64>,
    pub status: String,
    pub admin_needed: bool,
}

#[repr(C)]
struct SeekPenaltyDesc {
    version: u32,
    size: u32,
    incurs_seek_penalty: u8,
}

#[repr(C)]
struct NvmeQuery {
    property_id: u32,
    query_type: u32,
    protocol_type: u32,
    data_type: u32,
    protocol_data_request_value: u32,
    protocol_data_request_sub_value: u32,
    protocol_data_offset: u32,
    protocol_data_length: u32,
    fixed_protocol_return_data: u32,
    protocol_data_request_sub_value2: u32,
    protocol_data_request_sub_value3: u32,
    protocol_data_request_sub_value4: u32,
    buffer: [u8; 512],
}

#[repr(C)]
struct SendCmdInParams {
    buffer_size: u32,
    features: u8,
    sector_count: u8,
    sector_number: u8,
    cyl_low: u8,
    cyl_high: u8,
    drive_head: u8,
    command: u8,
    reserved: u8,
    drive_number: u8,
    reserved2: [u8; 3],
    reserved3: [u32; 4],
    buffer: [u8; 1],
}

/// Scans `\\.\PhysicalDrive0..15` and returns health metrics for every detected drive.
pub fn scan_all_drives() -> Vec<DiskHealth> {
    let mut out = vec![];
    for idx in 0..16u32 {
        if let Some(d) = inspect_drive(idx) {
            out.push(d);
        }
    }
    out
}

fn open_drive(idx: u32, access: u32) -> Option<HANDLE> {
    let path: Vec<u16> = format!(r"\\.\PhysicalDrive{idx}").encode_utf16().chain(Some(0)).collect();
    let h = unsafe { CreateFileW(path.as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
    if h.is_null() || h == INVALID_HANDLE_VALUE { None } else { Some(h) }
}

fn inspect_drive(idx: u32) -> Option<DiskHealth> {
    let (h, admin_needed) = if let Some(h) = open_drive(idx, GENERIC_READ | GENERIC_WRITE) {
        (h, false)
    } else {
        let h = open_drive(idx, 0)?;
        (h, true)
    };

    let (model, serial, firmware, bus_id) = query_descriptor(h).unwrap_or_else(|| (format!("PhysicalDrive{idx}"), String::new(), String::new(), 0));
    let bus_type = bus_name(bus_id).to_string();
    let is_ssd = bus_id == 17 || query_seek_penalty(h) == Some(false);
    let kind = if bus_id == 17 {
        "NVMe SSD".into()
    } else if is_ssd {
        format!("{bus_type} SSD")
    } else {
        format!("{bus_type} HDD")
    };
    let capacity_bytes = query_capacity(h).unwrap_or(0);

    let mut health = DiskHealth {
        index: idx,
        model,
        serial,
        firmware,
        bus_type,
        kind,
        capacity_bytes,
        health_pct: None,
        temp_c: None,
        power_on_hours: None,
        unsafe_shutdowns: None,
        media_errors: None,
        reallocated_sectors: None,
        pending_sectors: None,
        data_written_gb: None,
        status: if admin_needed { "Basic Info (Run as Admin for SMART)".into() } else { "Healthy".into() },
        admin_needed,
    };

    if !admin_needed {
        if bus_id == 17 {
            read_nvme_health(h, &mut health);
        } else {
            read_sata_smart(h, idx, &mut health);
        }
    }

    unsafe { CloseHandle(h) };
    Some(health)
}

fn query_descriptor(h: HANDLE) -> Option<(String, String, String, u32)> {
    let query = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceProperty, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
    let mut buf = [0u8; 1024];
    let mut ret = 0u32;
    let ok = unsafe {
        DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, (&query as *const STORAGE_PROPERTY_QUERY).cast(), size_of::<STORAGE_PROPERTY_QUERY>() as u32, buf.as_mut_ptr().cast(), buf.len() as u32, &mut ret, std::ptr::null_mut())
    } != 0;
    if !ok || (ret as usize) < size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
        return None;
    }
    let desc = unsafe { &*(buf.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR) };
    let vendor = cstr_at(&buf, desc.VendorIdOffset as usize);
    let prod = cstr_at(&buf, desc.ProductIdOffset as usize);
    let model = [vendor, prod].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    let serial = cstr_at(&buf, desc.SerialNumberOffset as usize);
    let fw = cstr_at(&buf, desc.ProductRevisionOffset as usize);
    Some((if model.is_empty() { "Disk Drive".into() } else { model }, serial, fw, desc.BusType as u32))
}

fn cstr_at(buf: &[u8], off: usize) -> String {
    if off == 0 || off >= buf.len() {
        return String::new();
    }
    let end = buf[off..].iter().position(|&b| b == 0).map(|p| off + p).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[off..end]).trim().to_string()
}

fn query_seek_penalty(h: HANDLE) -> Option<bool> {
    let query = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceSeekPenaltyProperty, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
    let mut desc = SeekPenaltyDesc { version: 0, size: 0, incurs_seek_penalty: 0 };
    let mut ret = 0u32;
    let ok = unsafe {
        DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, (&query as *const STORAGE_PROPERTY_QUERY).cast(), size_of::<STORAGE_PROPERTY_QUERY>() as u32, (&mut desc as *mut SeekPenaltyDesc).cast::<c_void>(), size_of::<SeekPenaltyDesc>() as u32, &mut ret, std::ptr::null_mut())
    } != 0;
    ok.then_some(desc.incurs_seek_penalty != 0)
}

fn query_capacity(h: HANDLE) -> Option<u64> {
    let mut len = 0i64;
    let mut ret = 0u32;
    let ok = unsafe { DeviceIoControl(h, IOCTL_DISK_GET_LENGTH_INFO, std::ptr::null(), 0, (&mut len as *mut i64).cast(), 8, &mut ret, std::ptr::null_mut()) } != 0;
    ok.then_some(len.max(0) as u64)
}

fn read_nvme_health(h: HANDLE, health: &mut DiskHealth) {
    // STORAGE_PROTOCOL_SPECIFIC_DATA starts at offset 8 inside STORAGE_PROPERTY_QUERY(AdditionalParameters).
    let mut req = NvmeQuery {
        property_id: STORAGE_DEVICE_PROTOCOL_SPECIFIC_PROPERTY,
        query_type: PropertyStandardQuery as u32,
        protocol_type: PROTOCOL_TYPE_NVME,
        data_type: NVME_DATA_TYPE_LOG_PAGE,
        protocol_data_request_value: NVME_LOG_PAGE_HEALTH_INFO,
        protocol_data_request_sub_value: 0,
        protocol_data_offset: 40, // size of protocol_specific_data header
        protocol_data_length: 512,
        fixed_protocol_return_data: 0,
        protocol_data_request_sub_value2: 0,
        protocol_data_request_sub_value3: 0,
        protocol_data_request_sub_value4: 0,
        buffer: [0; 512],
    };
    let mut ret = 0u32;
    let total_sz = size_of::<NvmeQuery>() as u32;
    let ok = unsafe { DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, (&req as *const NvmeQuery).cast(), total_sz, (&mut req as *mut NvmeQuery).cast(), total_sz, &mut ret, std::ptr::null_mut()) } != 0;
    if !ok {
        return;
    }
    parse_nvme_log(&req.buffer, health);
}

/// Parses NVMe 512-byte SMART/Health Information Log (Log Page 0x02).
pub fn parse_nvme_log(log: &[u8], health: &mut DiskHealth) {
    if log.len() < 192 {
        return;
    }
    let crit = log[0];
    let temp_k = u16::from_le_bytes([log[1], log[2]]) as i32;
    if temp_k > 200 {
        health.temp_c = Some(temp_k - 273);
    }
    let used = log[5];
    health.health_pct = Some(100u8.saturating_sub(used));

    // Data Units Written: bytes 48..64 (1 unit = 512 * 1000 bytes).
    let du_written = u128::from_le_bytes(log[48..64].try_into().unwrap_or([0; 16]));
    health.data_written_gb = Some(((du_written * 512_000) / (1024 * 1024 * 1024)) as u64);

    let poh = u128::from_le_bytes(log[128..144].try_into().unwrap_or([0; 16]));
    health.power_on_hours = Some(poh as u64);

    let unsafe_sd = u128::from_le_bytes(log[144..160].try_into().unwrap_or([0; 16]));
    health.unsafe_shutdowns = Some(unsafe_sd as u64);

    let media_err = u128::from_le_bytes(log[160..176].try_into().unwrap_or([0; 16]));
    health.media_errors = Some(media_err as u64);

    if crit != 0 || media_err > 0 {
        health.status = "Warning".into();
    } else if health.health_pct.is_some_and(|p| p < 20) {
        health.status = "Low Health".into();
    } else {
        health.status = "Healthy".into();
    }
}

fn read_sata_smart(h: HANDLE, drive_idx: u32, health: &mut DiskHealth) {
    let mut pf = STORAGE_PREDICT_FAILURE { PredictFailure: 0, VendorSpecific: [0; 512] };
    let mut ret = 0u32;
    let pf_ok = unsafe { DeviceIoControl(h, IOCTL_STORAGE_PREDICT_FAILURE, std::ptr::null(), 0, (&mut pf as *mut STORAGE_PREDICT_FAILURE).cast(), size_of::<STORAGE_PREDICT_FAILURE>() as u32, &mut ret, std::ptr::null_mut()) } != 0;
    if pf_ok {
        parse_sata_smart_table(&pf.VendorSpecific, health);
        if pf.PredictFailure != 0 {
            health.status = "SMART Failure Predicted!".into();
            return;
        }
    }

    // Fallback via SMART_RCV_DRIVE_DATA if PredictFailure vendor bytes were empty.
    if health.temp_c.is_none() && health.power_on_hours.is_none() {
        let mut in_p: SendCmdInParams = unsafe { std::mem::zeroed() };
        in_p.buffer_size = 512;
        in_p.features = 0xD0; // READ_ATTRIBUTES
        in_p.sector_count = 1;
        in_p.sector_number = 1;
        in_p.cyl_low = 0x4F;
        in_p.cyl_high = 0xC2;
        in_p.drive_head = 0xA0 | ((drive_idx as u8 & 1) << 4);
        in_p.command = 0xB0; // SMART_CMD
        in_p.drive_number = drive_idx as u8;
        let mut out_buf = [0u8; 528];
        let ok = unsafe { DeviceIoControl(h, IOCTL_SMART_RCV_DRIVE_DATA, (&in_p as *const SendCmdInParams).cast(), size_of::<SendCmdInParams>() as u32, out_buf.as_mut_ptr().cast(), out_buf.len() as u32, &mut ret, std::ptr::null_mut()) } != 0;
        if ok && ret as usize >= 528 {
            parse_sata_smart_table(&out_buf[16..528], health);
        }
    }
}

/// Parses standard 512-byte ATA SMART attribute table (30 entries of 12 bytes starting at offset 2).
pub fn parse_sata_smart_table(data: &[u8], health: &mut DiskHealth) {
    if data.len() < 362 {
        return;
    }
    for i in 0..30 {
        let off = 2 + i * 12;
        let id = data[off];
        if id == 0 {
            continue;
        }
        let val = data[off + 3];
        let raw = u64::from_le_bytes([data[off + 5], data[off + 6], data[off + 7], data[off + 8], data[off + 9], data[off + 10], 0, 0]);
        match id {
            0x05 => health.reallocated_sectors = Some(raw & 0xFFFF),
            0x09 => health.power_on_hours = Some(raw & 0xFFFF_FFFF),
            0xBE | 0xC2 => {
                let t = (raw & 0xFF) as i32;
                if (1..=100).contains(&t) {
                    health.temp_c = Some(t);
                }
            }
            0xC5 => health.pending_sectors = Some(raw & 0xFFFF),
            0xE7 => health.health_pct = Some(val.min(100)),
            _ => {}
        }
    }
    if health.reallocated_sectors.is_some_and(|r| r > 0) || health.pending_sectors.is_some_and(|p| p > 0) {
        health.status = "Warning (Bad Sectors)".into();
    } else if health.health_pct.is_none() {
        health.health_pct = Some(100);
    }
}

fn bus_name(id: u32) -> &'static str {
    match id {
        3 => "ATA",
        7 => "USB",
        8 => "RAID",
        11 => "SATA",
        17 => "NVMe",
        _ => "Storage",
    }
}

pub fn format_capacity(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} TB", b / TB)
    } else {
        format!("{:.1} GB", b / GB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nvme_health_log() {
        let mut log = [0u8; 512];
        log[1] = 0x3C; // 316 K = 43 C
        log[2] = 0x01;
        log[5] = 4;    // 4% used -> 96% health
        log[128] = 120; // 120 power-on hours
        let mut h = DiskHealth {
            index: 0, model: "Test NVMe".into(), serial: "".into(), firmware: "".into(),
            bus_type: "NVMe".into(), kind: "NVMe SSD".into(), capacity_bytes: 512 << 30,
            health_pct: None, temp_c: None, power_on_hours: None, unsafe_shutdowns: None,
            media_errors: None, reallocated_sectors: None, pending_sectors: None, data_written_gb: None,
            status: "Healthy".into(), admin_needed: false,
        };
        parse_nvme_log(&log, &mut h);
        assert_eq!(h.temp_c, Some(43));
        assert_eq!(h.health_pct, Some(96));
        assert_eq!(h.power_on_hours, Some(120));
    }

    #[test]
    fn parses_sata_smart_attributes() {
        let mut tbl = [0u8; 512];
        // Entry 0: Temperature 0xC2 = 38 C
        tbl[2] = 0xC2;
        tbl[7] = 38;
        // Entry 1: Power-on hours 0x09 = 500
        tbl[14] = 0x09;
        tbl[19] = 0xF4;
        tbl[20] = 0x01;
        let mut h = DiskHealth {
            index: 1, model: "Test SATA".into(), serial: "".into(), firmware: "".into(),
            bus_type: "SATA".into(), kind: "SATA HDD".into(), capacity_bytes: 1 << 40,
            health_pct: None, temp_c: None, power_on_hours: None, unsafe_shutdowns: None,
            media_errors: None, reallocated_sectors: None, pending_sectors: None, data_written_gb: None,
            status: "Healthy".into(), admin_needed: false,
        };
        parse_sata_smart_table(&tbl, &mut h);
        assert_eq!(h.temp_c, Some(38));
        assert_eq!(h.power_on_hours, Some(500));
        assert_eq!(h.health_pct, Some(100));
    }
}
