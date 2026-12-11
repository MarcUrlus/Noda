//! OFX property sets.
//!
//! OFX passes almost everything through opaque property-set handles. This
//! module backs those handles with a small typed store and exposes the C ABI
//! functions in `OfxPropertySuiteV1`.

use openfx::sys::core::{
    kOfxStatErrBadHandle, kOfxStatErrBadIndex, kOfxStatErrUnknown, kOfxStatOK,
    OfxPropertySetHandle, OfxStatus,
};
use openfx::sys::property::OfxPropertySuiteV1;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};

#[derive(Clone, Debug)]
pub enum PropValue {
    Int(Vec<i32>),
    Double(Vec<f64>),
    String(Vec<CString>),
    Pointer(Vec<*mut c_void>),
}

#[derive(Clone, Debug, Default)]
pub struct PropertySet {
    pub values: HashMap<String, PropValue>,
}

#[allow(dead_code)]
impl PropertySet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_int(&mut self, key: &str, value: i32) {
        self.values.insert(key.into(), PropValue::Int(vec![value]));
    }
    pub fn set_ints(&mut self, key: &str, values: &[i32]) {
        self.values
            .insert(key.into(), PropValue::Int(values.to_vec()));
    }
    pub fn set_int_at(&mut self, key: &str, index: usize, value: i32) {
        let slot = self
            .values
            .entry(key.into())
            .or_insert_with(|| PropValue::Int(Vec::new()));
        if let PropValue::Int(v) = slot {
            if v.len() <= index {
                v.resize(index + 1, 0);
            }
            v[index] = value;
        }
    }
    pub fn set_double(&mut self, key: &str, value: f64) {
        self.values
            .insert(key.into(), PropValue::Double(vec![value]));
    }
    pub fn set_double_at(&mut self, key: &str, index: usize, value: f64) {
        let slot = self
            .values
            .entry(key.into())
            .or_insert_with(|| PropValue::Double(Vec::new()));
        if let PropValue::Double(v) = slot {
            if v.len() <= index {
                v.resize(index + 1, 0.0);
            }
            v[index] = value;
        }
    }
    pub fn set_string(&mut self, key: &str, value: impl Into<String>) {
        let s = CString::new(value.into()).unwrap_or_else(|_| CString::new("").unwrap());
        self.values.insert(key.into(), PropValue::String(vec![s]));
    }
    pub fn set_strings(&mut self, key: &str, values: &[&str]) {
        let list = values
            .iter()
            .map(|v| CString::new(*v).unwrap_or_else(|_| CString::new("").unwrap()))
            .collect();
        self.values.insert(key.into(), PropValue::String(list));
    }
    pub fn set_pointer(&mut self, key: &str, value: *mut c_void) {
        self.values
            .insert(key.into(), PropValue::Pointer(vec![value]));
    }
    pub fn extend_strings(&mut self, key: &str, values: &[CString]) {
        match self
            .values
            .entry(key.into())
            .or_insert_with(|| PropValue::String(Vec::new()))
        {
            PropValue::String(v) => v.extend_from_slice(values),
            _ => {
                self.values
                    .insert(key.into(), PropValue::String(values.to_vec()));
            }
        }
    }

    pub fn get_int(&self, key: &str) -> Option<i32> {
        match self.values.get(key) {
            Some(PropValue::Int(v)) => v.first().copied(),
            Some(PropValue::Double(v)) => v.first().map(|v| *v as i32),
            Some(PropValue::String(v)) => v
                .first()
                .and_then(|s| s.to_str().ok())
                .and_then(|s| s.parse().ok()),
            _ => None,
        }
    }
    pub fn get_double(&self, key: &str) -> Option<f64> {
        match self.values.get(key) {
            Some(PropValue::Double(v)) => v.first().copied(),
            Some(PropValue::Int(v)) => v.first().map(|v| *v as f64),
            Some(PropValue::String(v)) => v
                .first()
                .and_then(|s| s.to_str().ok())
                .and_then(|s| s.parse().ok()),
            _ => None,
        }
    }
    pub fn get_string(&self, key: &str) -> Option<String> {
        match self.values.get(key) {
            Some(PropValue::String(v)) => {
                v.first().and_then(|s| s.to_str().ok()).map(str::to_owned)
            }
            Some(PropValue::Int(v)) => v.first().map(|v| v.to_string()),
            Some(PropValue::Double(v)) => v.first().map(|v| v.to_string()),
            _ => None,
        }
    }
    pub fn get_strings(&self, key: &str) -> Vec<String> {
        match self.values.get(key) {
            Some(PropValue::String(v)) => v
                .iter()
                .filter_map(|s| s.to_str().ok().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        }
    }
    pub fn get_pointer(&self, key: &str) -> Option<*mut c_void> {
        match self.values.get(key) {
            Some(PropValue::Pointer(v)) => v.first().copied(),
            _ => None,
        }
    }
    pub fn has(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }
}

