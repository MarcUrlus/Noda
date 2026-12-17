//! Minimal OFX image-effect host.
//!
//! Supports CPU float-RGBA effects with the core OFX suites. GPU render,
//! OpenGL interacts and custom parameter UIs are intentionally out of scope.

use crate::engine::Image;
use crate::model::param::{Param, Value as NodeValue};
use crate::ofx::properties::{self, PropertySet, PROPERTY_SUITE};
use libloading::{Library, Symbol};
use openfx::sys::colour::kOfxImageEffectPropColourManagementStyle;
use openfx::sys::core::{
    kOfxActionBeginInstanceChanged, kOfxActionCreateInstance, kOfxActionDescribe,
    kOfxActionDestroyInstance, kOfxActionEndInstanceChanged, kOfxActionInstanceChanged,
    kOfxActionLoad, kOfxBitDepthFloat, kOfxChangeUserEdited, kOfxPluginPropFilePath,
    kOfxPropAPIVersion, kOfxPropChangeReason, kOfxPropEffectInstance, kOfxPropHostOSHandle,
    kOfxPropInstanceData, kOfxPropLabel, kOfxPropName, kOfxPropTime, kOfxPropType, kOfxPropVersion,
    kOfxPropVersionLabel, kOfxStatErrBadHandle, kOfxStatErrBadIndex,
    kOfxStatErrFatal, kOfxStatErrMemory, kOfxStatErrMissingHostFeature, kOfxStatErrUnknown,
    kOfxStatOK, OfxHost, OfxPropertySetHandle, OfxRectD, OfxStatus,
};
use openfx::sys::image_effect::{
    kOfxHostNativeOriginBottomLeft, kOfxImageComponentRGBA, kOfxImageEffectActionDescribeInContext,
    kOfxImageEffectActionIsIdentity, kOfxImageEffectActionRender, kOfxImageEffectContextFilter,
    kOfxImageEffectContextGeneral, kOfxImageEffectContextGenerator, kOfxImageEffectContextPaint,
    kOfxImageEffectContextRetimer, kOfxImageEffectContextTransition,
    kOfxImageEffectHostPropIsBackground, kOfxImageEffectHostPropNativeOrigin,
    kOfxImageEffectInstancePropEffectDuration, kOfxImageEffectInstancePropSequentialRender,
    kOfxImageEffectOutputClipName, kOfxImageEffectPropComponents, kOfxImageEffectPropContext,
    kOfxImageEffectPropFrameRange, kOfxImageEffectPropFrameRate, kOfxImageEffectPropFrameStep,
    kOfxImageEffectPropPixelDepth, kOfxImageEffectPropPluginHandle,
    kOfxImageEffectPluginPropOverlayInteractV1, kOfxImageEffectPropPreMultiplication,
    kOfxImageEffectPropProjectExtent, kOfxImageEffectPropProjectOffset,
    kOfxImageEffectPropProjectPixelAspectRatio, kOfxImageEffectPropProjectSize,
    kOfxImageEffectPropRenderQualityDraft, kOfxImageEffectPropRenderScale,
    kOfxImageEffectPropRenderWindow, kOfxImageEffectPropSetableFielding,
    kOfxImageEffectPropSetableFrameRate, kOfxImageEffectPropSupportedComponents,
    kOfxImageEffectPropSupportedContexts, kOfxImageEffectPropSupportedPixelDepths,
    kOfxImageEffectPropSupportsMultiResolution, kOfxImageEffectPropSupportsMultipleClipDepths,
    kOfxImageEffectPropSupportsMultipleClipPARs, kOfxImageEffectPropSupportsOverlays,
    kOfxImageEffectPropSupportsTiles, kOfxImageEffectPropTemporalClipAccess,
    kOfxImagePreMultiplied, kOfxImagePropBounds, kOfxImagePropData,
    kOfxImagePropRegionOfDefinition, kOfxImagePropRowBytes, kOfxImagePropUniqueIdentifier,
    OfxImageClipHandle, OfxImageEffectHandle, OfxImageEffectSuiteV1, OfxImageMemoryHandle,
};
use openfx::sys::interact::{
    kOfxActionCreateInstanceInteract, kOfxActionDestroyInstanceInteract,
    kOfxActionDescribeInteract, kOfxInteractPropBackgroundColour, kOfxInteractPropPixelScale,
    kOfxInteractPropSlaveToParam,
};
use openfx::sys::message::kOfxMessageLog;
use openfx::sys::param::{
    kOfxParamHostPropMaxPages, kOfxParamHostPropMaxParameters, kOfxParamHostPropPageRowColumnCount,
    kOfxParamHostPropSupportsBooleanAnimation, kOfxParamHostPropSupportsChoiceAnimation,
    kOfxParamHostPropSupportsCustomAnimation, kOfxParamHostPropSupportsCustomInteract,
    kOfxParamHostPropSupportsStrChoice, kOfxParamHostPropSupportsStrChoiceAnimation,
    kOfxParamHostPropSupportsStringAnimation, kOfxParamPropChoiceOption, kOfxParamPropDefault,
    kOfxParamPropInteractV1, kOfxParamPropMax, kOfxParamPropMin, kOfxParamPropType,
    kOfxParamTypeBoolean, kOfxParamTypeChoice, kOfxParamTypeDouble, kOfxParamTypeInteger,
    kOfxParamTypePushButton, kOfxParamTypeString,
    OfxParamSetHandle, OfxParameterSuiteV1,
};
use openfx::sys::parametric_param::kOfxParamHostPropSupportsParametricAnimation;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString, OsStr};
use std::os::raw::{c_char, c_int, c_uint, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------------------
// Public descriptors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum OfxValue {
    Double(f64),
    Integer(i32),
    Bool(bool),
    String(String),
}

#[derive(Clone, Debug)]
pub struct OfxParamDesc {
    pub name: String,
    pub label: String,
    pub kind: String,
    pub default: OfxValue,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub choices: Vec<String>,
}

/// Plugins that advertise CPU rendering but still abort inside their own
/// `CreateInstance` when hosted by a CPU-only renderer. Noda still discovers
/// and describes them so projects can be inspected, but `render()` refuses to
/// instantiate them.
const UNSUPPORTED_RENDER_PLUGINS: &[(&str, &str)] = &[
    (
        "org.spektrafilm",
        "Spektrafilm uses a Vulkan/GPU renderer and crashes in CreateInstance",
    ),
    (
        "com.irrealix.gaussiansplatting",
        "Gaussian Splatting is a CUDA/immersive generator",
    ),
    (
        "com.blackmagicdesign.davinciresolveopenfxrenderer",
        "DaVinci Resolve's renderer plugin fails Render in Noda",
    ),
];

/// Return a render-time refusal reason for known unsafe plugins.
pub fn unsupported_render_error(identifier: &str) -> Option<String> {
    let id = identifier.trim().to_ascii_lowercase();
    UNSUPPORTED_RENDER_PLUGINS
        .iter()
        .find(|(prefix, _)| id.starts_with(prefix))
        .map(|(_, reason)| format!("{}: {}", identifier.trim(), reason))
}

/// True for plugins that must never be offered as Noda nodes: they either
/// abort the process or return an unsupported-status from Render.
pub fn is_suppressed_ofx_plugin(identifier: &str) -> bool {
    unsupported_render_error(identifier).is_some()
}

fn plugin_list_label(identifier: &str, label: String) -> String {
    if unsupported_render_error(identifier).is_some() {
        format!("{} [unsupported: GPU-only]", label)
    } else {
        label
    }
}

#[derive(Clone, Debug, Default)]
pub struct OfxDescriptor {
    pub label: String,
    pub clips: Vec<String>,
    pub params: Vec<OfxParamDesc>,
    /// Raw root-level descriptor properties, useful for capability detection
    /// (e.g. GPU-only effects that cannot run in a CPU host).
    pub props: std::collections::HashMap<String, String>,
}

#[derive(Clone)]
pub struct OfxPlugin {
    pub identifier: String,
    pub label: String,
    #[allow(dead_code)]
    pub library: PathBuf,
    /// Path to the `.ofx.bundle` root, exposed to the plugin as
    /// `OfxPluginPropFilePath` so it can locate bundled resources.
    pub bundle: PathBuf,
    #[allow(dead_code)]
    pub version: (u32, u32),
    entry: openfx::sys::core::OfxPluginEntryPoint,
    set_host: Option<unsafe extern "C" fn(*mut OfxHost)>,
    raw: *const openfx::sys::core::OfxPlugin,
}

// SAFETY: plugin entry points live in libraries kept alive by LIBRARIES.
unsafe impl Send for OfxPlugin {}
unsafe impl Sync for OfxPlugin {}

static LIBRARIES: OnceLock<Mutex<HashMap<PathBuf, Arc<Library>>>> = OnceLock::new();

fn libraries() -> &'static Mutex<HashMap<PathBuf, Arc<Library>>> {
    LIBRARIES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Plugin entry points and the globals behind them are not thread-safe. The
/// UI thread describes plugins while worker threads render and analyse frames,
/// so every call into a plugin must be serialised. Without this, two threads
/// enter CorridorKey at once and corrupt its C++ heap (STATUS_HEAP_CORRUPTION
/// or a C++ abort). The guard is deliberately held for the whole describe or
/// render sequence, not just one entry call, so actions cannot interleave.
static PLUGIN_LOCK: Mutex<()> = Mutex::new(());

fn plugin_guard() -> std::sync::MutexGuard<'static, ()> {
    PLUGIN_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Plugins are loaded once per process. Many bundles (notably CorridorKey,
/// which embeds a Python interpreter and CUDA models) corrupt their global
/// state if `kOfxActionLoad` is repeated after `kOfxActionUnload`. Keeping the
/// bundle loaded for the session also avoids re-running Describe on every
/// normal frame render.
static LOADED_PLUGINS: OnceLock<Mutex<std::collections::HashSet<usize>>> = OnceLock::new();

fn loaded_plugins() -> &'static Mutex<std::collections::HashSet<usize>> {
    LOADED_PLUGINS.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Call `kOfxActionLoad` once for a plugin. The plugin-wide guard must be held.
fn ensure_loaded(plugin: &OfxPlugin) -> Result<(), String> {
    let key = plugin.raw as usize;
    let mut loaded = loaded_plugins().lock().unwrap_or_else(|e| e.into_inner());
    if loaded.contains(&key) {
        return Ok(());
    }
    let status = unsafe { call_entry(plugin, kOfxActionLoad, 0, None, None) };
    if status != kOfxStatOK && status != 14 {
        return Err(format!("load failed: {}", status));
    }
    loaded.insert(key);
    Ok(())
}

// ---------------------------------------------------------------------------
// Plugin registry
// ---------------------------------------------------------------------------

pub const OFX_PARAM_PREFIX: &str = "ofx.";

#[derive(Default)]
struct Registry {
    discovered: bool,
    plugins: Vec<OfxPlugin>,
    descriptors: HashMap<String, OfxDescriptor>,
}

static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();

fn registry() -> &'static Mutex<Registry> {
    REGISTRY.get_or_init(|| Mutex::new(Registry::default()))
}

/// Locations searched for `.ofx` bundles.
///
/// Standard system-wide installation roots are used first; `OFX_PLUGIN_PATH`
/// can add more roots with the platform separator. There is intentionally no
/// host-specific (Natron/Resolve) search path: plugins are consumed from the
/// same directory any OFX-aware application reads.
pub fn default_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();

    // Standard OFX system locations. On Windows this is
    // C:\Program Files\Common Files\OFX (via %CommonProgramFiles%\OFX).
    #[cfg(windows)]
    {
        if let Some(pf) = std::env::var_os("CommonProgramFiles") {
            roots.push(PathBuf::from(pf).join("OFX"));
        }
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            roots.push(PathBuf::from(pf).join("Common Files").join("OFX"));
        }
        if let Some(pf) = std::env::var_os("CommonProgramFiles(x86)") {
            roots.push(PathBuf::from(pf).join("OFX"));
        }
    }
    #[cfg(target_os = "macos")]
    roots.push(PathBuf::from("/Library/Application Support/OFX"));
    #[cfg(target_os = "linux")]
    {
        roots.push(PathBuf::from("/usr/share/ofx/plugins"));
        roots.push(PathBuf::from("/usr/local/share/ofx/plugins"));
    }

    if let Ok(list) = std::env::var("OFX_PLUGIN_PATH") {
        let sep = if cfg!(windows) { ';' } else { ':' };
        for part in list.split(sep) {
            if !part.trim().is_empty() {
                roots.push(PathBuf::from(part.trim()));
            }
        }
    }
    // Several env vars can resolve to the same directory; load each bundle once.
    let mut seen = std::collections::HashSet::new();
    roots.retain(|r| seen.insert(r.clone()));
    roots
}

/// Discover plugins once and keep their descriptors in memory for the UI.
pub fn ensure_discovered() {
    let needs_discovery = !registry().lock().unwrap().discovered;
    if needs_discovery {
        let plugins = discover(&default_roots());
        let mut reg = registry().lock().unwrap();
        reg.plugins = plugins;
        reg.discovered = true;
    }
}

pub fn plugin_list() -> Vec<(String, String)> {
    ensure_discovered();
    let reg = registry().lock().unwrap();
    reg.plugins
        .iter()
        .map(|p| {
            let label = reg
                .descriptors
                .get(&p.identifier)
                .map(|d| d.label.clone())
                .filter(|label| !label.is_empty())
                .unwrap_or_else(|| p.label.clone());
            (p.identifier.clone(), plugin_list_label(&p.identifier, label))
        })
        .collect()
}

pub fn find_plugin(identifier: &str) -> Option<OfxPlugin> {
    ensure_discovered();
    registry()
        .lock()
        .unwrap()
        .plugins
        .iter()
        .find(|p| p.identifier == identifier)
        .cloned()
}

/// Return the cached descriptor without entering the plugin. Use this only
/// while the plugin-wide guard is already held.
fn cached_descriptor(identifier: &str) -> Option<OfxDescriptor> {
    registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .descriptors
        .get(identifier)
        .cloned()
}

