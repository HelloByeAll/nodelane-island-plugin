//! Cancellable Win32 HID metadata, report descriptor verification, and OVERLAPPED I/O.

use std::{
    ffi::c_void,
    mem::size_of,
    sync::Arc,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::HumanInterfaceDevice::{
            HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_REPORT_TYPE, HIDP_VALUE_CAPS, HidD_FlushQueue,
            HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetManufacturerString,
            HidD_GetPreparsedData, HidD_GetProductString, HidD_SetNumInputBuffers, HidP_Feature,
            HidP_GetCaps, HidP_GetUsageValue, HidP_GetValueCaps, HidP_InitializeReportForID,
            HidP_Input, HidP_Output, PHIDP_PREPARSED_DATA,
        },
        Foundation::{
            CloseHandle, ERROR_IO_PENDING, ERROR_NO_MORE_FILES, GENERIC_READ, GENERIC_WRITE,
            HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
            ReadFile, WriteFile,
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
            Threading::WaitForMultipleObjects,
        },
        UI::Input::KeyboardAndMouse::GetAsyncKeyState,
    },
    core::{HRESULT, PCWSTR},
};

use crate::{apartment::Event, battery::Batch};

pub(crate) const HIDP_STATUS_SUCCESS: i32 = 0x0011_0000;
pub(crate) const IOCTL_HID_SET_FEATURE: u32 = 0x000B_0191;
const IOCTL_HID_SET_OUTPUT_REPORT: u32 = 0x000B_0195;
pub(crate) const IOCTL_HID_GET_FEATURE: u32 = 0x000B_0192;
pub(crate) const IOCTL_HID_GET_INPUT_REPORT: u32 = 0x000B_01A2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatteryReport {
    Input,
    Feature,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct StdField {
    pub report: BatteryReport,
    pub report_id: u8,
    pub page: u16,
    pub usage: u16,
    pub link: u16,
    pub min: i32,
    pub max: i32,
}

struct PreparsedInner(PHIDP_PREPARSED_DATA);

// SAFETY: Preparsed data is an immutable heap blob allocated by HidD_GetPreparsedData
// and freed once via HidD_FreePreparsedData when the last Arc reference drops.
unsafe impl Send for PreparsedInner {}
unsafe impl Sync for PreparsedInner {}

impl Drop for PreparsedInner {
    fn drop(&mut self) {
        // SAFETY: Allocated by HidD_GetPreparsedData and freed once here.
        let _ = unsafe { HidD_FreePreparsedData(self.0) };
    }
}

#[derive(Clone)]
pub(crate) struct Descriptor(Arc<PreparsedInner>);

impl Descriptor {
    pub fn new(handle: HANDLE) -> Option<Self> {
        let mut data = PHIDP_PREPARSED_DATA(0);
        // SAFETY: Only takes ownership when HidD_GetPreparsedData returns true.
        unsafe { HidD_GetPreparsedData(handle, &mut data) }
            .then_some(data)
            .map(|d| Self(Arc::new(PreparsedInner(d))))
    }

    pub fn raw(&self) -> PHIDP_PREPARSED_DATA {
        self.0.0
    }
}

struct RawHandle(HANDLE);

impl Drop for RawHandle {
    fn drop(&mut self) {
        // SAFETY: Owned Win32 HANDLE closed once on drop.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[derive(Clone)]
pub(crate) struct Collection {
    pub path: String,
    wide_path: Arc<[u16]>,
    pub vid: u16,
    pub pid: u16,
    pub version: u16,
    pub interface: Option<u8>,
    pub col: Option<u8>,
    pub usage_page: u16,
    pub usage: u16,
    pub input_len: usize,
    pub output_len: usize,
    pub feature_len: usize,
    pub number_input_value_caps: u16,
    pub number_input_button_caps: u16,
    pub number_output_value_caps: u16,
    pub number_output_button_caps: u16,
    pub number_feature_value_caps: u16,
    pub number_feature_button_caps: u16,
    pub product: String,
    pub manufacturer: String,
    pub standard: Vec<StdField>,
    preparsed: Descriptor,
}

impl std::fmt::Debug for Collection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Collection")
            .field("vid", &format_args!("{:04X}", self.vid))
            .field("pid", &format_args!("{:04X}", self.pid))
            .field("interface", &self.interface)
            .field("col", &self.col)
            .field("usage_page", &format_args!("{:04X}", self.usage_page))
            .field("usage", &format_args!("{:04X}", self.usage))
            .field("in", &self.input_len)
            .field("out", &self.output_len)
            .field("feat", &self.feature_len)
            .field("product", &self.product)
            .finish()
    }
}

pub(crate) fn parse_hex_marker(path: &str, marker: &str) -> Option<u8> {
    let lower = path.to_ascii_lowercase();
    let idx = lower.find(marker)?;
    let hex = lower.get(idx + marker.len()..idx + marker.len() + 2)?;
    u8::from_str_radix(hex, 16).ok()
}

pub(crate) fn bluetooth_hid_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.contains("bthledevice") || lower.contains("{00001124-") || lower.contains("{00001812-")
}