use std::cell::RefCell;
type LookupFn = unsafe fn(usize) -> *mut PropertySet;

// Each host thread owns its own synthetic-handle table. A global resolver
// would point background range renders at the UI thread's property sets.
thread_local! {
    static LOOKUP: RefCell<Option<LookupFn>> = const { RefCell::new(None) };
}

/// The host installs a resolver for its synthetic property-set handles.
pub fn set_lookup(f: LookupFn) {
    LOOKUP.with(|slot| *slot.borrow_mut() = Some(f));
}

fn ps_mut(handle: OfxPropertySetHandle) -> Option<&'static mut PropertySet> {
    let ptr = LOOKUP.with(|slot| slot.borrow().map(|f| unsafe { f(handle as usize) }))?;
    if ptr.is_null() {
        None
    } else {
        unsafe { Some(&mut *ptr) }
    }
}

fn ps_ref(handle: OfxPropertySetHandle) -> Option<&'static PropertySet> {
    let ptr = LOOKUP.with(|slot| slot.borrow().map(|f| unsafe { f(handle as usize) }))?;
    if ptr.is_null() {
        None
    } else {
        unsafe { Some(&*ptr) }
    }
}

fn key_string(p: *const c_char) -> Option<String> {
    if p.is_null() {
        None
    } else {
        unsafe { CStr::from_ptr(p) }
            .to_str()
            .ok()
            .map(str::to_owned)
    }
}

fn trace_missing(handle: OfxPropertySetHandle, key: &str, op: &str) {
    if std::env::var_os("COMPFACTORY_OFX_TRACE").is_some() {
        eprintln!("OFX {}(h={}, key={}) -> missing", op, handle as usize, key);
    }
}

fn trace_type_mismatch(handle: OfxPropertySetHandle, key: &str, op: &str) {
    if std::env::var_os("COMPFACTORY_OFX_TRACE").is_some() {
        eprintln!(
            "OFX {}(h={}, key={}) -> type mismatch",
            op, handle as usize, key
        );
    }
}

unsafe extern "C" fn prop_set_int(
    props: OfxPropertySetHandle,
    property: *const c_char,
    index: c_int,
    value: c_int,
) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_mut(props) else {
        return kOfxStatErrBadHandle;
    };
    let i = if index == -1 { 0 } else { index as usize };
    let slot = ps
        .values
        .entry(key.clone())
        .or_insert_with(|| PropValue::Int(Vec::new()));
    let PropValue::Int(v) = slot else {
        trace_type_mismatch(props, &key, "propSetInt");
        return kOfxStatErrUnknown;
    };
    if i >= v.len() {
        v.resize(i + 1, 0);
    }
    v[i] = value;
    kOfxStatOK
}

unsafe extern "C" fn prop_set_double(
    props: OfxPropertySetHandle,
    property: *const c_char,
    index: c_int,
    value: f64,
) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_mut(props) else {
        return kOfxStatErrBadHandle;
    };
    let i = if index == -1 { 0 } else { index as usize };
    let slot = ps
        .values
        .entry(key.clone())
        .or_insert_with(|| PropValue::Double(Vec::new()));
    let PropValue::Double(v) = slot else {
        trace_type_mismatch(props, &key, "propSetDouble");
        return kOfxStatErrUnknown;
    };
    if i >= v.len() {
        v.resize(i + 1, 0.0);
    }
    v[i] = value;
    kOfxStatOK
}