pub fn plugin_descriptor(identifier: &str) -> Result<OfxDescriptor, String> {
    if let Some(desc) = registry()
        .lock()
        .unwrap()
        .descriptors
        .get(identifier)
        .cloned()
    {
        return Ok(desc);
    }
    if is_suppressed_ofx_plugin(identifier) {
        return Err(format!(
            "OFX plugin '{}' is not supported in Noda",
            identifier
        ));
    }
    let plugin = find_plugin(identifier)
        .ok_or_else(|| format!("OFX plugin '{}' is not installed", identifier))?;
    let desc = describe(&plugin)?;
    registry()
        .lock()
        .unwrap()
        .descriptors
        .insert(identifier.to_string(), desc.clone());
    Ok(desc)
}

pub fn plugin_has_clip(identifier: &str, clip: &str) -> bool {
    plugin_descriptor(identifier)
        .map(|d| d.clips.iter().any(|c| c == clip))
        .unwrap_or(false)
}

/// Parameters for a new OFX node: the plugin id first, then one typed Noda
/// parameter for each plugin parameter discovered from the bundle.
pub fn default_params_for(identifier: &str) -> Vec<Param> {
    let mut out = vec![Param::text("plugin", "OFX Plugin", identifier)];
    match plugin_descriptor(identifier) {
        Ok(desc) => out.extend(params_from_descriptor(&desc)),
        Err(e) => eprintln!("OFX params {}: {}", identifier, e),
    }
    out
}

pub fn params_from_descriptor(desc: &OfxDescriptor) -> Vec<Param> {
    desc.params
        .iter()
        .map(|p| {
            let key = format!("{}{}", OFX_PARAM_PREFIX, p.name);
            let label = if p.label.is_empty() {
                &p.name
            } else {
                &p.label
            };
            match p.kind.as_str() {
                k if k == kOfxParamTypeBoolean.to_str().unwrap() => {
                    Param::bool(&key, label, p.default.as_bool())
                }
                k if k == kOfxParamTypeInteger.to_str().unwrap() => {
                    let (min, max) = int_bounds(p, p.default.as_i32());
                    Param::int(&key, label, p.default.as_i32(), min, max)
                }
                k if k == kOfxParamTypeChoice.to_str().unwrap() => {
                    let options: Vec<&str> = p.choices.iter().map(String::as_str).collect();
                    // OFX Choice values are integer indices, even when the
                    // option labels look numeric (CorridorKey's Quality is
                    // "512"/"1024"/"2048"). The plugin writes the default as
                    // an int that may arrive as the string "1".
                    let selected = choice_index(&p.default, options.len());
                    Param::enumeration(&key, label, selected, &options)
                }
                k if k == kOfxParamTypeString.to_str().unwrap() => {
                    Param::text(&key, label, &p.default.as_text())
                }
                _ => {
                    let v = p.default.as_f64();
                    let (min, max) = float_bounds(p, v);
                    Param::float(&key, label, v as f32, min, max)
                }
            }
        })
        .collect()
}

/// True when the host advertises the OFX custom-interact capability.
pub fn host_supports_custom_interact() -> bool {
    with_state(|s| {
        s.prop(s.host_props)
            .and_then(|p| {
                p.get_int(kOfxParamHostPropSupportsCustomInteract.to_str().unwrap())
            })
            .unwrap_or(0)
            != 0
    })
}

/// True when a discovered parameter is an OFX push button rather than a value.
pub fn is_push_button(identifier: &str, param_name: &str) -> bool {
    plugin_descriptor(identifier)
        .map(|desc| {
            desc.params.iter().any(|p| {
                p.name == param_name && p.kind == kOfxParamTypePushButton.to_str().unwrap()
            })
        })
        .unwrap_or(false)
}

type RawEntryPoint = unsafe extern "C" fn(
    *const c_char,
    *const c_void,
    *mut c_void,
    *mut c_void,
) -> OfxStatus;

unsafe fn call_interact_entry(
    raw: usize,
    action: &CStr,
    handle: usize,
    in_args: Option<usize>,
) -> OfxStatus {
    if raw == 0 {
        return kOfxStatErrMissingHostFeature;
    }
    let entry: RawEntryPoint = std::mem::transmute(raw as *const ());
    let inp = in_args.map(|h| h as *mut c_void).unwrap_or(std::ptr::null_mut());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        entry(
            action.as_ptr(),
            handle as *const c_void,
            inp,
            std::ptr::null_mut(),
        )
    }));
    result.unwrap_or(kOfxStatErrFatal)
}

fn interact_props(
    param: Option<&str>,
    effect_instance: usize,
    frame: i32,
    fps: f64,
    width: usize,
    height: usize,
) -> PropertySet {
    let mut props = PropertySet::new();
    props.set_string(kOfxPropType.to_str().unwrap(), "OfxTypeInteract");
    props.set_pointer(
        kOfxPropEffectInstance.to_str().unwrap(),
        effect_instance as *mut c_void,
    );
    props.set_int("OfxPropIsInteractive", 1);
    props.set_double(kOfxPropTime.to_str().unwrap(), frame as f64);
    props.set_double(kOfxImageEffectPropFrameRate.to_str().unwrap(), fps);
    props.set_double(kOfxInteractPropPixelScale.to_str().unwrap(), 1.0);
    props.set_double_at(kOfxInteractPropPixelScale.to_str().unwrap(), 1, 1.0);
    for i in 0..3 {
        props.set_double_at(kOfxInteractPropBackgroundColour.to_str().unwrap(), i, 0.0);
    }
    props.set_double(kOfxImageEffectPropRenderScale.to_str().unwrap(), 1.0);
    props.set_double_at(kOfxImageEffectPropRenderScale.to_str().unwrap(), 1, 1.0);
    props.set_int(kOfxImageEffectPropProjectSize.to_str().unwrap(), width as i32);
    props.set_int_at(
        kOfxImageEffectPropProjectSize.to_str().unwrap(),
        1,
        height as i32,
    );
    if let Some(name) = param {
        props.set_string(kOfxInteractPropSlaveToParam.to_str().unwrap(), name);
    }
    props
}

/// Create the custom parameter interacts advertised by a plugin. No OpenGL
/// drawing is attempted here: Noda owns the widget that hosts the control. The
/// lifecycle callbacks let the plugin allocate and later release interact data,
/// and the InteractSuite gives it a real redraw/property-set path.
unsafe fn create_custom_interacts(
    effect_instance: usize,
    frame: i32,
    fps: f64,
    width: usize,
    height: usize,
) -> Vec<(usize, usize)> {
    let entries: Vec<(String, usize)> = with_state(|s| {
        s.interact_entries
            .iter()
            .map(|(name, entry)| (name.clone(), *entry))
            .collect()
    });
    let mut created = Vec::new();
    for (param, entry) in entries {
        let descriptor = interact_props(Some(&param), effect_instance, frame, fps, width, height);
        let dh = with_state(|s| s.put_prop(descriptor));
        let status = call_interact_entry(entry, kOfxActionDescribeInteract, dh, None);
        if status != kOfxStatOK && status != 14 {
            continue;
        }
        let instance = interact_props(Some(&param), effect_instance, frame, fps, width, height);
        let (ih, _) = with_state(|s| {
            let handle = s.handle();
            let prop_handle = s.put_prop(instance);
            s.interact_props.insert(handle, prop_handle);
            (handle, prop_handle)
        });
        let status = call_interact_entry(entry, kOfxActionCreateInstanceInteract, ih, None);
        if status == kOfxStatOK || status == 14 {
            created.push((ih, entry));
        } else {
            with_state(|s| {
                s.interact_props.remove(&ih);
            });
        }
    }
    created
}

unsafe fn destroy_custom_interacts(interacts: &[(usize, usize)]) {
    for (handle, entry) in interacts {
        let _ = call_interact_entry(*entry, kOfxActionDestroyInstanceInteract, *handle, None);
        with_state(|s| {
            s.interact_props.remove(handle);
        });
    }
}

/// Press an OFX push-button parameter. A short-lived instance is created, the
/// standard Begin/InstanceChanged/End bracket is sent with the button name in
/// `OfxPropName`, then the instance is destroyed. This is how plugins such as
/// Mocha Pro expose "Launch UI" and similar host actions.
pub fn press_push_button(node: &crate::model::Node, key: &str, frame: i32) -> Result<(), String> {
    let identifier = node.t("plugin");
    if identifier.trim().is_empty() {
        return Err("no OFX plugin selected".into());
    }
    let plugin = find_plugin(&identifier)
        .ok_or_else(|| format!("OFX plugin '{}' is not installed", identifier))?;
    if is_suppressed_ofx_plugin(&identifier) {
        return Err(format!("OFX plugin '{}' is not supported in Noda", identifier));
    }
    let _guard = plugin_guard();
    ensure_host(&plugin);
    ensure_loaded(&plugin)?;
    let desc = plugin_descriptor(&identifier)?;
    // Refresh the thread-local descriptor state so custom interact entry points
    // are available even when the descriptor came from the discovery cache.
    let _ = describe_inner(&plugin)?;
    let name = key.strip_prefix(OFX_PARAM_PREFIX).unwrap_or(key).to_string();
    if !is_push_button(&identifier, &name) {
        return Err(format!("{} is not a push-button parameter", name));
    }
    let mut values = Vec::new();
    for p in &desc.params {
        let full = format!("{}{}", OFX_PARAM_PREFIX, p.name);
        if let Some(param) = node.param(&full) {
            values.push((p.name.as_str(), value_for_param(param, p)));
        }
    }
    let time = frame as f64;
    let fps = 24.0;
    let (width, height) = (1920usize, 1080usize);
    let mut in_args = PropertySet::new();
    in_args.set_string(kOfxPropName.to_str().unwrap(), &identifier);
    in_args.set_string(
        kOfxImageEffectPropContext.to_str().unwrap(),
        kOfxImageEffectContextFilter.to_str().unwrap(),
    );
    let in_h = with_state(|s| s.put_prop(in_args));
    let instance = with_state(|s| {
        let instance = s.handle();
        let mut props = PropertySet::new();
        props.set_string(kOfxPropType.to_str().unwrap(), "OfxTypeImageEffectInstance");
        if let Some(p) = plugin.bundle.to_str() {
            props.set_string(kOfxPluginPropFilePath.to_str().unwrap(), p);
        }
        props.set_string(
            kOfxImageEffectPropContext.to_str().unwrap(),
            kOfxImageEffectContextFilter.to_str().unwrap(),
        );
        props.set_int("OfxPropIsInteractive", 1);
        props.set_pointer(kOfxPropInstanceData.to_str().unwrap(), std::ptr::null_mut());
        props.set_pointer(
            kOfxImageEffectPropPluginHandle.to_str().unwrap(),
            plugin.raw as *mut c_void,
        );
        props.set_double(kOfxPropTime.to_str().unwrap(), time);
        props.set_double(kOfxImageEffectPropFrameRate.to_str().unwrap(), fps);
        props.set_double(kOfxImageEffectPropProjectSize.to_str().unwrap(), width as f64);
        props.set_double_at(kOfxImageEffectPropProjectSize.to_str().unwrap(), 1, height as f64);
        props.set_double(kOfxImageEffectPropProjectExtent.to_str().unwrap(), width as f64);
        props.set_double_at(kOfxImageEffectPropProjectExtent.to_str().unwrap(), 1, height as f64);
        props.set_double(kOfxImageEffectPropProjectOffset.to_str().unwrap(), 0.0);
        props.set_double_at(kOfxImageEffectPropProjectOffset.to_str().unwrap(), 1, 0.0);
        props.set_double(kOfxImageEffectPropProjectPixelAspectRatio.to_str().unwrap(), 1.0);
        props.set_double(kOfxImageEffectInstancePropEffectDuration.to_str().unwrap(), 1.0);
        props.set_ints(kOfxImageEffectPropFrameRange.to_str().unwrap(), &[0, 100000]);
        props.set_double(kOfxImageEffectPropFrameStep.to_str().unwrap(), 1.0);
        let props_h = s.put_prop(props);
        let params_h = s.put_prop(PropertySet::new());
        let mut clip_handles = HashMap::new();
        let mut clip_names = HashMap::new();
        for clip in &desc.clips {
            let mut cp = PropertySet::new();
            cp.set_string(kOfxPropType.to_str().unwrap(), "OfxTypeClip");
            cp.set_string(kOfxPropName.to_str().unwrap(), clip);
            cp.set_string(
                kOfxImageEffectPropPixelDepth.to_str().unwrap(),
                kOfxBitDepthFloat.to_str().unwrap(),
            );
            cp.set_string(
                kOfxImageEffectPropComponents.to_str().unwrap(),
                kOfxImageComponentRGBA.to_str().unwrap(),
            );
            let h = s.put_prop(cp);
            clip_handles.insert(clip.clone(), h);
            clip_names.insert(h, clip.clone());
        }
        s.active_descriptor = None;
        s.instances.insert(
            instance,
            Instance {
                props: props_h,
                params: params_h,
                clip_handles,
                clip_names,
            },
        );
        s.time = time;
        s.fps = fps;
        s.width = width;
        s.height = height;
        s.param_handle_map.clear();
        s.param_name_handles.clear();
        for (i, p) in desc.params.iter().enumerate() {
            let value = values
                .iter()
                .find(|(n, _)| *n == p.name)
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| p.default.clone());
            let mut pp = PropertySet::new();
            pp.set_string(kOfxPropType.to_str().unwrap(), &p.kind);
            pp.set_string(kOfxParamPropType.to_str().unwrap(), &p.kind);
            pp.set_string(kOfxPropName.to_str().unwrap(), &p.name);
            pp.set_string(kOfxPropLabel.to_str().unwrap(), &p.label);
            let descriptor = s.put_prop(pp);
            s.param_states.insert(
                p.name.clone(),
                ParamState {
                    kind: p.kind.clone(),
                    value,
                    descriptor,
                },
            );
            let handle = 0x2000 + i;
            s.param_handle_map.insert(handle, p.name.clone());
            s.param_name_handles.insert(p.name.clone(), handle);
        }
        s.active_descriptor = None;
        instance
    });
    let status = unsafe { call_entry(&plugin, kOfxActionCreateInstance, instance, Some(in_h), None) };
    if status != kOfxStatOK && status != 14 {
        return Err(format!("create instance failed: {}", status));
    }
    let interact_instances = unsafe {
        create_custom_interacts(instance, frame, 24.0, 1920, 1080)
    };
    let mut args = PropertySet::new();
    args.set_string(kOfxPropName.to_str().unwrap(), &name);
    args.set_string(
        kOfxPropChangeReason.to_str().unwrap(),
        kOfxChangeUserEdited.to_str().unwrap(),
    );
    args.set_double(kOfxPropTime.to_str().unwrap(), time);
    let args_h = with_state(|s| s.put_prop(args));
    unsafe {
        let _ = call_entry(
            &plugin,
            kOfxActionBeginInstanceChanged,
            instance,
            Some(args_h),
            None,
        );
        let status = call_entry(
            &plugin,
            kOfxActionInstanceChanged,
            instance,
            Some(args_h),
            None,
        );
        let _ = call_entry(
            &plugin,
            kOfxActionEndInstanceChanged,
            instance,
            Some(args_h),
            None,
        );
        destroy_custom_interacts(&interact_instances);
        let _ = call_entry(&plugin, kOfxActionDestroyInstance, instance, None, None);
        if status != kOfxStatOK && status != 14 {
            return Err(format!("push-button action failed: {}", status));
        }
    }
    Ok(())
}