fn hid_string(handle: HANDLE, getter: unsafe fn(HANDLE, *mut c_void, u32) -> bool) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: Buffer is writable and sized in bytes.
    if unsafe {
        getter(
            handle,
            buffer.as_mut_ptr().cast::<c_void>(),
            (buffer.len() * 2) as u32,
        )
    } {
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..end]).trim().to_owned()
    } else {
        String::new()
    }
}

fn open_raw(wide_path: &[u16], access: u32) -> Option<RawHandle> {
    // SAFETY: wide_path is null-terminated UTF-16; shared R/W avoids locking user input devices,
    // and FILE_FLAG_OVERLAPPED works even with access == 0 so metadata/feature handles stay cancellable.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide_path.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            None,
        )
    }
    .ok()?;
    Some(RawHandle(handle))
}

impl Collection {
    pub fn from_path(path: &str, parent_interface: Option<u8>) -> Option<Self> {
        let wide: Arc<[u16]> = path.encode_utf16().chain([0]).collect::<Vec<_>>().into();
        let handle = open_raw(&wide, 0)?;
        let preparsed = Descriptor::new(handle.0)?;
        let mut attributes = HIDD_ATTRIBUTES {
            Size: size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        // SAFETY: handle is live and Size is initialized.
        if !unsafe { HidD_GetAttributes(handle.0, &mut attributes) } {
            return None;
        }
        let mut caps = HIDP_CAPS::default();
        // SAFETY: preparsed belongs to handle.
        if unsafe { HidP_GetCaps(preparsed.raw(), &mut caps) }.0 != HIDP_STATUS_SUCCESS {
            return None;
        }
        let interface = parent_interface.or_else(|| parse_hex_marker(path, "&mi_"));
        let col = parse_hex_marker(path, "&col");
        let standard = if matches!(caps.UsagePage, 0x84 | 0x85) {
            Vec::new()
        } else {
            standard_fields(preparsed.raw(), &caps)
        };
        let product = hid_string(handle.0, HidD_GetProductString);
        let manufacturer = hid_string(handle.0, HidD_GetManufacturerString);
        Some(Self {
            path: path.to_owned(),
            wide_path: wide,
            vid: attributes.VendorID,
            pid: attributes.ProductID,
            version: attributes.VersionNumber,
            interface,
            col,
            usage_page: caps.UsagePage,
            usage: caps.Usage,
            input_len: usize::from(caps.InputReportByteLength),
            output_len: usize::from(caps.OutputReportByteLength),
            feature_len: usize::from(caps.FeatureReportByteLength),
            number_input_value_caps: caps.NumberInputValueCaps,
            number_input_button_caps: caps.NumberInputButtonCaps,
            number_output_value_caps: caps.NumberOutputValueCaps,
            number_output_button_caps: caps.NumberOutputButtonCaps,
            number_feature_value_caps: caps.NumberFeatureValueCaps,
            number_feature_button_caps: caps.NumberFeatureButtonCaps,
            product,
            manufacturer,
            standard,
            preparsed,
        })
    }

    pub fn product_lower(&self) -> String {
        self.product.trim().to_ascii_lowercase()
    }

    pub fn preparsed(&self) -> PHIDP_PREPARSED_DATA {
        self.preparsed.raw()
    }

    fn has_report(&self, kind: HIDP_REPORT_TYPE, report_id: u8, len: usize) -> bool {
        if len == 0 {
            return false;
        }
        let mut buf = vec![0u8; len];
        // SAFETY: Pure in-memory validation against preparsed report descriptor; performs no device I/O.
        let status =
            unsafe { HidP_InitializeReportForID(kind, report_id, self.preparsed.raw(), &mut buf) };
        status.0 == HIDP_STATUS_SUCCESS && buf[0] == report_id
    }

    pub fn supports_input(&self, report_id: u8) -> bool {
        self.has_report(HidP_Input, report_id, self.input_len)
    }

    pub fn supports_output(&self, report_id: u8) -> bool {
        self.has_report(HidP_Output, report_id, self.output_len)
    }

    pub fn supports_feature(&self, report_id: u8) -> bool {
        self.has_report(HidP_Feature, report_id, self.feature_len)
    }

    pub fn supports_pair(&self, input_id: u8, output_id: u8) -> bool {
        self.supports_input(input_id) && self.supports_output(output_id)
    }

    pub fn unique_input_id(&self) -> Option<u8> {
        let mut iter = (0u16..=255)
            .map(|n| n as u8)
            .filter(|&id| self.supports_input(id));
        let first = iter.next()?;
        iter.next().is_none().then_some(first)
    }

    pub fn unique_output_id(&self) -> Option<u8> {
        let mut iter = (1u16..=255)
            .map(|n| n as u8)
            .filter(|&id| self.supports_output(id));
        let first = iter.next()?;
        iter.next().is_none().then_some(first)
    }

    pub fn has_constant_only_output(&self) -> bool {
        self.output_len > 0
            && self.number_output_value_caps == 0
            && self.number_output_button_caps == 0
    }

    pub fn has_constant_only_feature(&self) -> bool {
        self.feature_len > 0
            && self.number_feature_value_caps == 0
            && self.number_feature_button_caps == 0
    }

    pub fn open_read_write(&self) -> Option<HidHandle> {
        self.open_with_access(GENERIC_READ.0 | GENERIC_WRITE.0)
    }

    pub fn open_read_only(&self) -> Option<HidHandle> {
        self.open_with_access(GENERIC_READ.0)
    }

    pub fn open_write_only(&self) -> Option<HidHandle> {
        self.open_with_access(GENERIC_WRITE.0)
    }

    pub fn open_metadata(&self) -> Option<HidHandle> {
        self.open_with_access(0)
    }

    fn open_with_access(&self, access: u32) -> Option<HidHandle> {
        let file = open_raw(&self.wide_path, access)?;
        if (access & GENERIC_READ.0) != 0 {
            // Best-effort input queue enlargement matching hid_transport.py (64 reports).
            // SAFETY: file.0 is a valid HID handle.
            let _ = unsafe { HidD_SetNumInputBuffers(file.0, 64) };
        }
        Some(HidHandle {
            file,
            input_len: self.input_len,
            output_len: self.output_len,
            feature_len: self.feature_len,
        })
    }
}

pub(crate) struct HidHandle {
    file: RawHandle,
    input_len: usize,
    output_len: usize,
    feature_len: usize,
}

enum IoOp<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
    SetReport(u32, &'a [u8]),
    GetReport(u32, &'a mut [u8]),
}

fn execute_overlapped(
    batch: &Batch,
    handle: HANDLE,
    op: IoOp<'_>,
    timeout: Duration,
) -> std::result::Result<usize, u32> {
    let Some(remaining) = batch.remaining() else {
        return Err(995); // ERROR_OPERATION_ABORTED
    };
    let ms = remaining
        .min(timeout)
        .as_millis()
        .min(u128::from(u32::MAX - 1)) as u32;
    let Ok(event) = Event::new() else {
        return Err(6);
    };
    let mut ov = OVERLAPPED {
        hEvent: event.handle(),
        ..Default::default()
    };
    // SAFETY: Stack buffers and OVERLAPPED remain alive until GetOverlappedResult(..., true) finishes.
    let submitted = unsafe {
        match op {
            IoOp::Read(buf) => ReadFile(handle, Some(buf), None, Some(&mut ov)),
            IoOp::Write(buf) => WriteFile(handle, Some(buf), None, Some(&mut ov)),
            IoOp::SetReport(code, buf) => DeviceIoControl(
                handle,
                code,
                Some(buf.as_ptr().cast::<c_void>()),
                buf.len() as u32,
                None,
                0,
                None,
                Some(&mut ov),
            ),
            IoOp::GetReport(code, buf) => {
                let ptr = buf.as_mut_ptr().cast::<c_void>();
                let len = buf.len() as u32;
                DeviceIoControl(handle, code, None, 0, Some(ptr), len, None, Some(&mut ov))
            }
        }
    };
    let mut transferred = 0u32;
    if let Err(err) = submitted {
        if err.code() != HRESULT::from_win32(ERROR_IO_PENDING.0) {
            return Err((err.code().0 as u32) & 0xFFFF);
        }
        let events = [batch.stop.handle(), event.handle()];
        // SAFETY: Both event handles stay live throughout WaitForMultipleObjects.
        if unsafe { WaitForMultipleObjects(&events, false, ms) }.0 != WAIT_OBJECT_0.0 + 1 {
            // SAFETY: Cancel and synchronously wait on the worker thread so kernel never writes freed stack memory.
            unsafe {
                let _ = CancelIoEx(handle, Some(&ov));
                let _ = GetOverlappedResult(handle, &ov, &mut transferred, true);
            }
            return Err(995);
        }
    }
    // SAFETY: Operation completed on `handle`.
    match unsafe { GetOverlappedResult(handle, &ov, &mut transferred, true) } {
        Ok(()) => Ok(transferred as usize),
        Err(err) => Err((err.code().0 as u32) & 0xFFFF),
    }
}

impl HidHandle {
    pub fn input_len(&self) -> usize {
        self.input_len
    }

    pub fn flush_queue(&self) -> bool {
        // SAFETY: Valid HID file handle.
        unsafe { HidD_FlushQueue(self.file.0) }
    }

    pub fn drain_inputs(&mut self, batch: &Batch, max_packets: usize) {
        if self.input_len == 0 {
            return;
        }
        for _ in 0..max_packets {
            if self.read_raw(batch, Duration::from_millis(12)).is_none() {
                break;
            }
        }
    }

    pub fn write_with_error(
        &mut self,
        batch: &Batch,
        data: &[u8],
        timeout: Duration,
    ) -> std::result::Result<(), u32> {
        if data.is_empty() || self.output_len == 0 || data.len() > self.output_len {
            return Err(87); // ERROR_INVALID_PARAMETER
        }
        let mut padded = vec![0u8; self.output_len];
        padded[..data.len()].copy_from_slice(data);
        let transferred = execute_overlapped(batch, self.file.0, IoOp::Write(&padded), timeout)?;
        if transferred == self.output_len {
            Ok(())
        } else {
            Err(13)
        }
    }

    pub fn write(&mut self, batch: &Batch, data: &[u8], timeout: Duration) -> bool {
        self.write_with_error(batch, data, timeout).is_ok()
    }

    /// Raw Win32 `ReadFile` bytes (always includes leading report ID byte, `0x00` if unnumbered).
    pub fn read_raw(&mut self, batch: &Batch, timeout: Duration) -> Option<Vec<u8>> {
        if self.input_len == 0 {
            return None;
        }
        let mut report = vec![0u8; self.input_len];
        let received =
            execute_overlapped(batch, self.file.0, IoOp::Read(&mut report), timeout).ok()?;
        if received == 0 || received > report.len() {
            return None;
        }
        report.truncate(received);
        Some(report)
    }

    /// Exact `hidapi` / `HaloBattery` `device.read(max_len, timeout)` semantics:
    /// strips leading `0x00` report ID on unnumbered collections while keeping non-zero report IDs.
    pub fn read_hidapi(
        &mut self,
        batch: &Batch,
        max_len: usize,
        timeout: Duration,
    ) -> Option<Vec<u8>> {
        let mut raw = self.read_raw(batch, timeout)?;
        if raw.first() == Some(&0) {
            raw.remove(0);
        }
        if raw.len() > max_len {
            raw.truncate(max_len);
        }
        Some(raw)
    }

    pub fn set_feature(&mut self, batch: &Batch, data: &[u8], timeout: Duration) -> bool {
        if data.is_empty() || self.feature_len == 0 || data.len() > self.feature_len {
            return false;
        }
        let mut padded = vec![0u8; self.feature_len];
        padded[..data.len()].copy_from_slice(data);
        execute_overlapped(
            batch,
            self.file.0,
            IoOp::SetReport(IOCTL_HID_SET_FEATURE, &padded),
            timeout,
        )
        .is_ok()
    }

    // 部分接收器不响应中断 OUT，按原报告长度改用控制传输，沿用同一句柄和取消事件。
    pub fn set_output_report(&mut self, batch: &Batch, data: &[u8], timeout: Duration) -> bool {
        !data.is_empty()
            && data.len() == self.output_len
            && execute_overlapped(
                batch,
                self.file.0,
                IoOp::SetReport(IOCTL_HID_SET_OUTPUT_REPORT, data),
                timeout,
            )
            .is_ok()
    }

    pub fn get_feature(
        &mut self,
        batch: &Batch,
        report_id: u8,
        timeout: Duration,
    ) -> Option<Vec<u8>> {
        self.get_report(
            batch,
            IOCTL_HID_GET_FEATURE,
            self.feature_len,
            report_id,
            timeout,
        )
    }

    pub fn get_input_report(
        &mut self,
        batch: &Batch,
        report_id: u8,
        timeout: Duration,
    ) -> Option<Vec<u8>> {
        self.get_report(
            batch,
            IOCTL_HID_GET_INPUT_REPORT,
            self.input_len,
            report_id,
            timeout,
        )
    }

    fn get_report(
        &mut self,
        batch: &Batch,
        code: u32,
        report_len: usize,
        report_id: u8,
        timeout: Duration,
    ) -> Option<Vec<u8>> {
        if report_len < 2 {
            return None;
        }
        let mut report = vec![0u8; report_len];
        report[0] = report_id;
        let received = execute_overlapped(
            batch,
            self.file.0,
            IoOp::GetReport(code, &mut report),
            timeout,
        )
        .ok()?;
        if received == 0 || received > report.len() || report[0] != report_id {
            return None;
        }
        // Windows may omit the zero report-ID byte from `received` on unnumbered collections.
        let count =
            (received + usize::from(report_id == 0 && received < report.len())).min(report.len());
        report.truncate(count);
        Some(report)
    }

    pub fn write_read_until<T>(
        &mut self,
        batch: &Batch,
        request: &[u8],
        timeout: Duration,
        mut parse: impl FnMut(&[u8]) -> Option<T>,
    ) -> Option<T> {
        let _ = self.flush_queue();
        if !self.write(batch, request, Duration::from_millis(500)) {
            return None;
        }
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.checked_duration_since(Instant::now())?;
            let report = self.read_raw(batch, remaining)?;
            if let Some(value) = parse(&report) {
                return Some(value);
            }
        }
    }

    pub fn read_standard_battery(
        &mut self,
        batch: &Batch,
        collection: &Collection,
    ) -> Option<(u8, bool)> {
        for field in &collection.standard {
            // FA09 的 FF04 厂商报告 06/8 在多款键盘恒报满电，只跳过该报告。
            if (collection.vid, collection.pid) == (0x3554, 0xFA09)
                && (collection.usage_page, collection.usage) == (0xFF04, 2)
                && (field.report, field.report_id, collection.feature_len)
                    == (BatteryReport::Feature, 6, 8)
            {
                continue;
            }
            let report = match field.report {
                BatteryReport::Input => {
                    self.get_input_report(batch, field.report_id, Duration::from_millis(300))
                }
                BatteryReport::Feature => {
                    self.get_feature(batch, field.report_id, Duration::from_millis(300))
                }
            };
            let Some(report) = report else { continue };
            let mut value = 0u32;
            // SAFETY: preparsed and report belong to this collection.
            let status = unsafe {
                HidP_GetUsageValue(
                    hid_report_type(field.report),
                    field.page,
                    Some(field.link),
                    field.usage,
                    &mut value,
                    collection.preparsed(),
                    &report,
                )
            };
            if status.0 != HIDP_STATUS_SUCCESS {
                continue;
            }
            if let Some(percent) = standard_percent(i64::from(value), field.min, field.max) {
                return Some(percent);
            }
        }
        None
    }
}

fn battery_usages(page: u16) -> &'static [u16] {
    match page {
        0x06 => &[0x20],
        0x0D => &[0x3B],
        0x85 => &[0x64, 0x65, 0x66],
        _ => &[],
    }
}