unsafe extern "C" fn prop_set_pointer(
    props: OfxPropertySetHandle,
    property: *const c_char,
    index: c_int,
    value: *mut c_void,
) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_mut(props) else {
        return kOfxStatErrBadHandle;
    };
    let i = if index == -1 { 0 } else { index as usize };
    let slot = ps
        .values
        .entry(key.clone())
        .or_insert_with(|| PropValue::Pointer(Vec::new()));
    let PropValue::Pointer(v) = slot else {
        trace_type_mismatch(props, &key, "propSetPointer");
        return kOfxStatErrUnknown;
    };
    if i >= v.len() {
        v.resize(i + 1, std::ptr::null_mut());
    }
    v[i] = value;
    kOfxStatOK
}

unsafe extern "C" fn prop_set_string(
    props: OfxPropertySetHandle,
    property: *const c_char,
    index: c_int,
    value: *const c_char,
) -> OfxStatus {
    if value.is_null() {
        return kOfxStatErrBadHandle;
    }
    let s = CStr::from_ptr(value).to_owned();
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_mut(props) else {
        return kOfxStatErrBadHandle;
    };
    let i = if index == -1 { 0 } else { index as usize };
    let slot = ps
        .values
        .entry(key.clone())
        .or_insert_with(|| PropValue::String(Vec::new()));
    let PropValue::String(v) = slot else {
        trace_type_mismatch(props, &key, "propSetString");
        return kOfxStatErrUnknown;
    };
    if i >= v.len() {
        v.resize(i + 1, CString::default());
    }
    v[i] = s;
    kOfxStatOK
}

unsafe extern "C" fn prop_set_int_n(
    props: OfxPropertySetHandle,
    property: *const c_char,
    count: c_int,
    value: *const c_int,
) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_mut(props) else {
        return kOfxStatErrBadHandle;
    };
    if count < 0 || value.is_null() {
        return kOfxStatErrBadHandle;
    }
    let values: Vec<i32> = std::slice::from_raw_parts(value, count as usize).to_vec();
    ps.values.insert(key, PropValue::Int(values));
    kOfxStatOK
}

unsafe extern "C" fn prop_set_double_n(
    props: OfxPropertySetHandle,
    property: *const c_char,
    count: c_int,
    value: *const f64,
) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_mut(props) else {
        return kOfxStatErrBadHandle;
    };
    if count < 0 || value.is_null() {
        return kOfxStatErrBadHandle;
    }
    let values: Vec<f64> = std::slice::from_raw_parts(value, count as usize).to_vec();
    ps.values.insert(key, PropValue::Double(values));
    kOfxStatOK
}

unsafe extern "C" fn prop_set_string_n(
    props: OfxPropertySetHandle,
    property: *const c_char,
    count: c_int,
    value: *const *const c_char,
) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_mut(props) else {
        return kOfxStatErrBadHandle;
    };
    if count < 0 || value.is_null() {
        return kOfxStatErrBadHandle;
    }
    let mut values = Vec::new();
    for p in std::slice::from_raw_parts(value, count as usize) {
        if p.is_null() {
            values.push(CString::default());
            continue;
        }
        values.push(CStr::from_ptr(*p).to_owned());
    }
    ps.values.insert(key, PropValue::String(values));
    kOfxStatOK
}

unsafe extern "C" fn prop_set_pointer_n(
    props: OfxPropertySetHandle,
    property: *const c_char,
    count: c_int,
    value: *const *mut c_void,
) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_mut(props) else {
        return kOfxStatErrBadHandle;
    };
    if count < 0 || value.is_null() {
        return kOfxStatErrBadHandle;
    }
    let values: Vec<*mut c_void> = std::slice::from_raw_parts(value, count as usize).to_vec();
    ps.values.insert(key, PropValue::Pointer(values));
    kOfxStatOK
}