impl OfxValue {
    fn as_bool(&self) -> bool {
        match self {
            OfxValue::Bool(v) => *v,
            OfxValue::Integer(v) => *v != 0,
            OfxValue::Double(v) => *v != 0.0,
            OfxValue::String(v) => v == "true" || v == "1",
        }
    }
    fn as_i32(&self) -> i32 {
        match self {
            OfxValue::Integer(v) => *v,
            OfxValue::Double(v) => *v as i32,
            OfxValue::Bool(v) => *v as i32,
            OfxValue::String(v) => v.parse().unwrap_or(0),
        }
    }
    fn as_f64(&self) -> f64 {
        match self {
            OfxValue::Double(v) => *v,
            OfxValue::Integer(v) => *v as f64,
            OfxValue::Bool(v) => *v as u8 as f64,
            OfxValue::String(v) => v.parse().unwrap_or(0.0),
        }
    }
    fn as_text(&self) -> String {
        match self {
            OfxValue::String(v) => v.clone(),
            _ => self.as_f64().to_string(),
        }
    }
}

fn float_bounds(desc: &OfxParamDesc, default: f64) -> (f32, f32) {
    let d = default as f32;
    let lo = desc.min.map(|v| v as f32).unwrap_or_else(|| {
        if d.abs() > 1.0 {
            d - d.abs().max(1.0)
        } else {
            -1.0
        }
    });
    let hi = desc.max.map(|v| v as f32).unwrap_or_else(|| {
        if d.abs() > 1.0 {
            d + d.abs().max(1.0)
        } else {
            1.0
        }
    });
    if !lo.is_finite() || !hi.is_finite() || hi <= lo {
        (d - 1.0, d + 1.0)
    } else {
        (lo, hi)
    }
}

fn int_bounds(desc: &OfxParamDesc, default: i32) -> (i32, i32) {
    let (lo, hi) = float_bounds(desc, default as f64);
    (lo as i32, hi as i32)
}

/// Resolve an OFX Choice default/value to a safe option index. `get_int`
/// accepts both int and numeric-string defaults, so plugins that write the
/// index as a string still behave correctly.
fn choice_index(value: &OfxValue, option_count: usize) -> usize {
    if option_count == 0 {
        0
    } else {
        value
            .as_i32()
            .max(0)
            .min(option_count.saturating_sub(1) as i32) as usize
    }
}