fn hid_report_type(report: BatteryReport) -> HIDP_REPORT_TYPE {
    match report {
        BatteryReport::Input => HidP_Input,
        BatteryReport::Feature => HidP_Feature,
    }
}

fn standard_fields(preparsed: PHIDP_PREPARSED_DATA, caps: &HIDP_CAPS) -> Vec<StdField> {
    let mut fields = Vec::new();
    for (report, count) in [
        (BatteryReport::Feature, caps.NumberFeatureValueCaps),
        (BatteryReport::Input, caps.NumberInputValueCaps),
    ] {
        if count == 0 {
            continue;
        }
        let mut buffer = vec![HIDP_VALUE_CAPS::default(); count as usize];
        let mut length = count;
        // SAFETY: buffer has `count` entries and preparsed is valid.
        let status = unsafe {
            HidP_GetValueCaps(
                hid_report_type(report),
                buffer.as_mut_ptr(),
                &mut length,
                preparsed,
            )
        };
        if status.0 != HIDP_STATUS_SUCCESS {
            continue;
        }
        for cap in &buffer[..length as usize] {
            let usages = battery_usages(cap.UsagePage);
            if usages.is_empty() {
                continue;
            }
            let (first, last) = if cap.IsRange {
                // SAFETY: IsRange selects Range arm.
                let range = unsafe { cap.Anonymous.Range };
                (range.UsageMin, range.UsageMax)
            } else {
                // SAFETY: !IsRange selects NotRange arm.
                let single = unsafe { cap.Anonymous.NotRange }.Usage;
                (single, single)
            };
            for &usage in usages {
                if usage >= first && usage <= last {
                    fields.push(StdField {
                        report,
                        report_id: cap.ReportID,
                        page: cap.UsagePage,
                        usage,
                        link: cap.LinkCollection,
                        min: cap.LogicalMin,
                        max: cap.LogicalMax,
                    });
                }
            }
        }
    }
    fields
}