unsafe fn get_from<T: Default + Copy>(
    props: OfxPropertySetHandle,
    name: *const c_char,
    index: c_int,
    out: *mut T,
    extract: impl Fn(&PropValue, usize) -> Option<T>,
) -> OfxStatus {
    let Some(key) = key_string(name) else {
        return kOfxStatErrBadHandle;
    };
    if std::env::var_os("COMPFACTORY_OFX_TRACE").is_some() {
        eprintln!(
            "OFX propGet(h={}, key={}, idx={})",
            props as usize, key, index
        );
    }
    if out.is_null() {
        return kOfxStatErrBadHandle;
    }
    let Some(ps) = ps_ref(props) else {
        return kOfxStatErrBadHandle;
    };
    let Some(value) = ps.values.get(&key) else {
        trace_missing(props, &key, "propGet");
        return kOfxStatErrUnknown;
    };
    let i = if index < 0 { 0 } else { index as usize };
    match extract(value, i) {
        Some(v) => {
            *out = v;
            kOfxStatOK
        }
        None => kOfxStatErrBadIndex,
    }
}

unsafe extern "C" fn prop_get_int(
    props: OfxPropertySetHandle,
    property: *const c_char,
    index: c_int,
    value: *mut c_int,
) -> OfxStatus {
    get_from(props, property, index, value, |v, i| match v {
        PropValue::Int(x) => x.get(i).copied(),
        PropValue::Double(x) => x.get(i).map(|v| *v as c_int),
        _ => None,
    })
}

unsafe extern "C" fn prop_get_double(
    props: OfxPropertySetHandle,
    property: *const c_char,
    index: c_int,
    value: *mut f64,
) -> OfxStatus {
    get_from(props, property, index, value, |v, i| match v {
        PropValue::Double(x) => x.get(i).copied(),
        PropValue::Int(x) => x.get(i).map(|v| *v as f64),
        _ => None,
    })
}

unsafe extern "C" fn prop_get_pointer(
    props: OfxPropertySetHandle,
    property: *const c_char,
    index: c_int,
    value: *mut *mut c_void,
) -> OfxStatus {
    get_from(props, property, index, value, |v, i| match v {
        PropValue::Pointer(x) => x.get(i).copied(),
        // int[4] properties like bounds/ROD are read as a pointer to the array.
        PropValue::Int(x) if i == 0 && !x.is_empty() => Some(x.as_ptr() as *mut c_void),
        _ => None,
    })
}

unsafe extern "C" fn prop_get_string(
    props: OfxPropertySetHandle,
    property: *const c_char,
    index: c_int,
    value: *mut *mut c_char,
) -> OfxStatus {
    get_from(props, property, index, value, |v, i| match v {
        PropValue::String(x) => x.get(i).map(|s| s.as_ptr() as *mut c_char),
        _ => None,
    })
}

unsafe extern "C" fn prop_get_int_n(
    props: OfxPropertySetHandle,
    property: *const c_char,
    count: c_int,
    value: *mut c_int,
) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_ref(props) else {
        return kOfxStatErrBadHandle;
    };
    if value.is_null() || count <= 0 {
        return kOfxStatErrBadHandle;
    }
    let Some(PropValue::Int(src)) = ps.values.get(&key) else {
        trace_missing(props, &key, "propGetIntN");
        return kOfxStatErrUnknown;
    };
    let n = (count as usize).min(src.len());
    std::ptr::copy_nonoverlapping(src.as_ptr(), value, n);
    kOfxStatOK
}

unsafe extern "C" fn prop_get_double_n(
    props: OfxPropertySetHandle,
    property: *const c_char,
    count: c_int,
    value: *mut f64,
) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_ref(props) else {
        return kOfxStatErrBadHandle;
    };
    if value.is_null() || count <= 0 {
        return kOfxStatErrBadHandle;
    }
    let Some(PropValue::Double(src)) = ps.values.get(&key) else {
        trace_missing(props, &key, "propGetDoubleN");
        return kOfxStatErrUnknown;
    };
    let n = (count as usize).min(src.len());
    std::ptr::copy_nonoverlapping(src.as_ptr(), value, n);
    kOfxStatOK
}