/// Convert an inspector value back to the OFX parameter type declared by the
/// plugin. OFX Choice parameters are **integer** indices into the option list;
/// sending the option string would make plugins that read an int see a pointer
/// fragment (CorridorKey then aborts with "Invalid quality").
pub fn value_for_param(param: &Param, desc: &OfxParamDesc) -> OfxValue {
    let as_choice = desc.kind.as_str() == kOfxParamTypeChoice.to_str().unwrap();
    let as_int = desc.kind.as_str() == kOfxParamTypeInteger.to_str().unwrap();
    let as_bool = desc.kind.as_str() == kOfxParamTypeBoolean.to_str().unwrap();
    let as_string = desc.kind.as_str() == kOfxParamTypeString.to_str().unwrap();
    let clamp_choice = |i: usize| i.min(desc.choices.len().saturating_sub(1)) as i32;

    match &param.value {
        NodeValue::Float(v) => {
            if as_choice {
                OfxValue::Integer(choice_index(
                    &OfxValue::Integer(*v as i32),
                    desc.choices.len(),
                ) as i32)
            } else {
                OfxValue::Double(*v as f64)
            }
        }
        NodeValue::Int(v) => {
            if as_string {
                OfxValue::String(v.to_string())
            } else if as_choice {
                OfxValue::Integer(choice_index(
                    &OfxValue::Integer(*v),
                    desc.choices.len(),
                ) as i32)
            } else if as_int {
                OfxValue::Integer(*v)
            } else {
                OfxValue::Double(*v as f64)
            }
        }
        NodeValue::Bool(v) => {
            if as_string {
                OfxValue::String(v.to_string())
            } else {
                OfxValue::Bool(*v)
            }
        }
        NodeValue::Enum(i) => {
            if as_choice {
                OfxValue::Integer(clamp_choice(*i))
            } else if as_int {
                OfxValue::Integer(*i as i32)
            } else if as_string {
                OfxValue::String(i.to_string())
            } else {
                OfxValue::Double(*i as f64)
            }
        }
        NodeValue::Color(c) => OfxValue::Double(c[0] as f64),
        NodeValue::Vec2(v) => OfxValue::Double(v[0] as f64),
        NodeValue::Points(_) => OfxValue::String(String::new()),
        NodeValue::Text(t) => {
            if as_choice {
                // Numeric option labels (CorridorKey's "512"/"1024"/"2048")
                // must be matched as labels before being parsed as indices,
                // otherwise "1024" becomes index 1024 and clamps to the last
                // quality instead of the one the user selected.
                let index = desc
                    .choices
                    .iter()
                    .position(|c| c == t)
                    .map(|i| i as i32)
                    .or_else(|| t.parse::<i32>().ok())
                    .unwrap_or(0);
                OfxValue::Integer(choice_index(
                    &OfxValue::Integer(index),
                    desc.choices.len(),
                ) as i32)
            } else if as_string {
                OfxValue::String(t.clone())
            } else if as_bool {
                OfxValue::Bool(t == "true" || t == "1")
            } else if as_int {
                OfxValue::Integer(t.parse().unwrap_or(0))
            } else {
                OfxValue::Double(t.parse().unwrap_or(0.0))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Per-thread host state
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct ParamState {
    kind: String,
    value: OfxValue,
    descriptor: usize,
}

struct ImageBuf {
    pixels: Box<[f32]>,
    width: usize,
    height: usize,
}

struct Instance {
    props: usize,
    params: usize,
    clip_handles: HashMap<String, usize>,
    clip_names: HashMap<usize, String>,
}

struct State {
    next: usize,
    props: HashMap<usize, PropertySet>,
    images: HashMap<usize, ImageBuf>,
    instances: HashMap<usize, Instance>,
    param_defs: Vec<OfxParamDesc>,
    clip_defs: Vec<String>,
    descriptor_clips: HashMap<String, usize>,
    descriptor_clip_names: HashMap<usize, String>,
    time: f64,
    fps: f64,
    width: usize,
    height: usize,
    input_images: HashMap<String, Image>,
    clip_images: HashMap<String, usize>,
    output_image: Option<usize>,
    messages: Vec<String>,
    abort: bool,
    host_props: usize,
    host_struct: *mut OfxHost,
    active_descriptor: Option<usize>,
    param_states: HashMap<String, ParamState>,
    param_handle_map: HashMap<usize, String>,
    param_name_handles: HashMap<String, usize>,
    param_desc_handles: HashMap<String, usize>,
    /// Param name -> custom OFX interact entry point advertised during Describe.
    interact_entries: HashMap<String, usize>,
    /// Interact handle -> its property set handle.
    interact_props: HashMap<usize, usize>,
    suites: Option<Suites>,
}

unsafe fn lookup_property_set(handle: usize) -> *mut PropertySet {
    with_state(|s| {
        s.props
            .get_mut(&handle)
            .map(|p| p as *mut PropertySet)
            .unwrap_or(std::ptr::null_mut())
    })
}

impl State {
    fn new() -> Self {
        properties::set_lookup(lookup_property_set);
        let mut s = State {
            next: 0x1000,
            props: HashMap::new(),
            images: HashMap::new(),
            instances: HashMap::new(),
            param_defs: Vec::new(),
            clip_defs: Vec::new(),
            descriptor_clips: HashMap::new(),
            descriptor_clip_names: HashMap::new(),
            time: 0.0,
            fps: 24.0,
            width: 1,
            height: 1,
            input_images: HashMap::new(),
            clip_images: HashMap::new(),
            output_image: None,
            messages: Vec::new(),
            abort: false,
            host_props: 0,
            host_struct: std::ptr::null_mut(),
            active_descriptor: None,
            param_states: HashMap::new(),
            param_handle_map: HashMap::new(),
            param_name_handles: HashMap::new(),
            param_desc_handles: HashMap::new(),
            interact_entries: HashMap::new(),
            interact_props: HashMap::new(),
            suites: None,
        };
        let mut host = PropertySet::new();
        host.set_string(kOfxPropType.to_str().unwrap(), "OfxTypeHost");
        host.set_string(kOfxPropName.to_str().unwrap(), "Noda");
        host.set_string(kOfxPropLabel.to_str().unwrap(), "Noda");
        host.set_ints(kOfxPropVersion.to_str().unwrap(), &[0, 1, 0]);
        host.set_string(kOfxPropVersionLabel.to_str().unwrap(), "0.1");
        host.set_ints(kOfxPropAPIVersion.to_str().unwrap(), &[1, 4]);
        host.set_pointer(kOfxPropHostOSHandle.to_str().unwrap(), std::ptr::null_mut());

        // Required by the OFX support library's host validation.
        host.set_int(kOfxImageEffectHostPropIsBackground.to_str().unwrap(), 0);
        host.set_int(kOfxImageEffectPropSupportsOverlays.to_str().unwrap(), 0);
        host.set_int(
            kOfxImageEffectPropSupportsMultiResolution.to_str().unwrap(),
            1,
        );
        host.set_int(kOfxImageEffectPropSupportsTiles.to_str().unwrap(), 1);
        host.set_int(kOfxImageEffectPropTemporalClipAccess.to_str().unwrap(), 0);
        host.set_int(
            kOfxImageEffectPropSupportsMultipleClipDepths
                .to_str()
                .unwrap(),
            0,
        );
        host.set_int(
            kOfxImageEffectPropSupportsMultipleClipPARs
                .to_str()
                .unwrap(),
            0,
        );
        host.set_int(kOfxImageEffectPropSetableFrameRate.to_str().unwrap(), 0);
        host.set_int(kOfxImageEffectPropSetableFielding.to_str().unwrap(), 0);
        host.set_int(
            kOfxParamHostPropSupportsStringAnimation.to_str().unwrap(),
            0,
        );
        // Minimal host support: the InteractSuite and custom-interact lifecycle
        // are available. Drawing is driven by Noda's own widgets; plugins may
        // also use an OFX push button to open a plugin-owned window.
        host.set_int(kOfxParamHostPropSupportsCustomInteract.to_str().unwrap(), 1);
        host.set_int(
            kOfxParamHostPropSupportsChoiceAnimation.to_str().unwrap(),
            0,
        );
        host.set_int(kOfxParamHostPropSupportsStrChoice.to_str().unwrap(), 0);
        host.set_int(
            kOfxParamHostPropSupportsStrChoiceAnimation
                .to_str()
                .unwrap(),
            0,
        );
        host.set_int(
            kOfxParamHostPropSupportsBooleanAnimation.to_str().unwrap(),
            0,
        );
        host.set_int(
            kOfxParamHostPropSupportsCustomAnimation.to_str().unwrap(),
            0,
        );
        host.set_int(kOfxParamHostPropMaxParameters.to_str().unwrap(), 10000);
        host.set_int(kOfxParamHostPropMaxPages.to_str().unwrap(), 100);
        host.set_ints(
            kOfxParamHostPropPageRowColumnCount.to_str().unwrap(),
            &[1, 1],
        );
        host.set_string(
            kOfxImageEffectPropSupportedComponents.to_str().unwrap(),
            kOfxImageComponentRGBA.to_str().unwrap(),
        );
        host.set_strings(
            kOfxImageEffectPropSupportedContexts.to_str().unwrap(),
            &[
                kOfxImageEffectContextGenerator.to_str().unwrap(),
                kOfxImageEffectContextFilter.to_str().unwrap(),
                kOfxImageEffectContextTransition.to_str().unwrap(),
                kOfxImageEffectContextPaint.to_str().unwrap(),
                kOfxImageEffectContextGeneral.to_str().unwrap(),
                kOfxImageEffectContextRetimer.to_str().unwrap(),
            ],
        );
        host.set_string(
            kOfxImageEffectPropSupportedPixelDepths.to_str().unwrap(),
            kOfxBitDepthFloat.to_str().unwrap(),
        );

        // Optional capabilities and compatibility hints.
        host.set_int(
            kOfxImageEffectInstancePropSequentialRender
                .to_str()
                .unwrap(),
            0,
        );
        host.set_int(kOfxImageEffectPropRenderQualityDraft.to_str().unwrap(), 0);
        host.set_int("OfxImageEffectPropOpenGLRenderSupported", 0);
        host.set_string(
            kOfxImageEffectHostPropNativeOrigin.to_str().unwrap(),
            kOfxHostNativeOriginBottomLeft.to_str().unwrap(),
        );
        host.set_string("OfxImageEffectPropOpenCLRenderSupported", "false");
        host.set_string("OfxImageEffectPropCudaRenderSupported", "false");
        host.set_string("OfxImageEffectPropCudaStreamSupported", "false");
        host.set_string("OfxImageEffectPropMetalRenderSupported", "false");
        // Renderer plugins query these during Describe to decide which paths
        // they can use. Advertise a CPU-only host explicitly.
        host.set_string(
            kOfxImageEffectPropColourManagementStyle.to_str().unwrap(),
            "OfxColourManagementStyleNone",
        );
        host.set_int("OfxImageEffectPropOpenCLEnabled", 0);
        host.set_int("OfxImageEffectPropCudaEnabled", 0);
        host.set_int("OfxImageEffectPropMetalEnabled", 0);
        host.set_pointer("OfxImageEffectPropOpenCLCommandQueue", std::ptr::null_mut());
        host.set_pointer("OfxImageEffectPropCudaStream", std::ptr::null_mut());
        host.set_pointer("OfxImageEffectPropMetalCommandQueue", std::ptr::null_mut());
        host.set_int("uk.co.thefoundry.OfxImageEffectPropMultiPlanar", 0);
        host.set_int(
            kOfxParamHostPropSupportsParametricAnimation
                .to_str()
                .unwrap(),
            0,
        );
        host.set_int("FnOfxImageEffectCanTransform", 0);
        host.set_string(
            kOfxImageEffectPropPixelDepth.to_str().unwrap(),
            kOfxBitDepthFloat.to_str().unwrap(),
        );
        host.set_string(
            kOfxImageEffectPropComponents.to_str().unwrap(),
            kOfxImageComponentRGBA.to_str().unwrap(),
        );
        host.set_string(
            kOfxImageEffectPropPreMultiplication.to_str().unwrap(),
            kOfxImagePreMultiplied.to_str().unwrap(),
        );
        s.host_props = s.put_prop(host);
        let host_struct = Box::into_raw(Box::new(OfxHost {
            host: s.host_props as *mut _,
            fetchSuite: Some(fetch_suite),
        }));
        s.host_struct = host_struct;
        s
    }

    fn handle(&mut self) -> usize {
        let h = self.next;
        self.next += 1;
        h
    }
    fn put_prop(&mut self, p: PropertySet) -> usize {
        let h = self.handle();
        self.props.insert(h, p);
        h
    }
    fn prop(&self, h: usize) -> Option<&PropertySet> {
        self.props.get(&h)
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::new());
}

fn with_state<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn key(p: *const c_char) -> Option<String> {
    if p.is_null() {
        None
    } else {
        unsafe { CStr::from_ptr(p) }
            .to_str()
            .ok()
            .map(str::to_owned)
    }
}

fn str_param(p: *const c_char) -> String {
    key(p).unwrap_or_default()
}

fn handle_of<T>(p: *const T) -> usize {
    p as usize
}

// ---------------------------------------------------------------------------
// Host suites: memory, message, multithread, timeline, progress
// ---------------------------------------------------------------------------

unsafe extern "C" fn memory_alloc(
    _handle: *mut c_void,
    n_bytes: usize,
    out: *mut *mut c_void,
) -> OfxStatus {
    if out.is_null() {
        return kOfxStatErrBadHandle;
    }
    let layout = std::alloc::Layout::from_size_align(n_bytes.max(1), 8).unwrap();
    let ptr = std::alloc::alloc(layout);
    if ptr.is_null() {
        return kOfxStatErrMemory;
    }
    *out = ptr as *mut c_void;
    kOfxStatOK
}

unsafe extern "C" fn memory_free(ptr: *mut c_void) -> OfxStatus {
    if ptr.is_null() {
        return kOfxStatErrBadHandle;
    }
    // OFX memory blocks are opaque; freeing without the original size is not
    // possible with a sized deallocator. Leaking is safer than UB.
    kOfxStatOK
}

unsafe extern "C" fn message(
    _handle: *mut c_void,
    message_type: *const c_char,
    _id: *const c_char,
    format: *const c_char,
) -> OfxStatus {
    let kind = str_param(message_type);
    let text = str_param(format);
    if std::env::var_os("NODA_OFX_TRACE").is_some() {
        eprintln!("OFX message [{}] {}", kind, text);
    }
    if kind == kOfxMessageLog.to_str().unwrap() {
        with_state(|s| s.messages.push(text));
    }
    kOfxStatOK
}

unsafe extern "C" fn multi_thread(
    func: openfx::sys::multi_thread::OfxThreadFunctionV1,
    n_threads: c_uint,
    arg: *mut c_void,
) -> OfxStatus {
    let Some(func) = func else {
        return kOfxStatErrBadHandle;
    };
    for i in 0..n_threads.max(1) {
        func(i, n_threads.max(1), arg);
    }
    kOfxStatOK
}
unsafe extern "C" fn multi_thread_num_cpus(n: *mut c_uint) -> OfxStatus {
    if !n.is_null() {
        *n = 1;
    }
    kOfxStatOK
}
unsafe extern "C" fn multi_thread_index(i: *mut c_uint) -> OfxStatus {
    if !i.is_null() {
        *i = 0;
    }
    kOfxStatOK
}
unsafe extern "C" fn multi_thread_spawned() -> c_int {
    0
}

unsafe extern "C" fn timeline_get_time(_instance: *mut c_void, time: *mut f64) -> OfxStatus {
    if !time.is_null() {
        *time = with_state(|s| s.time);
    }
    kOfxStatOK
}
unsafe extern "C" fn timeline_get_bounds(
    _instance: *mut c_void,
    first: *mut f64,
    last: *mut f64,
) -> OfxStatus {
    if !first.is_null() {
        *first = 0.0;
    }
    if !last.is_null() {
        *last = 100000.0;
    }
    kOfxStatOK
}
unsafe extern "C" fn timeline_goto_time(_instance: *mut c_void, _time: f64) -> OfxStatus {
    kOfxStatOK
}

unsafe extern "C" fn dummy_fn() -> OfxStatus {
    kOfxStatOK
}
const DUMMY_FN: unsafe extern "C" fn() -> OfxStatus = dummy_fn;

const MESSAGE_FN: unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    *const c_char,
    *const c_char,
) -> OfxStatus = message;

unsafe extern "C" fn interact_swap_buffers(
    _handle: *mut openfx::sys::interact::OfxInteract,
) -> OfxStatus {
    // Noda draws custom parameters through its own widgets. A plugin request to
    // swap an OpenGL buffer is accepted without touching a foreign GL context.
    kOfxStatOK
}

unsafe extern "C" fn interact_redraw(
    handle: *mut openfx::sys::interact::OfxInteract,
) -> OfxStatus {
    let trace = std::env::var_os("NODA_OFX_TRACE").is_some();
    if trace {
        eprintln!("OFX interact redraw requested for {:?}", handle);
    }
    kOfxStatOK
}

unsafe extern "C" fn interact_get_property_set(
    handle: *mut openfx::sys::interact::OfxInteract,
    property: *mut OfxPropertySetHandle,
) -> OfxStatus {
    if property.is_null() {
        return kOfxStatErrBadHandle;
    }
    let prop = with_state(|s| {
        s.interact_props
            .get(&(handle as usize))
            .copied()
            .filter(|h| s.props.contains_key(h))
            .unwrap_or(0)
    });
    *property = prop as OfxPropertySetHandle;
    if prop == 0 {
        kOfxStatErrBadHandle
    } else {
        kOfxStatOK
    }
}

struct Suites {
    property: &'static openfx::sys::property::OfxPropertySuiteV1,
    image_effect: Box<OfxImageEffectSuiteV1>,
    parameter: Box<OfxParameterSuiteV1>,
    interact: Box<openfx::sys::interact::OfxInteractSuiteV1>,
    memory: Box<openfx::sys::memory::OfxMemorySuiteV1>,
    message: Box<openfx::sys::message::OfxMessageSuiteV1>,
    multi_thread: Box<openfx::sys::multi_thread::OfxMultiThreadSuiteV1>,
    time_line: Box<openfx::sys::time_line::OfxTimeLineSuiteV1>,
    progress: Box<openfx::sys::progress::OfxProgressSuiteV1>,
    parametric: Box<openfx::sys::parametric_param::OfxParametricParameterSuiteV1>,
    opengl: Box<openfx::sys::gpu_render::OfxImageEffectOpenGLRenderSuiteV1>,
    message_v2: Box<openfx::sys::message::OfxMessageSuiteV2>,
    progress_v2: Box<openfx::sys::progress::OfxProgressSuiteV2>,
}

unsafe extern "C" fn par_get_value(
    _p: openfx::sys::param::OfxParamHandle,
    _c: c_int,
    _t: f64,
    _pos: f64,
    out: *mut f64,
) -> OfxStatus {
    if !out.is_null() {
        *out = 0.0;
    }
    kOfxStatOK
}
unsafe extern "C" fn par_get_n(
    _p: openfx::sys::param::OfxParamHandle,
    _c: c_int,
    _t: f64,
    out: *mut c_int,
) -> OfxStatus {
    if !out.is_null() {
        *out = 0;
    }
    kOfxStatOK
}
unsafe extern "C" fn par_get_nth(
    _p: openfx::sys::param::OfxParamHandle,
    _c: c_int,
    _t: f64,
    _n: c_int,
    key: *mut f64,
    value: *mut f64,
) -> OfxStatus {
    if !key.is_null() {
        *key = 0.0;
    }
    if !value.is_null() {
        *value = 0.0;
    }
    kOfxStatOK
}
unsafe extern "C" fn par_set_nth(
    _p: openfx::sys::param::OfxParamHandle,
    _c: c_int,
    _t: f64,
    _n: c_int,
    _k: f64,
    _v: f64,
    _a: bool,
) -> OfxStatus {
    kOfxStatOK
}
unsafe extern "C" fn par_add(
    _p: openfx::sys::param::OfxParamHandle,
    _c: c_int,
    _t: f64,
    _k: f64,
    _v: f64,
    _a: bool,
) -> OfxStatus {
    kOfxStatOK
}
unsafe extern "C" fn par_delete(
    _p: openfx::sys::param::OfxParamHandle,
    _c: c_int,
    _n: c_int,
) -> OfxStatus {
    kOfxStatOK
}
unsafe extern "C" fn par_delete_all(
    _p: openfx::sys::param::OfxParamHandle,
    _c: c_int,
) -> OfxStatus {
    kOfxStatOK
}

fn build_suites() -> Suites {
    let parameter = OfxParameterSuiteV1 {
        paramDefine: Some(param_define),
        paramGetHandle: Some(param_get_handle),
        paramSetGetPropertySet: Some(param_set_get_property_set),
        paramGetPropertySet: Some(param_get_property_set),
        paramGetValue: Some(unsafe { std::mem::transmute::<ParamFn, _>(param_get_value) }),
        paramGetValueAtTime: Some(unsafe {
            std::mem::transmute::<ParamTimeFn, _>(param_get_value_at_time)
        }),
        paramGetDerivative: Some(unsafe { std::mem::transmute::<_, _>(DUMMY_FN) }),
        paramGetIntegral: Some(unsafe { std::mem::transmute::<_, _>(DUMMY_FN) }),
        paramSetValue: Some(unsafe { std::mem::transmute::<ParamFn, _>(param_set_value) }),
        paramSetValueAtTime: Some(unsafe {
            std::mem::transmute::<ParamTimeFn, _>(param_set_value_at_time)
        }),
        paramGetNumKeys: Some(param_get_num_keys),
        paramGetKeyTime: Some(param_get_key_time),
        paramGetKeyIndex: Some(unsafe { std::mem::transmute::<_, _>(DUMMY_FN) }),
        paramDeleteKey: Some(param_delete_key),
        paramDeleteAllKeys: Some(param_delete_all_keys),
        paramCopy: Some(unsafe { std::mem::transmute::<_, _>(DUMMY_FN) }),
        paramEditBegin: Some(param_edit_begin),
        paramEditEnd: Some(param_edit_end),
    };
    Suites {
        property: &PROPERTY_SUITE,
        image_effect: Box::new(OfxImageEffectSuiteV1 {
            getPropertySet: Some(ie_get_property_set),
            getParamSet: Some(ie_get_param_set),
            clipDefine: Some(ie_clip_define),
            clipGetHandle: Some(ie_clip_get_handle),
            clipGetPropertySet: Some(ie_clip_get_property_set),
            clipGetImage: Some(ie_clip_get_image),
            clipReleaseImage: Some(ie_clip_release_image),
            clipGetRegionOfDefinition: Some(ie_clip_rod),
            abort: Some(ie_abort),
            imageMemoryAlloc: Some(image_memory_alloc),
            imageMemoryFree: Some(image_memory_free),
            imageMemoryLock: Some(image_memory_lock),
            imageMemoryUnlock: Some(image_memory_unlock),
        }),
        parameter: Box::new(parameter),
        interact: Box::new(openfx::sys::interact::OfxInteractSuiteV1 {
            interactSwapBuffers: Some(interact_swap_buffers),
            interactRedraw: Some(interact_redraw),
            interactGetPropertySet: Some(interact_get_property_set),
        }),
        memory: Box::new(openfx::sys::memory::OfxMemorySuiteV1 {
            memoryAlloc: Some(memory_alloc),
            memoryFree: Some(memory_free),
        }),
        message: Box::new(openfx::sys::message::OfxMessageSuiteV1 {
            message: Some(unsafe { std::mem::transmute::<_, _>(MESSAGE_FN) }),
        }),
        multi_thread: Box::new(openfx::sys::multi_thread::OfxMultiThreadSuiteV1 {
            multiThread: Some(multi_thread),
            multiThreadNumCPUs: Some(multi_thread_num_cpus),
            multiThreadIndex: Some(multi_thread_index),
            multiThreadIsSpawnedThread: Some(multi_thread_spawned),
            mutexCreate: Some(unsafe { std::mem::transmute::<_, _>(DUMMY_FN) }),
            mutexDestroy: Some(unsafe { std::mem::transmute::<_, _>(DUMMY_FN) }),
            mutexLock: Some(unsafe { std::mem::transmute::<_, _>(DUMMY_FN) }),
            mutexUnLock: Some(unsafe { std::mem::transmute::<_, _>(DUMMY_FN) }),
            mutexTryLock: Some(unsafe { std::mem::transmute::<_, _>(DUMMY_FN) }),
        }),
        time_line: Box::new(openfx::sys::time_line::OfxTimeLineSuiteV1 {
            getTime: Some(timeline_get_time),
            gotoTime: Some(timeline_goto_time),
            getTimeBounds: Some(timeline_get_bounds),
        }),
        parametric: Box::new(
            openfx::sys::parametric_param::OfxParametricParameterSuiteV1 {
                parametricParamGetValue: Some(par_get_value),
                parametricParamGetNControlPoints: Some(par_get_n),
                parametricParamGetNthControlPoint: Some(par_get_nth),
                parametricParamSetNthControlPoint: Some(par_set_nth),
                parametricParamAddControlPoint: Some(par_add),
                parametricParamDeleteControlPoint: Some(par_delete),
                parametricParamDeleteAllControlPoints: Some(par_delete_all),
            },
        ),
        opengl: Box::new(unsafe { std::mem::zeroed() }),
        message_v2: Box::new(openfx::sys::message::OfxMessageSuiteV2 {
            message: Some(unsafe { std::mem::transmute::<_, _>(MESSAGE_FN) }),
            setPersistentMessage: Some(unsafe { std::mem::transmute::<_, _>(DUMMY_FN) }),
            clearPersistentMessage: Some(unsafe { std::mem::transmute::<_, _>(DUMMY_FN) }),
        }),
        progress_v2: Box::new(openfx::sys::progress::OfxProgressSuiteV2 {
            progressStart: Some(progress_start_v2),
            progressUpdate: Some(progress_update),
            progressEnd: Some(progress_end),
        }),
        progress: Box::new(openfx::sys::progress::OfxProgressSuiteV1 {
            progressStart: Some(progress_start),
            progressUpdate: Some(progress_update),
            progressEnd: Some(progress_end),
        }),
    }
}

type ParamFn = unsafe extern "C" fn(openfx::sys::param::OfxParamHandle, *mut c_void) -> OfxStatus;
type ParamTimeFn =
    unsafe extern "C" fn(openfx::sys::param::OfxParamHandle, f64, *mut c_void) -> OfxStatus;

unsafe extern "C" fn fetch_suite(
    _host: OfxPropertySetHandle,
    name: *const c_char,
    version: c_int,
) -> *const c_void {
    let name = str_param(name);
    let trace = std::env::var_os("NODA_OFX_TRACE").is_some();
    with_state(|s| {
        let suites = s.suites.get_or_insert_with(build_suites);
        let ptr: *const c_void = match name.as_str() {
            "OfxPropertySuite" => suites.property as *const _ as *const c_void,
            "OfxImageEffectSuite" => &*suites.image_effect as *const _ as *const c_void,
            "OfxParameterSuite" => &*suites.parameter as *const _ as *const c_void,
            "OfxMemorySuite" => &*suites.memory as *const _ as *const c_void,
            "OfxMessageSuite" if version == 2 => &*suites.message_v2 as *const _ as *const c_void,
            "OfxMessageSuite" => &*suites.message as *const _ as *const c_void,
            "OfxMultiThreadSuite" => &*suites.multi_thread as *const _ as *const c_void,
            "OfxTimeLineSuite" => &*suites.time_line as *const _ as *const c_void,
            "OfxProgressSuite" if version == 2 => &*suites.progress_v2 as *const _ as *const c_void,
            "OfxProgressSuite" => &*suites.progress as *const _ as *const c_void,
            "OfxParametricParameterSuite" => &*suites.parametric as *const _ as *const c_void,
            "OfxInteractSuite" if version == 1 => {
                &*suites.interact as *const _ as *const c_void
            }
            "OfxImageEffectOpenGLRenderSuite" => &*suites.opengl as *const _ as *const c_void,
            // Unsupported suites must be reported as missing. Returning a
            // dummy all-OK suite made plugins believe optional features
            // existed, then silently did nothing when they called them.
            _ => std::ptr::null(),
        };
        if trace {
            eprintln!(
                "OFX fetchSuite {} v{} -> {}",
                name,
                version,
                if ptr.is_null() { "NULL" } else { "ok" }
            );
        }
        ptr
    })
}

unsafe extern "C" fn progress_start(_h: *mut c_void, _label: *const c_char) -> OfxStatus {
    kOfxStatOK
}
unsafe extern "C" fn progress_start_v2(
    _h: *mut c_void,
    _label: *const c_char,
    _id: *const c_char,
) -> OfxStatus {
    kOfxStatOK
}
unsafe extern "C" fn progress_update(_h: *mut c_void, _p: f64) -> OfxStatus {
    kOfxStatOK
}
unsafe extern "C" fn progress_end(_h: *mut c_void) -> OfxStatus {
    kOfxStatOK
}

// ---------------------------------------------------------------------------
// Image effect suite
// ---------------------------------------------------------------------------

unsafe extern "C" fn ie_get_property_set(
    effect: OfxImageEffectHandle,
    out: *mut OfxPropertySetHandle,
) -> OfxStatus {
    let h = handle_of(effect);
    let props = with_state(|s| {
        s.instances.get(&h).map(|i| i.props).or_else(|| {
            if s.active_descriptor == Some(h) {
                Some(h)
            } else {
                None
            }
        })
    });
    match (props, out.is_null()) {
        (Some(p), false) => {
            *out = p as *mut _;
            kOfxStatOK
        }
        _ => kOfxStatErrBadHandle,
    }
}
unsafe extern "C" fn ie_get_param_set(
    effect: OfxImageEffectHandle,
    out: *mut OfxParamSetHandle,
) -> OfxStatus {
    let h = handle_of(effect);
    let props = with_state(|s| {
        s.instances.get(&h).map(|i| i.params).or_else(|| {
            if s.active_descriptor == Some(h) {
                Some(h)
            } else {
                None
            }
        })
    });
    match (props, out.is_null()) {
        (Some(p), false) => {
            *out = p as *mut _;
            kOfxStatOK
        }
        _ => kOfxStatErrBadHandle,
    }
}
unsafe extern "C" fn ie_clip_define(
    effect: OfxImageEffectHandle,
    name: *const c_char,
    out: *mut OfxPropertySetHandle,
) -> OfxStatus {
    let name = str_param(name);
    if name.is_empty() {
        return kOfxStatErrBadHandle;
    }
    let h = with_state(|s| {
        let mut p = PropertySet::new();
        p.set_string(kOfxPropName.to_str().unwrap(), name.clone());
        s.clip_defs.push(name);
        s.put_prop(p)
    });
    if !out.is_null() {
        *out = h as *mut _;
    }
    let _ = handle_of(effect);
    kOfxStatOK
}

fn clip_name_for(s: &State, handle: usize) -> Option<String> {
    for inst in s.instances.values() {
        if let Some(n) = inst.clip_names.get(&handle) {
            return Some(n.clone());
        }
    }
    s.descriptor_clip_names.get(&handle).cloned()
}

fn ensure_clip_handle(s: &mut State, effect: usize, name: &str) -> usize {
    let existing = s
        .instances
        .get(&effect)
        .and_then(|i| i.clip_handles.get(name).copied())
        .or_else(|| s.descriptor_clips.get(name).copied());
    if let Some(h) = existing {
        return h;
    }
    let h = s.handle();
    if let Some(inst) = s.instances.get_mut(&effect) {
        inst.clip_handles.insert(name.to_string(), h);
        inst.clip_names.insert(h, name.to_string());
    } else {
        s.descriptor_clips.insert(name.to_string(), h);
        s.descriptor_clip_names.insert(h, name.to_string());
    }
    h
}

unsafe extern "C" fn ie_clip_get_handle(
    effect: OfxImageEffectHandle,
    name: *const c_char,
    out_clip: *mut OfxImageClipHandle,
    out_props: *mut OfxPropertySetHandle,
) -> OfxStatus {
    let name = str_param(name);
    let h = handle_of(effect);
    let result = with_state(|s| {
        let clip = ensure_clip_handle(s, h, &name);
        Some((clip, clip))
    });
    let Some((clip, desc)) = result else {
        return kOfxStatErrBadHandle;
    };
    if !out_clip.is_null() {
        *out_clip = clip as *mut _;
    }
    if !out_props.is_null() {
        *out_props = desc as *mut _;
    }
    kOfxStatOK
}

unsafe extern "C" fn ie_clip_get_property_set(
    clip: OfxImageClipHandle,
    out: *mut OfxPropertySetHandle,
) -> OfxStatus {
    let h = handle_of(clip);
    let props = with_state(|s| {
        clip_name_for(s, h).and_then(|name| {
            s.instances
                .values()
                .find_map(|i| i.clip_handles.get(&name).copied())
                .or_else(|| s.descriptor_clips.get(&name).copied())
        })
    });
    match (props, out.is_null()) {
        (Some(p), false) => {
            *out = p as *mut _;
            kOfxStatOK
        }
        _ => kOfxStatErrBadHandle,
    }
}

fn make_ofx_image(s: &mut State, img: &Image) -> usize {
    let (w, h) = (img.w, img.h);
    let mut pixels = vec![0.0f32; w * h * 4];
    for y in 0..h {
        let src = (h - 1 - y) * w; // OFX is bottom-left origin
        for x in 0..w {
            let p = img.px[src + x];
            let d = (y * w + x) * 4;
            pixels[d..d + 4].copy_from_slice(&p);
        }
    }
    let pixels = pixels.into_boxed_slice();
    let mut props = PropertySet::new();
    props.set_pointer(
        kOfxImagePropData.to_str().unwrap(),
        pixels.as_ptr() as *mut c_void,
    );
    let bounds_vals = [0, 0, w as c_int, h as c_int];
    props.set_ints(kOfxImagePropBounds.to_str().unwrap(), &bounds_vals);
    props.set_ints(
        kOfxImagePropRegionOfDefinition.to_str().unwrap(),
        &bounds_vals,
    );
    props.set_int(kOfxImagePropRowBytes.to_str().unwrap(), (w * 16) as c_int);
    props.set_double("OfxImagePropPixelAspectRatio", 1.0);
    props.set_string("OfxPropType", "OfxTypeImage");
    props.set_string(
        kOfxImagePropUniqueIdentifier.to_str().unwrap(),
        "cf-image".to_string(),
    );
    props.set_string(
        kOfxImageEffectPropPixelDepth.to_str().unwrap(),
        kOfxBitDepthFloat.to_str().unwrap(),
    );
    props.set_string(
        kOfxImageEffectPropComponents.to_str().unwrap(),
        kOfxImageComponentRGBA.to_str().unwrap(),
    );
    props.set_string(
        kOfxImageEffectPropPreMultiplication.to_str().unwrap(),
        kOfxImagePreMultiplied.to_str().unwrap(),
    );
    props.set_string("OfxImagePropField", "OfxFieldNone");
    props.set_double("OfxImageEffectPropRenderScale", 1.0);
    props.set_double_at("OfxImageEffectPropRenderScale", 1, 1.0);
    let handle = s.put_prop(props);
    s.images.insert(
        handle,
        ImageBuf {
            pixels,
            width: w,
            height: h,
        },
    );
    handle
}

unsafe extern "C" fn ie_clip_get_image(
    clip: OfxImageClipHandle,
    _time: f64,
    _region: *const OfxRectD,
    out: *mut OfxPropertySetHandle,
) -> OfxStatus {
    let ch = handle_of(clip);
    let name = with_state(|s| clip_name_for(s, ch));
    let Some(name) = name else {
        return kOfxStatErrBadHandle;
    };
    let is_output = name == kOfxImageEffectOutputClipName.to_str().unwrap();
    let result = with_state(|s| {
        if is_output {
            if let Some(h) = s.output_image {
                return Some(h);
            }
            let img = Image::new(s.width, s.height);
            let h = make_ofx_image(s, &img);
            s.output_image = Some(h);
            Some(h)
        } else {
            s.clip_images.get(&name).copied()
        }
    });
    match result {
        Some(h) if !out.is_null() => {
            *out = h as *mut _;
            kOfxStatOK
        }
        Some(_) => kOfxStatOK,
        None => K_OFX_STAT_FAILED,
    }
}

unsafe extern "C" fn ie_clip_release_image(_image: OfxPropertySetHandle) -> OfxStatus {
    kOfxStatOK
}

unsafe extern "C" fn ie_clip_rod(
    clip: OfxImageClipHandle,
    _time: f64,
    bounds: *mut OfxRectD,
) -> OfxStatus {
    if bounds.is_null() {
        return kOfxStatErrBadHandle;
    }
    let ch = handle_of(clip);
    let name = with_state(|s| clip_name_for(s, ch));
    let Some(name) = name else {
        return kOfxStatErrBadHandle;
    };
    let dims = with_state(|s| {
        if name == kOfxImageEffectOutputClipName.to_str().unwrap() {
            Some((s.width, s.height))
        } else {
            s.input_images.get(&name).map(|i| (i.w, i.h))
        }
    });
    let Some((w, h)) = dims else {
        return K_OFX_STAT_FAILED;
    };
    (*bounds).x1 = 0.0;
    (*bounds).y1 = 0.0;
    (*bounds).x2 = w as f64;
    (*bounds).y2 = h as f64;
    kOfxStatOK
}

unsafe extern "C" fn ie_abort(_effect: OfxImageEffectHandle) -> c_int {
    with_state(|s| s.abort as c_int)
}

unsafe extern "C" fn image_memory_alloc(
    _effect: OfxImageEffectHandle,
    n: usize,
    out: *mut OfxImageMemoryHandle,
) -> OfxStatus {
    memory_alloc(std::ptr::null_mut(), n, out as *mut *mut c_void)
}
unsafe extern "C" fn image_memory_free(h: OfxImageMemoryHandle) -> OfxStatus {
    memory_free(h as *mut c_void)
}
unsafe extern "C" fn image_memory_lock(
    h: OfxImageMemoryHandle,
    out: *mut *mut c_void,
) -> OfxStatus {
    if out.is_null() {
        return kOfxStatErrBadHandle;
    }
    *out = h as *mut c_void;
    kOfxStatOK
}
unsafe extern "C" fn image_memory_unlock(_h: OfxImageMemoryHandle) -> OfxStatus {
    kOfxStatOK
}

const K_OFX_STAT_FAILED: OfxStatus = 1;

// ---------------------------------------------------------------------------
// Parameter suite
// ---------------------------------------------------------------------------

fn value_from_desc(p: &PropertySet, kind: &str) -> OfxValue {
    let key = kOfxParamPropDefault.to_str().unwrap();
    match kind {
        k if k == kOfxParamTypeDouble.to_str().unwrap() => {
            OfxValue::Double(p.get_double(key).unwrap_or(0.0))
        }
        k if k == kOfxParamTypeInteger.to_str().unwrap() => {
            OfxValue::Integer(p.get_int(key).unwrap_or(0))
        }
        k if k == kOfxParamTypeBoolean.to_str().unwrap() => {
            OfxValue::Bool(p.get_int(key).unwrap_or(0) != 0)
        }
        k if k == kOfxParamTypeChoice.to_str().unwrap() => {
            // Choice defaults are integer indices; some plugins write them as
            // strings, which PropertySet::get_int parses transparently.
            OfxValue::Integer(p.get_int(key).unwrap_or(0))
        }
        _ => OfxValue::String(p.get_string(key).unwrap_or_default()),
    }
}

unsafe extern "C" fn param_define(
    _set: openfx::sys::param::OfxParamSetHandle,
    kind: *const c_char,
    name: *const c_char,
    out: *mut OfxPropertySetHandle,
) -> OfxStatus {
    let kind = str_param(kind);
    let name = str_param(name);
    if name.is_empty() {
        return kOfxStatErrBadHandle;
    }
    let desc_handle = with_state(|s| {
        let desc = PropertySet::new();
        s.put_prop(desc)
    });
    if !out.is_null() {
        *out = desc_handle as *mut _;
    }
    // The plugin fills in the descriptor after this call returns, so parsing
    // is deferred until DescribeInContext finishes.
    with_state(|s| {
        s.param_desc_handles.insert(name.clone(), desc_handle);
        s.param_states.insert(
            name,
            ParamState {
                kind,
                value: OfxValue::Double(0.0),
                descriptor: desc_handle,
            },
        );
    });
    kOfxStatOK
}

unsafe extern "C" fn param_get_handle(
    _set: openfx::sys::param::OfxParamSetHandle,
    name: *const c_char,
    out: *mut openfx::sys::param::OfxParamHandle,
    out_props: *mut OfxPropertySetHandle,
) -> OfxStatus {
    let name = str_param(name);
    let result = with_state(|s| {
        let descriptor = s.param_states.get(&name)?.descriptor;
        let h = if let Some(h) = s.param_name_handles.get(&name) {
            *h
        } else {
            let h = s.handle();
            s.param_name_handles.insert(name.clone(), h);
            s.param_handle_map.insert(h, name.clone());
            h
        };
        Some((h, descriptor))
    });
    let Some((h, desc)) = result else {
        return kOfxStatErrUnknown;
    };
    if !out.is_null() {
        *out = h as *mut _;
    }
    if !out_props.is_null() {
        *out_props = desc as *mut _;
    }
    kOfxStatOK
}
unsafe extern "C" fn param_set_get_property_set(
    set: openfx::sys::param::OfxParamSetHandle,
    out: *mut OfxPropertySetHandle,
) -> OfxStatus {
    if out.is_null() {
        return kOfxStatErrBadHandle;
    }
    *out = set as *mut _;
    kOfxStatOK
}
unsafe extern "C" fn param_get_property_set(
    param: openfx::sys::param::OfxParamHandle,
    out: *mut OfxPropertySetHandle,
) -> OfxStatus {
    let desc = with_state(|s| {
        s.param_handle_map
            .get(&(param as usize))
            .and_then(|n| s.param_states.get(n))
            .map(|p| p.descriptor)
    });
    match (desc, out.is_null()) {
        (Some(d), false) => {
            *out = d as *mut _;
            kOfxStatOK
        }
        _ => kOfxStatErrBadHandle,
    }
}

fn write_value(value: &OfxValue, ptr: *mut c_void, kind: &str) -> OfxStatus {
    if ptr.is_null() {
        return kOfxStatErrBadHandle;
    }
    // Choice is an int parameter in OFX, despite its option labels often being
    // text. Coerce defensively so a stale String default can never be written
    // into an int slot (plugins would then read a pointer fragment).
    let integer_slot = kind == kOfxParamTypeChoice.to_str().unwrap()
        || kind == kOfxParamTypeInteger.to_str().unwrap()
        || kind == kOfxParamTypeBoolean.to_str().unwrap();
    unsafe {
        if integer_slot {
            let v = match value {
                OfxValue::Double(v) => *v as c_int,
                OfxValue::Integer(v) => *v,
                OfxValue::Bool(v) => *v as c_int,
                OfxValue::String(v) => v.parse::<i32>().unwrap_or(0),
            };
            *(ptr as *mut c_int) = v;
        } else {
            match value {
                OfxValue::Double(v) => *(ptr as *mut f64) = *v,
                OfxValue::Integer(v) => *(ptr as *mut f64) = *v as f64,
                OfxValue::Bool(v) => *(ptr as *mut f64) = *v as u8 as f64,
                OfxValue::String(v) => {
                    let c = CString::new(v.as_str()).unwrap_or_default();
                    *(ptr as *mut *const c_char) = c.into_raw();
                }
            }
        }
    }
    kOfxStatOK
}

unsafe extern "C" fn param_get_value(
    param: openfx::sys::param::OfxParamHandle,
    ptr: *mut c_void,
) -> OfxStatus {
    if std::env::var_os("NODA_OFX_TRACE").is_some() {
        let name = with_state(|s| s.param_handle_map.get(&(param as usize)).cloned());
        eprintln!(
            "OFX paramGetValue h={} name={:?} ptr={:p}",
            param as usize, name, ptr
        );
    }
    let found = with_state(|s| {
        s.param_handle_map
            .get(&(param as usize))
            .and_then(|n| s.param_states.get(n))
            .map(|p| (p.value.clone(), p.kind.clone()))
    });
    match found {
        Some((v, k)) => write_value(&v, ptr, &k),
        None => kOfxStatErrBadHandle,
    }
}
unsafe extern "C" fn param_get_value_at_time(
    param: openfx::sys::param::OfxParamHandle,
    _t: f64,
    ptr: *mut c_void,
) -> OfxStatus {
    param_get_value(param, ptr)
}
unsafe extern "C" fn param_set_value(
    param: openfx::sys::param::OfxParamHandle,
    ptr: *mut c_void,
) -> OfxStatus {
    let kind = with_state(|s| {
        s.param_handle_map
            .get(&(param as usize))
            .and_then(|n| s.param_states.get(n))
            .map(|p| p.kind.clone())
    });
    let Some(kind) = kind else {
        return kOfxStatErrBadHandle;
    };
    if ptr.is_null() {
        return kOfxStatErrBadHandle;
    }
    let value = if kind == kOfxParamTypeInteger.to_str().unwrap()
        || kind == kOfxParamTypeBoolean.to_str().unwrap()
        || kind == kOfxParamTypeChoice.to_str().unwrap()
    {
        let v = *(ptr as *const c_int);
        if kind == kOfxParamTypeBoolean.to_str().unwrap() {
            OfxValue::Bool(v != 0)
        } else {
            OfxValue::Integer(v)
        }
    } else if kind == kOfxParamTypeString.to_str().unwrap() {
        let p = *(ptr as *const *const c_char);
        OfxValue::String(str_param(p))
    } else {
        OfxValue::Double(*(ptr as *const f64))
    };
    with_state(|s| {
        if let Some(name) = s.param_handle_map.get(&(param as usize)).cloned() {
            if let Some(p) = s.param_states.get_mut(&name) {
                p.value = value;
            }
        }
    });
    kOfxStatOK
}
unsafe extern "C" fn param_set_value_at_time(
    param: openfx::sys::param::OfxParamHandle,
    _t: f64,
    ptr: *mut c_void,
) -> OfxStatus {
    param_set_value(param, ptr)
}
unsafe extern "C" fn param_get_num_keys(
    _param: openfx::sys::param::OfxParamHandle,
    out: *mut c_uint,
) -> OfxStatus {
    if !out.is_null() {
        *out = 0;
    }
    kOfxStatOK
}
unsafe extern "C" fn param_get_key_time(
    _param: openfx::sys::param::OfxParamHandle,
    _n: c_uint,
    _t: *mut f64,
) -> OfxStatus {
    kOfxStatErrBadIndex
}
unsafe extern "C" fn param_delete_key(
    _param: openfx::sys::param::OfxParamHandle,
    _t: f64,
) -> OfxStatus {
    kOfxStatOK
}
unsafe extern "C" fn param_delete_all_keys(
    _param: openfx::sys::param::OfxParamHandle,
) -> OfxStatus {
    kOfxStatOK
}
unsafe extern "C" fn param_edit_begin(
    _set: openfx::sys::param::OfxParamSetHandle,
    _name: *const c_char,
) -> OfxStatus {
    kOfxStatOK
}
unsafe extern "C" fn param_edit_end(_set: openfx::sys::param::OfxParamSetHandle) -> OfxStatus {
    kOfxStatOK
}

// ---------------------------------------------------------------------------
// Plugin lifecycle and public API
// ---------------------------------------------------------------------------

unsafe fn call_entry(
    plugin: &OfxPlugin,
    action: &CStr,
    handle: usize,
    in_args: Option<usize>,
    out_args: Option<usize>,
) -> OfxStatus {
    let trace = std::env::var_os("NODA_OFX_TRACE").is_some();
    let Some(entry) = plugin.entry else {
        if trace {
            eprintln!("OFX call_entry {} -> NO ENTRY", action.to_string_lossy());
        }
        return kOfxStatErrMissingHostFeature;
    };
    let inp = in_args.map(|h| h as *mut _).unwrap_or(std::ptr::null_mut());
    let outp = out_args
        .map(|h| h as *mut _)
        .unwrap_or(std::ptr::null_mut());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        entry(action.as_ptr(), handle as *const c_void, inp, outp)
    }));
    let status = result.unwrap_or(kOfxStatErrFatal);
    if trace {
        eprintln!(
            "OFX call_entry {} (h={}) -> status {}",
            action.to_string_lossy(),
            handle,
            status
        );
    }
    status
}

