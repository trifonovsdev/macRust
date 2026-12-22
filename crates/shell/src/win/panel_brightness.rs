//! Brightness of a built-in panel through WMI (`root\wmi`), for displays that
//! do not speak DDC/CI. Slow: only for the media worker.

use std::mem::ManuallyDrop;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_I4, VT_UI1, VariantClear, VariantToStringAlloc,
    VariantToUInt32,
};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
    WBEM_GENERIC_FLAG_TYPE, WbemLocator,
};
use windows::core::{BSTR, HSTRING, PCWSTR, Result, w};

/// How long one WMI answer may take, ms.
const TIMEOUT: i32 = 2000;

pub struct Panel {
    services: IWbemServices,
}

impl Panel {
    /// COM must be initialised on this thread.
    pub fn connect() -> Result<Panel> {
        unsafe {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let none = BSTR::new();
            let services = locator.ConnectServer(&BSTR::from("ROOT\\WMI"), &none, &none, &none, 0, &none, None)?;
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )?;
            Ok(Panel { services })
        }
    }

    /// The first active instance of a class; None on a PC without the panel
    /// (desktops answer "not supported").
    fn active(&self, class: &str) -> Option<IWbemClassObject> {
        unsafe {
            let rows = self
                .services
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from(format!("SELECT * FROM {class} WHERE Active = TRUE")),
                    WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0),
                    None,
                )
                .ok()?;
            let mut row = [None];
            let mut n = 0;
            let _ = rows.Next(TIMEOUT, &mut row, &mut n);
            row[0].take()
        }
    }

    /// 0..1.
    pub fn read(&self) -> Option<f32> {
        let row = self.active("WmiMonitorBrightness")?;
        let mut v = VARIANT::default();
        unsafe {
            row.Get(w!("CurrentBrightness"), 0, &mut v, None, None).ok()?;
            let percent = VariantToUInt32(&v);
            let _ = VariantClear(&mut v);
            Some(percent.ok()?.min(100) as f32 / 100.0)
        }
    }

    pub fn set(&self, value: f32) -> Result<()> {
        let missing = windows::core::Error::empty;
        let target = self.active("WmiMonitorBrightnessMethods").ok_or_else(missing)?;
        unsafe {
            let mut v = VARIANT::default();
            target.Get(w!("__PATH"), 0, &mut v, None, None)?;
            let path = VariantToStringAlloc(&v);
            let _ = VariantClear(&mut v);
            let path = path?;
            let text = path.to_string();
            windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as *const _));
            let path = BSTR::from(text.map_err(|_| missing())?);

            let mut class = None;
            self.services.GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), WBEM_GENERIC_FLAG_TYPE(0), None, Some(&mut class), None)?;
            let mut signature = None;
            class.ok_or_else(missing)?.GetMethod(&HSTRING::from("WmiSetBrightness"), 0, &mut signature, std::ptr::null_mut())?;
            let args = signature.ok_or_else(missing)?.SpawnInstance(0)?;
            // Seconds before the driver applies it: none.
            args.Put(w!("Timeout"), 0, &number(VT_I4, VARIANT_0_0_0 { lVal: 0 }), 0)?;
            let percent = (value.clamp(0.0, 1.0) * 100.0).round() as u8;
            args.Put(w!("Brightness"), 0, &number(VT_UI1, VARIANT_0_0_0 { bVal: percent }), 0)?;
            self.services.ExecMethod(&path, &BSTR::from("WmiSetBrightness"), WBEM_GENERIC_FLAG_TYPE(0), None, &args, None, None)
        }
    }
}

/// A VARIANT holding a plain number, which owns nothing.
fn number(vt: VARENUM, value: VARIANT_0_0_0) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 { vt, wReserved1: 0, wReserved2: 0, wReserved3: 0, Anonymous: value }),
        },
    }
}