unsafe extern "C" fn prop_get_string_n(
    props: OfxPropertySetHandle,
    property: *const c_char,
    count: c_int,
    value: *mut *mut c_char,
) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_ref(props) else {
        return kOfxStatErrBadHandle;
    };
    if value.is_null() || count <= 0 {
        return kOfxStatErrBadHandle;
    }
    let Some(PropValue::String(src)) = ps.values.get(&key) else {
        trace_missing(props, &key, "propGetStringN");
        return kOfxStatErrUnknown;
    };
    for i in 0..(count as usize).min(src.len()) {
        *value.add(i) = src[i].as_ptr() as *mut c_char;
    }
    kOfxStatOK
}

unsafe extern "C" fn prop_get_pointer_n(
    props: OfxPropertySetHandle,
    property: *const c_char,
    count: c_int,
    value: *mut *mut c_void,
) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_ref(props) else {
        return kOfxStatErrBadHandle;
    };
    if value.is_null() || count <= 0 {
        return kOfxStatErrBadHandle;
    }
    let Some(PropValue::Pointer(src)) = ps.values.get(&key) else {
        trace_missing(props, &key, "propGetPointerN");
        return kOfxStatErrUnknown;
    };
    let n = (count as usize).min(src.len());
    std::ptr::copy_nonoverlapping(src.as_ptr(), value, n);
    kOfxStatOK
}

unsafe extern "C" fn prop_reset(props: OfxPropertySetHandle, property: *const c_char) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_mut(props) else {
        return kOfxStatErrBadHandle;
    };
    match ps.values.remove(&key) {
        Some(_) => kOfxStatOK,
        None => kOfxStatErrUnknown,
    }
}

unsafe extern "C" fn prop_get_dimension(
    props: OfxPropertySetHandle,
    property: *const c_char,
    dimension: *mut c_int,
) -> OfxStatus {
    let Some(key) = key_string(property) else {
        return kOfxStatErrBadHandle;
    };
    let Some(ps) = ps_ref(props) else {
        return kOfxStatErrBadHandle;
    };
    if dimension.is_null() {
        return kOfxStatErrBadHandle;
    }
    let n = match ps.values.get(&key) {
        Some(PropValue::Int(v)) => v.len(),
        Some(PropValue::Double(v)) => v.len(),
        Some(PropValue::String(v)) => v.len(),
        Some(PropValue::Pointer(v)) => v.len(),
        // OFX spec: querying the dimension of an unset property is not an
        // error - it returns 0. Plugins rely on this to append values with
        // propSetString(..., dimension).
        None => 0,
    };
    *dimension = n as c_int;
    kOfxStatOK
}

pub static PROPERTY_SUITE: OfxPropertySuiteV1 = OfxPropertySuiteV1 {
    propSetPointer: Some(prop_set_pointer),
    propSetString: Some(prop_set_string),
    propSetDouble: Some(prop_set_double),
    propSetInt: Some(prop_set_int),
    propSetPointerN: Some(prop_set_pointer_n),
    propSetStringN: Some(prop_set_string_n),
    propSetDoubleN: Some(prop_set_double_n),
    propSetIntN: Some(prop_set_int_n),
    propGetPointer: Some(prop_get_pointer),
    propGetString: Some(prop_get_string),
    propGetDouble: Some(prop_get_double),
    propGetInt: Some(prop_get_int),
    propGetPointerN: Some(prop_get_pointer_n),
    propGetStringN: Some(prop_get_string_n),
    propGetDoubleN: Some(prop_get_double_n),
    propGetIntN: Some(prop_get_int_n),
    propReset: Some(prop_reset),
    propGetDimension: Some(prop_get_dimension),
};