fn ensure_host(plugin: &OfxPlugin) {
    if let Some(set_host) = plugin.set_host {
        let host = with_state(|s| s.host_struct);
        if !host.is_null() {
            unsafe { set_host(host) };
        }
    }
}

pub fn discover(roots: &[PathBuf]) -> Vec<OfxPlugin> {
    let mut files = Vec::new();
    for root in roots {
        collect_ofx(root, 0, &mut files);
    }
    // Canonical paths collapse duplicate/symlinked roots to a single load.
    let mut seen = std::collections::HashSet::new();
    files.retain(|f| seen.insert(std::fs::canonicalize(f).unwrap_or_else(|_| f.clone())));
    prepare_dll_search(&files);
    let mut out = Vec::new();
    for file in files {
        match load_bundle(&file) {
            Ok(plugins) => out.extend(plugins),
            Err(e) => eprintln!("OFX load {}: {}", file.display(), e),
        }
    }
    // Do not offer effects that cannot render in this host. Keeping them out
    // of the registry also keeps old projects from silently turning them into
    // live nodes; the renderer reports a clear "not supported" note instead.
    out.retain(|p| !is_suppressed_ofx_plugin(&p.identifier));
    out
}

/// OFX bundles ship their dependencies next to the host binary. Make those
/// directories visible before calling LoadLibraryExW.
fn prepare_dll_search(files: &[PathBuf]) {
    #[cfg(windows)]
    {
        let sep = ';';
        let mut dirs: Vec<PathBuf> = Vec::new();
        for file in files {
            if let Some(d) = file.parent() {
                dirs.push(d.to_path_buf());
                let mut cur = Some(d);
                for _ in 0..8 {
                    let Some(dir) = cur else { break };
                    let bin = dir.join("bin");
                    if bin.is_dir() {
                        dirs.push(bin);
                        break;
                    }
                    cur = dir.parent();
                }
            }
        }
        if dirs.is_empty() {
            return;
        }
        let extra = dirs
            .iter()
            .map(|d| d.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(&sep.to_string());
        let path = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}{}{}", extra, sep, path));
    }
    #[cfg(not(windows))]
    let _ = files;
}