fn standard_percent(value: i64, min: i32, max: i32) -> Option<(u8, bool)> {
    // 只按有效的无符号逻辑区间换算，避免把缺失范围或越界哨兵当成满电。
    let (low, high) = (i64::from(min), i64::from(max));
    if low < 0 || high <= low || high > 65535 || !(low..=high).contains(&value) {
        return None;
    }
    let span = high - low;
    let percent = ((value - low) * 100 + span / 2) / span;
    Some((percent as u8, span < 100))
}

pub(crate) fn any_keyboard_key_pressed() -> bool {
    for vk in 0x08..=0xFE {
        // SAFETY: Read-only query of current virtual key state.
        let state = unsafe { GetAsyncKeyState(vk) } as u16;
        if (state & 0x8000) != 0 {
            return true;
        }
    }
    false
}

pub(crate) fn process_running(exe_name: &str) -> bool {
    // SAFETY: Takes a process list snapshot.
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return true;
    };
    if snap == INVALID_HANDLE_VALUE || snap.is_invalid() {
        return true;
    }
    let snap = RawHandle(snap);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: entry.dwSize is initialized and snap is valid.
    if unsafe { Process32FirstW(snap.0, &mut entry) }.is_err() {
        return false;
    }
    loop {
        let end = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
        if name.eq_ignore_ascii_case(exe_name) {
            return true;
        }
        // SAFETY: Iterates next process entry.
        if let Err(err) = unsafe { Process32NextW(snap.0, &mut entry) } {
            return err.code() != HRESULT::from_win32(ERROR_NO_MORE_FILES.0);
        }
    }
}