fn collect_ofx(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_ofx(&p, depth + 1, out);
        } else if p.extension() == Some(OsStr::new("ofx")) {
            out.push(p);
        }
    }
}

/// Load a plugin DLL, allowing its sibling DLLs to be found.
unsafe fn load_library(path: &Path) -> Result<Library, libloading::Error> {
    #[cfg(windows)]
    {
        use libloading::os::windows::{Library as WinLibrary, LOAD_WITH_ALTERED_SEARCH_PATH};
        let flags = LOAD_WITH_ALTERED_SEARCH_PATH;
        return WinLibrary::load_with_flags(path, flags).map(Library::from);
    }
    #[cfg(not(windows))]
    {
        Library::new(path)
    }
}

/// Walk up from a discovered `.ofx` binary to its `.ofx.bundle` root.
fn bundle_root(path: &Path) -> PathBuf {
    let mut cur = path.parent();
    while let Some(dir) = cur {
        if dir.extension().and_then(|e| e.to_str()) == Some("bundle")
            && dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.ends_with(".ofx.bundle"))
                .unwrap_or(false)
        {
            return dir.to_path_buf();
        }
        cur = dir.parent();
    }
    path.parent().unwrap_or(path).to_path_buf()
}

fn load_bundle(path: &Path) -> Result<Vec<OfxPlugin>, String> {
    let _guard = plugin_guard();
    let lib = unsafe { load_library(path) }.map_err(|e| format!("{}: {}", path.display(), e))?;
    if let Ok(set_host) = unsafe { lib.get::<unsafe extern "C" fn(*mut OfxHost)>(b"OfxSetHost\0") }
    {
        let host = with_state(|s| s.host_struct);
        if !host.is_null() {
            unsafe { set_host(host) };
        }
    }
    let count: Symbol<unsafe extern "C" fn() -> c_int> =
        unsafe { lib.get(b"OfxGetNumberOfPlugins\0") }.map_err(|e| e.to_string())?;
    let get: Symbol<unsafe extern "C" fn(c_int) -> *const openfx::sys::core::OfxPlugin> =
        unsafe { lib.get(b"OfxGetPlugin\0") }.map_err(|e| e.to_string())?;
    let n = unsafe { count() }.max(0);
    let mut out = Vec::new();
    for i in 0..n {
        let raw = unsafe { get(i) };
        if raw.is_null() {
            continue;
        }
        unsafe {
            let id = CStr::from_ptr((*raw).pluginIdentifier)
                .to_string_lossy()
                .to_string();
            let api = CStr::from_ptr((*raw).pluginApi)
                .to_string_lossy()
                .to_string();
            if api != "OfxImageEffectPluginAPI" {
                continue;
            }
            // This OpenFX header does not expose a static label field; the
            // human-readable label comes from kOfxPropLabel during Describe.
            let label = id.clone();
            let bundle = bundle_root(path);
            out.push(OfxPlugin {
                identifier: id,
                label,
                library: path.to_path_buf(),
                bundle,
                version: ((*raw).pluginVersionMajor, (*raw).pluginVersionMinor),
                entry: (*raw).mainEntry,
                set_host: (*raw).setHost,
                raw,
            });
        }
    }
    if !out.is_empty() {
        libraries()
            .lock()
            .unwrap()
            .entry(path.to_path_buf())
            .or_insert_with(|| Arc::new(lib));
    }
    Ok(out)
}

pub fn describe(plugin: &OfxPlugin) -> Result<OfxDescriptor, String> {
    let _guard = plugin_guard();
    describe_inner(plugin)
}

fn describe_inner(plugin: &OfxPlugin) -> Result<OfxDescriptor, String> {
    ensure_host(plugin);
    ensure_loaded(plugin)?;
    unsafe {
        let desc = with_state(|s| {
            let mut props = PropertySet::new();
            // Plugins use this to resolve resources shipped inside the bundle.
            if let Some(p) = plugin.bundle.to_str() {
                props.set_string(kOfxPluginPropFilePath.to_str().unwrap(), p);
            }
            let d = s.put_prop(props);
            s.active_descriptor = Some(d);
            d
        });
        let status = call_entry(plugin, kOfxActionDescribe, desc, None, None);
        if status != kOfxStatOK && status != 14 {
            return Err(format!("describe failed: {}", status));
        }
        let label = with_state(|s| {
            s.prop(desc)
                .and_then(|p| p.get_string(kOfxPropLabel.to_str().unwrap()))
                .unwrap_or_else(|| plugin.identifier.clone())
        });

        let mut in_args = PropertySet::new();
        in_args.set_string(
            kOfxImageEffectPropContext.to_str().unwrap(),
            kOfxImageEffectContextFilter.to_str().unwrap(),
        );
        let in_h = with_state(|s| s.put_prop(in_args));
        let status = call_entry(
            plugin,
            kOfxImageEffectActionDescribeInContext,
            desc,
            Some(in_h),
            None,
        );
        if status != kOfxStatOK && status != 14 {
            return Err(format!("describe-in-context failed: {}", status));
        }

        let result = with_state(|s| {
            s.interact_entries.clear();
            s.interact_props.clear();
            let mut params = Vec::new();
            for (name, dh) in &s.param_desc_handles {
                let custom_entry = s
                    .prop(*dh)
                    .and_then(|x| x.get_pointer(kOfxParamPropInteractV1.to_str().unwrap()))
                    .map(|entry| entry as usize);
                if let Some(entry) = custom_entry {
                    s.interact_entries.insert(name.clone(), entry);
                }
                let p = s.prop(*dh);
                // paramDefine passes the type as an argument; the support
                // library may not write it into the descriptor property set.
                let kind = s
                    .param_states
                    .get(name)
                    .map(|st| st.kind.clone())
                    .filter(|k| !k.is_empty())
                    .or_else(|| p.and_then(|x| x.get_string(kOfxParamPropType.to_str().unwrap())))
                    .or_else(|| p.and_then(|x| x.get_string(kOfxPropType.to_str().unwrap())))
                    .unwrap_or_default();
                let label = p
                    .and_then(|x| x.get_string(kOfxPropLabel.to_str().unwrap()))
                    .unwrap_or_else(|| name.clone());
                let value = p
                    .map(|x| value_from_desc(x, &kind))
                    .unwrap_or(OfxValue::Double(0.0));
                let min = p.and_then(|x| x.get_double(kOfxParamPropMin.to_str().unwrap()));
                let max = p.and_then(|x| x.get_double(kOfxParamPropMax.to_str().unwrap()));
                let choices = if kind == kOfxParamTypeChoice.to_str().unwrap() {
                    p.map(|x| x.get_strings(kOfxParamPropChoiceOption.to_str().unwrap()))
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                params.push(OfxParamDesc {
                    name: name.clone(),
                    label,
                    kind,
                    default: value,
                    min,
                    max,
                    choices,
                });
            }
            let clips = s.clip_defs.clone();
            // Reset per-descriptor state.
            s.param_defs.clear();
            s.clip_defs.clear();
            s.descriptor_clips.clear();
            s.descriptor_clip_names.clear();
            s.param_desc_handles.clear();
            s.param_states.clear();
            s.param_handle_map.clear();
            // Capture root descriptor props for capability detection.
            let mut props = std::collections::HashMap::new();
            {
                if let Some(p) = s.prop(desc) {
                    for (k, v) in &p.values {
                        let text = match v {
                            properties::PropValue::Int(xs) => xs
                                .iter()
                                .map(|x| x.to_string())
                                .collect::<Vec<_>>()
                                .join(","),
                            properties::PropValue::Double(xs) => xs
                                .iter()
                                .map(|x| x.to_string())
                                .collect::<Vec<_>>()
                                .join(","),
                            properties::PropValue::String(xs) => xs
                                .iter()
                                .filter_map(|x| x.to_str().ok())
                                .collect::<Vec<_>>()
                                .join(","),
                            properties::PropValue::Pointer(_) => "<ptr>".into(),
                        };
                        props.insert(k.clone(), text);
                    }
                }
            }
            for name in s.interact_entries.keys() {
                props.insert(format!("Noda:CustomInteract:{}", name), "1".into());
            }
            if s.prop(desc)
                .and_then(|p| {
                    p.get_pointer(
                        kOfxImageEffectPluginPropOverlayInteractV1
                            .to_str()
                            .unwrap(),
                    )
                })
                .is_some()
            {
                props.insert("Noda:OverlayInteract".into(), "1".into());
            }
            s.active_descriptor = None;
            OfxDescriptor {
                label,
                clips,
                params,
                props,
            }
        });
        Ok(result)
    }
}

pub fn render(
    plugin: &OfxPlugin,
    inputs: &[(&str, &Image)],
    values: &[(&str, OfxValue)],
    width: usize,
    height: usize,
    time: f64,
    fps: f64,
) -> Result<Image, String> {
    // Never call CreateInstance on a plugin we know aborts the process. This
    // check must run before ensure_host/ensure_loaded, which can also call into
    // the plugin's global entry points.
    if let Some(reason) = unsupported_render_error(&plugin.identifier) {
        return Err(format!("refusing to instantiate unsupported plugin: {}", reason));
    }
    // Hold the plugin-wide guard for describe + instance + render + unload so
    // a UI-thread describe cannot interleave with this worker-thread render.
    let _guard = plugin_guard();
    let trace = std::env::var_os("NODA_OFX_TRACE").is_some();
    ensure_host(plugin);
    ensure_loaded(plugin)?;
    // Reuse the cached descriptor instead of re-running Describe/DescribeInContext
    // on every frame. Repeated describes against a plugin's global state (and
    // from a different thread than the UI) are a source of crashes.
    let desc = match cached_descriptor(&plugin.identifier) {
        Some(d) => d,
        None => {
            let d = describe_inner(plugin)?;
            registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .descriptors
                .insert(plugin.identifier.clone(), d.clone());
            d
        }
    };
    if trace {
        eprintln!(
            "OFX render: descriptor ready ({} params, {} clips)",
            desc.params.len(),
            desc.clips.len()
        );
    }
    let mut in_args = PropertySet::new();
    in_args.set_string(kOfxPropName.to_str().unwrap(), plugin.identifier.clone());
    in_args.set_string(
        kOfxImageEffectPropContext.to_str().unwrap(),
        kOfxImageEffectContextFilter.to_str().unwrap(),
    );
    let in_h = with_state(|s| s.put_prop(in_args));

    // Build the instance BEFORE calling CreateInstance: the support library
    // immediately calls getPropertySet/getParamSet on the instance handle.
    let instance = with_state(|s| {
        let instance = s.handle();
        let mut props = PropertySet::new();
        props.set_string(kOfxPropType.to_str().unwrap(), "OfxTypeImageEffectInstance");
        if let Some(p) = plugin.bundle.to_str() {
            props.set_string(kOfxPluginPropFilePath.to_str().unwrap(), p);
        }
        props.set_string(
            kOfxImageEffectPropContext.to_str().unwrap(),
            kOfxImageEffectContextFilter.to_str().unwrap(),
        );
        props.set_int(
            kOfxImageEffectInstancePropSequentialRender
                .to_str()
                .unwrap(),
            0,
        );
        props.set_int("OfxPropIsInteractive", 0);
        props.set_pointer(kOfxPropInstanceData.to_str().unwrap(), std::ptr::null_mut());
        props.set_pointer(
            kOfxImageEffectPropPluginHandle.to_str().unwrap(),
            plugin.raw as *mut c_void,
        );
        props.set_double(
            kOfxImageEffectPropProjectSize.to_str().unwrap(),
            width as f64,
        );
        props.set_double_at(
            kOfxImageEffectPropProjectSize.to_str().unwrap(),
            1,
            height as f64,
        );
        props.set_double(
            kOfxImageEffectPropProjectExtent.to_str().unwrap(),
            width as f64,
        );
        props.set_double_at(
            kOfxImageEffectPropProjectExtent.to_str().unwrap(),
            1,
            height as f64,
        );
        props.set_double(kOfxImageEffectPropProjectOffset.to_str().unwrap(), 0.0);
        props.set_double_at(kOfxImageEffectPropProjectOffset.to_str().unwrap(), 1, 0.0);
        props.set_double(
            kOfxImageEffectPropProjectPixelAspectRatio.to_str().unwrap(),
            1.0,
        );
        props.set_double(
            kOfxImageEffectInstancePropEffectDuration.to_str().unwrap(),
            1.0,
        );
        props.set_double(kOfxImageEffectPropFrameRate.to_str().unwrap(), fps);
        props.set_ints(
            kOfxImageEffectPropFrameRange.to_str().unwrap(),
            &[0, 100000],
        );
        props.set_double(kOfxImageEffectPropFrameStep.to_str().unwrap(), 1.0);
        let props_h = s.put_prop(props);
        let params_h = s.put_prop(PropertySet::new());
        let mut clip_handles = HashMap::new();
        let mut clip_names = HashMap::new();
        for name in &desc.clips {
            let mut cp = PropertySet::new();
            cp.set_string(kOfxPropType.to_str().unwrap(), "OfxTypeClip");
            cp.set_string(kOfxPropName.to_str().unwrap(), name.clone());
            cp.set_string(
                kOfxImageEffectPropPixelDepth.to_str().unwrap(),
                kOfxBitDepthFloat.to_str().unwrap(),
            );
            cp.set_string(
                kOfxImageEffectPropComponents.to_str().unwrap(),
                kOfxImageComponentRGBA.to_str().unwrap(),
            );
            cp.set_string(
                kOfxImageEffectPropPreMultiplication.to_str().unwrap(),
                kOfxImagePreMultiplied.to_str().unwrap(),
            );
            cp.set_string("OfxImagePropPixelAspectRatio", "1.0");
            cp.set_int(kOfxImageEffectPropTemporalClipAccess.to_str().unwrap(), 0);
            cp.set_int(kOfxImageEffectPropSupportsTiles.to_str().unwrap(), 1);
            cp.set_string("OfxImageClipPropFieldExtraction", "OfxImageFieldDoubled");
            let connected = name != kOfxImageEffectOutputClipName.to_str().unwrap()
                && inputs.iter().any(|(n, _)| *n == name);
            cp.set_int("OfxImageClipPropConnected", connected as i32);
            cp.set_int("OfxImageClipPropOptional", 0);
            cp.set_int("OfxImageClipPropIsMask", 0);
            let h = s.put_prop(cp);
            clip_handles.insert(name.clone(), h);
            clip_names.insert(h, name.clone());
        }
        s.instances.insert(
            instance,
            Instance {
                props: props_h,
                params: params_h,
                clip_handles,
                clip_names,
            },
        );
        s.active_descriptor = None;
        // Populate parameters BEFORE CreateInstance: the plugin's constructor
        // immediately calls paramGetHandle for each of its parameters.
        s.time = time;
        s.fps = fps;
        s.width = width;
        s.height = height;
        s.input_images.clear();
        s.clip_images.clear();
        s.output_image = None;
        s.abort = false;
        for (name, img) in inputs {
            let h = make_ofx_image(s, img);
            s.clip_images.insert((*name).to_string(), h);
        }
        s.param_handle_map.clear();
        s.param_name_handles.clear();
        for (i, p) in desc.params.iter().enumerate() {
            let mut value = values
                .iter()
                .find(|(n, _)| *n == p.name)
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| p.default.clone());
            // A stale or hand-edited project can carry a Choice value that is
            // outside the declared options. CorridorKey aborts the process on
            // such an index ("Invalid quality"), so normalise it here where
            // the descriptor's option count is known.
            if p.kind == kOfxParamTypeChoice.to_str().unwrap() {
                let index = choice_index(&value, p.choices.len());
                value = OfxValue::Integer(index as i32);
            }
            // Build a param property set so paramGetPropertySet works.
            let mut pp = PropertySet::new();
            pp.set_string(kOfxPropType.to_str().unwrap(), &p.kind);
            pp.set_string(kOfxParamPropType.to_str().unwrap(), &p.kind);
            pp.set_string(kOfxPropName.to_str().unwrap(), &p.name);
            pp.set_string(kOfxPropLabel.to_str().unwrap(), &p.label);
            if p.kind == kOfxParamTypeChoice.to_str().unwrap() {
                pp.set_int(
                    kOfxParamPropDefault.to_str().unwrap(),
                    choice_index(&p.default, p.choices.len()) as i32,
                );
            } else {
                match &p.default {
                    OfxValue::Double(v) => {
                        pp.set_double(kOfxParamPropDefault.to_str().unwrap(), *v);
                    }
                    OfxValue::Integer(v) => {
                        pp.set_int(kOfxParamPropDefault.to_str().unwrap(), *v);
                    }
                    OfxValue::Bool(v) => {
                        pp.set_int(kOfxParamPropDefault.to_str().unwrap(), *v as i32);
                    }
                    OfxValue::String(v) => {
                        pp.set_string(kOfxParamPropDefault.to_str().unwrap(), v);
                    }
                }
            }
            if let Some(min) = p.min {
                pp.set_double(kOfxParamPropMin.to_str().unwrap(), min);
            }
            if let Some(max) = p.max {
                pp.set_double(kOfxParamPropMax.to_str().unwrap(), max);
            }
            let descriptor = s.put_prop(pp);
            s.param_states.insert(
                p.name.clone(),
                ParamState {
                    kind: p.kind.clone(),
                    value,
                    descriptor,
                },
            );
            let handle = 0x2000 + i;
            s.param_handle_map.insert(handle, p.name.clone());
            s.param_name_handles.insert(p.name.clone(), handle);
        }
        instance
    });
    if trace {
        eprintln!("OFX render: calling CreateInstance (h={})", instance);
    }
    let status =
        unsafe { call_entry(plugin, kOfxActionCreateInstance, instance, Some(in_h), None) };
    if trace {
        eprintln!("OFX render: CreateInstance returned {}", status);
    }
    if status != kOfxStatOK && status != 14 {
        return Err(format!("create instance failed: {}", status));
    }

    let mut render_args = PropertySet::new();
    render_args.set_double(kOfxPropTime.to_str().unwrap(), time);
    render_args.set_double(kOfxImageEffectPropFrameRate.to_str().unwrap(), fps);
    // Project properties are double[2] arrays in canonical coordinates, not pointers.
    render_args.set_double(
        kOfxImageEffectPropProjectExtent.to_str().unwrap(),
        width as f64,
    );
    render_args.set_double_at(
        kOfxImageEffectPropProjectExtent.to_str().unwrap(),
        1,
        height as f64,
    );
    render_args.set_double(
        kOfxImageEffectPropProjectSize.to_str().unwrap(),
        width as f64,
    );
    render_args.set_double_at(
        kOfxImageEffectPropProjectSize.to_str().unwrap(),
        1,
        height as f64,
    );
    render_args.set_double(kOfxImageEffectPropProjectOffset.to_str().unwrap(), 0.0);
    render_args.set_double_at(kOfxImageEffectPropProjectOffset.to_str().unwrap(), 1, 0.0);
    render_args.set_double(
        kOfxImageEffectPropProjectPixelAspectRatio.to_str().unwrap(),
        1.0,
    );
    render_args.set_double("OfxImageEffectPropRenderScale", 1.0);
    render_args.set_double_at("OfxImageEffectPropRenderScale", 1, 1.0);
    render_args.set_string("OfxImageEffectPropFieldToRender", "OfxImageFieldNone");
    render_args.set_string("OfxImageEffectPropEyeToRender", "OfxViewMain");
    render_args.set_strings("OfxImageEffectPropViewsToRender", &["OfxViewMain"]);
    render_args.set_int("OfxImageEffectPropOpenGLEnabled", 0);
    render_args.set_int("OfxImageEffectPropOpenCLEnabled", 0);
    render_args.set_int("OfxImageEffectPropCudaEnabled", 0);
    render_args.set_int("OfxImageEffectPropMetalEnabled", 0);
    render_args.set_pointer("OfxImageEffectPropOpenCLCommandQueue", std::ptr::null_mut());
    render_args.set_pointer("OfxImageEffectPropCudaStream", std::ptr::null_mut());
    render_args.set_pointer("OfxImageEffectPropMetalCommandQueue", std::ptr::null_mut());
    render_args.set_int("OfxImageEffectPropSequentialRenderStatus", 0);
    render_args.set_int("OfxImageEffectPropInteractiveRenderStatus", 0);
    render_args.set_int(kOfxImageEffectPropRenderQualityDraft.to_str().unwrap(), 0);
    render_args.set_string("OfxImageEffectPropRenderView", "OfxViewMain");
    render_args.set_strings("OfxImageEffectPropViewsToRender", &["OfxViewMain"]);
    // RenderWindow is int[4] (x1, y1, x2, y2).
    let win_key = kOfxImageEffectPropRenderWindow.to_str().unwrap();
    render_args.set_int(win_key, 0);
    render_args.set_int_at(win_key, 1, 0);
    render_args.set_int_at(win_key, 2, width as c_int);
    render_args.set_int_at(win_key, 3, height as c_int);
    let render_h = with_state(|s| s.put_prop(render_args));

    let identity = unsafe {
        call_entry(
            plugin,
            kOfxImageEffectActionIsIdentity,
            instance,
            Some(render_h),
            None,
        )
    };
    if identity == 12 {
        let img = inputs
            .first()
            .map(|(_, i)| (*i).clone())
            .unwrap_or_else(|| Image::new(width, height));
        unsafe { call_entry(plugin, kOfxActionDestroyInstance, instance, None, None) };
        return Ok(img);
    }
    let status = unsafe {
        call_entry(
            plugin,
            kOfxImageEffectActionRender,
            instance,
            Some(render_h),
            None,
        )
    };
    if status != kOfxStatOK && status != 14 {
        return Err(format!("render failed: {}", status));
    }

    let result = with_state(|s| {
        let out_h = s.output_image;
        let img = out_h.and_then(|h| s.images.get(&h)).map(|buf| {
            let mut img = Image::new(buf.width, buf.height);
            for y in 0..buf.height {
                let src = (buf.height - 1 - y) * buf.width;
                for x in 0..buf.width {
                    let d = (y * buf.width + x) * 4;
                    img.px[src + x].copy_from_slice(&buf.pixels[d..d + 4]);
                }
            }
            img
        });
        (img, s.messages.last().cloned())
    });
    unsafe { call_entry(plugin, kOfxActionDestroyInstance, instance, None, None) };
    // Do not unload after a render. Repeating Load after Unload crashes
    // plugins with process-wide state (CorridorKey's Python/CUDA runtime).
    // The bundle stays loaded for the rest of the session.

    result
        .0
        .ok_or_else(|| "plugin produced no output image".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::param::Value;

    fn param_desc(name: &str, kind: &str, default: OfxValue) -> OfxParamDesc {
        OfxParamDesc {
            name: name.into(),
            label: format!("{} label", name),
            kind: kind.into(),
            default,
            min: None,
            max: None,
            choices: Vec::new(),
        }
    }

    #[test]
    fn unsafe_gpu_plugins_are_refused_before_instantiation() {
        for id in [
            "org.spektrafilm",
            "org.spektrafilm.diffuse",
            "org.spektrafilm.flow",
            "org.spektrafilm.lens",
            "COM.IRREALIX.GAUSSIANSPLATTING",
            "com.blackmagicdesign.DaVinciResolveOpenFXRenderer",
        ] {
            let reason = unsupported_render_error(id)
                .unwrap_or_else(|| panic!("{} should be refused", id));
            assert!(reason.contains(id.trim()), "{}", reason);
        }
        assert!(unsupported_render_error("net.sf.cimg.CImgPlasma").is_none());
        assert!(unsupported_render_error(" com.some.vendor.cpu ").is_none());
        assert!(is_suppressed_ofx_plugin("org.spektrafilm.lens"));
        assert!(is_suppressed_ofx_plugin(
            "com.blackmagicdesign.DaVinciResolveOpenFXRenderer"
        ));
        assert!(!is_suppressed_ofx_plugin("ai.baskl.ofx.CorridorKey"));
    }

    #[test]
    fn unsafe_gpu_plugins_are_labelled_in_the_picker() {
        assert_eq!(
            plugin_list_label("org.spektrafilm.flow", "spektrafilm flow".into()),
            "spektrafilm flow [unsupported: GPU-only]"
        );
        assert_eq!(
            plugin_list_label("net.sf.cimg.CImgPlasma", "Plasma".into()),
            "Plasma"
        );
    }

    #[test]
    fn custom_interact_capability_and_suite_are_exposed() {
        assert!(host_supports_custom_interact());
        let suite = CString::new("OfxInteractSuite").unwrap();
        let ptr = unsafe { fetch_suite(std::ptr::null_mut(), suite.as_ptr(), 1) };
        assert!(!ptr.is_null(), "Mocha-style plugins require this suite");
        let unknown = CString::new("OfxMadeUpSuite").unwrap();
        let missing = unsafe { fetch_suite(std::ptr::null_mut(), unknown.as_ptr(), 1) };
        assert!(missing.is_null(), "unsupported suites must stay missing");
    }

    #[test]
    fn descriptor_builds_typed_inspector_params() {
        let desc = OfxDescriptor {
            label: "Test Effect".into(),
            clips: vec!["Source".into(), "Output".into(), "Mask".into()],
            params: vec![
                OfxParamDesc {
                    min: Some(0.0),
                    max: Some(4.0),
                    ..param_desc(
                        "gain",
                        kOfxParamTypeDouble.to_str().unwrap(),
                        OfxValue::Double(1.5),
                    )
                },
                param_desc(
                    "enabled",
                    kOfxParamTypeBoolean.to_str().unwrap(),
                    OfxValue::Bool(true),
                ),
                OfxParamDesc {
                    choices: vec!["Over".into(), "In".into(), "Under".into()],
                    ..param_desc(
                        "mode",
                        kOfxParamTypeChoice.to_str().unwrap(),
                        OfxValue::Integer(1),
                    )
                },
            ],
            ..Default::default()
        };

        let params = params_from_descriptor(&desc);
        assert_eq!(params.len(), 3);
        assert_eq!(params[0].key, "ofx.gain");
        assert_eq!(params[0].value, Value::Float(1.5));
        assert_eq!(params[0].min, 0.0);
        assert_eq!(params[0].max, 4.0);
        assert_eq!(params[1].value, Value::Bool(true));
        assert_eq!(params[2].value, Value::Enum(1));
        assert_eq!(params[2].options, vec!["Over", "In", "Under"]);
    }

    #[test]
    fn choice_default_string_index_maps_to_the_right_option() {
        let desc = OfxParamDesc {
            choices: vec!["512".into(), "1024".into(), "2048".into()],
            ..param_desc(
                "quality",
                kOfxParamTypeChoice.to_str().unwrap(),
                OfxValue::String("1".into()),
            )
        };
        let params = params_from_descriptor(&OfxDescriptor {
            label: "Test".into(),
            clips: Vec::new(),
            params: vec![desc],
            ..Default::default()
        });
        assert_eq!(params[0].value, Value::Enum(1));
    }

    #[test]
    fn choice_enum_maps_back_to_ofx_integer_index() {
        let mut desc = param_desc(
            "mode",
            kOfxParamTypeChoice.to_str().unwrap(),
            OfxValue::Integer(0),
        );
        desc.choices = vec!["Over".into(), "In".into()];
        let mut param = params_from_descriptor(&OfxDescriptor {
            label: "Test".into(),
            clips: Vec::new(),
            params: vec![desc.clone()],
            ..Default::default()
        })
        .remove(0);
        param.value = Value::Enum(1);

        assert_eq!(value_for_param(&param, &desc), OfxValue::Integer(1));
    }

    #[test]
    fn choice_values_are_clamped_to_the_declared_options() {
        let mut desc = param_desc(
            "quality",
            kOfxParamTypeChoice.to_str().unwrap(),
            OfxValue::Integer(1),
        );
        desc.choices = vec!["512".into(), "1024".into(), "2048".into()];
        let mut param = params_from_descriptor(&OfxDescriptor {
            label: "Test".into(),
            clips: Vec::new(),
            params: vec![desc.clone()],
            ..Default::default()
        })
        .remove(0);

        // A stale project may hold an arbitrary integer where an option index
        // belongs; it must never reach the plugin as a huge or negative value.
        param.value = Value::Int(131_229_915);
        assert_eq!(value_for_param(&param, &desc), OfxValue::Integer(2));
        param.value = Value::Float(-7.0);
        assert_eq!(value_for_param(&param, &desc), OfxValue::Integer(0));
        param.value = Value::Text("1024".into());
        assert_eq!(value_for_param(&param, &desc), OfxValue::Integer(1));
        param.value = Value::Text("2".into());
        assert_eq!(value_for_param(&param, &desc), OfxValue::Integer(2));
    }

    #[test]
    fn choice_values_never_write_strings_into_an_int_slot() {
        let kind = kOfxParamTypeChoice.to_str().unwrap();
        let mut out: c_int = 0;
        let ptr = &mut out as *mut c_int as *mut c_void;
        assert_eq!(
            write_value(&OfxValue::Integer(2), ptr, kind),
            kOfxStatOK
        );
        assert_eq!(out, 2);
        assert_eq!(
            write_value(&OfxValue::String("512".into()), ptr, kind),
            kOfxStatOK
        );
        assert_eq!(out, 512);
    }
}