pub(crate) fn sum_u8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b))
}

pub(crate) fn compx_checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0x55u8, |acc, &b| acc.wrapping_sub(b))
}

pub(crate) fn xor_u8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |acc, &b| acc ^ b)
}

pub(crate) fn strip_zero_report_id(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0]).unwrap_or(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_read_cannot_consume_the_next_report_and_short_reads_fail() {
        use std::io::Write;
        use windows::{
            Win32::{
                Storage::FileSystem::PIPE_ACCESS_INBOUND,
                System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS},
            },
            core::HSTRING,
        };
        let path = format!(r"\\.\pipe\island-devices-usb-io-{}", std::process::id());
        // SAFETY: Local inbound named pipe for overlapped cancellation test.
        let pipe = unsafe {
            CreateNamedPipeW(
                &HSTRING::from(&path),
                PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED,
                PIPE_REJECT_REMOTE_CLIENTS,
                1,
                64,
                64,
                0,
                None,
            )
        };
        assert!(!pipe.is_invalid());
        let pipe = RawHandle(pipe);
        let mut sender = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        let batch = Batch {
            stop: Event::new().unwrap(),
            deadline: Instant::now() + Duration::from_secs(5),
        };
        let mut buf = [0u8; 2];
        assert!(
            execute_overlapped(
                &batch,
                pipe.0,
                IoOp::Read(&mut buf),
                Duration::from_millis(5)
            )
            .is_err()
        );
        sender.write_all(&[7, 8]).unwrap();
        assert_eq!(
            execute_overlapped(
                &batch,
                pipe.0,
                IoOp::Read(&mut buf),
                Duration::from_millis(700)
            ),
            Ok(2)
        );
        assert_eq!(buf, [7, 8]);
        drop(sender);
        assert!(
            execute_overlapped(
                &batch,
                pipe.0,
                IoOp::Read(&mut buf),
                Duration::from_millis(700)
            )
            .is_err()
        );
    }

    #[test]
    fn checksum_and_marker_helpers_match_protocol_specs() {
        assert_eq!(
            parse_hex_marker(
                r"\\?\hid#vid_373b&pid_12da&mi_01&col05#7&238#{guid}",
                "&mi_"
            ),
            Some(1)
        );
        assert_eq!(
            parse_hex_marker(
                r"\\?\hid#vid_373b&pid_12da&mi_01&col05#7&238#{guid}",
                "&col"
            ),
            Some(5)
        );
        assert!(bluetooth_hid_path(r"\\?\hid#bthledevice#x"));
        let mut frame = [0u8; 17];
        frame[0] = 0x08;
        frame[1] = 0x04;
        frame[16] = compx_checksum(&frame[..16]);
        assert_eq!(frame[16], 0x49);
        assert_eq!(standard_percent(50, 0, 100), Some((50, false)));
        assert_eq!(standard_percent(5, 0, 10), Some((50, true)));
        assert_eq!(standard_percent(3, 1, 4), Some((67, true)));
        assert_eq!(standard_percent(0, 0, 0), None);
        assert_eq!(standard_percent(0, -1, 100), None);
        assert_eq!(standard_percent(0, 0, 65536), None);
        assert_eq!(standard_percent(101, 0, 100), None);
    }
}
