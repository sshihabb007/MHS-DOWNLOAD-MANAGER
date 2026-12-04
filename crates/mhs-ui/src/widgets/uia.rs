//! Win32 UI Automation (`IRawElementProviderSimple`) accessibility tree & metadata bridge.

use std::ffi::c_void;
use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{E_NOTIMPL, E_POINTER, E_UNEXPECTED, HWND, S_OK, VARIANT_BOOL};
use windows::Win32::System::Variant::{
    InitVariantFromDoubleArray, VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL, VT_BSTR,
    VT_I4,
};
use windows::Win32::UI::Accessibility::{
    IRawElementProviderSimple, IRawElementProviderSimple_Vtbl, ProviderOptions,
    ProviderOptions_ServerSideProvider, ProviderOptions_UseComThreading, ToggleState_Indeterminate,
    ToggleState_Off, ToggleState_On, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId,
    UIA_ButtonControlTypeId, UIA_CONTROLTYPE_ID, UIA_CheckBoxControlTypeId,
    UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId, UIA_DataGridControlTypeId,
    UIA_DataItemControlTypeId, UIA_EditControlTypeId, UIA_GroupControlTypeId,
    UIA_HasKeyboardFocusPropertyId, UIA_HeaderControlTypeId, UIA_HeaderItemControlTypeId,
    UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId, UIA_ListControlTypeId,
    UIA_ListItemControlTypeId, UIA_MenuControlTypeId, UIA_MenuItemControlTypeId,
    UIA_NamePropertyId, UIA_PATTERN_ID, UIA_PROPERTY_ID, UIA_PaneControlTypeId,
    UIA_ProgressBarControlTypeId, UIA_ScrollBarControlTypeId, UIA_SliderControlTypeId,
    UIA_TabControlTypeId, UIA_TabItemControlTypeId, UIA_TextControlTypeId,
    UIA_ToggleToggleStatePropertyId, UIA_ToolBarControlTypeId, UIA_TreeControlTypeId,
    UIA_TreeItemControlTypeId, UIA_ValueValuePropertyId, UIA_WindowControlTypeId,
    UiaHostProviderFromHwnd,
};
use windows::core::{BSTR, HRESULT, Interface, Result as WinResult};

use super::{
    RectF, SingleComImpl, com_catch_hr, deref_com_box, into_com_interface, iunknown_vtable,
};

/// Semantic UI Automation control types mapped directly onto Win32 `UIA_*ControlTypeId`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiaControlType {
    Button,
    CheckBox,
    ComboBox,
    DataGrid,
    DataItem,
    Edit,
    Group,
    Header,
    HeaderItem,
    List,
    ListItem,
    Menu,
    MenuItem,
    Pane,
    ProgressBar,
    ScrollBar,
    Slider,
    Tab,
    TabItem,
    Text,
    ToolBar,
    Tree,
    TreeItem,
    Window,
}

impl UiaControlType {
    pub const fn as_uia_id(self) -> UIA_CONTROLTYPE_ID {
        match self {
            Self::Button => UIA_ButtonControlTypeId,
            Self::CheckBox => UIA_CheckBoxControlTypeId,
            Self::ComboBox => UIA_ComboBoxControlTypeId,
            Self::DataGrid => UIA_DataGridControlTypeId,
            Self::DataItem => UIA_DataItemControlTypeId,
            Self::Edit => UIA_EditControlTypeId,
            Self::Group => UIA_GroupControlTypeId,
            Self::Header => UIA_HeaderControlTypeId,
            Self::HeaderItem => UIA_HeaderItemControlTypeId,
            Self::List => UIA_ListControlTypeId,
            Self::ListItem => UIA_ListItemControlTypeId,
            Self::Menu => UIA_MenuControlTypeId,
            Self::MenuItem => UIA_MenuItemControlTypeId,
            Self::Pane => UIA_PaneControlTypeId,
            Self::ProgressBar => UIA_ProgressBarControlTypeId,
            Self::ScrollBar => UIA_ScrollBarControlTypeId,
            Self::Slider => UIA_SliderControlTypeId,
            Self::Tab => UIA_TabControlTypeId,
            Self::TabItem => UIA_TabItemControlTypeId,
            Self::Text => UIA_TextControlTypeId,
            Self::ToolBar => UIA_ToolBarControlTypeId,
            Self::Tree => UIA_TreeControlTypeId,
            Self::TreeItem => UIA_TreeItemControlTypeId,
            Self::Window => UIA_WindowControlTypeId,
        }
    }
}

/// Toggle state matching Win32 `ToggleState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiaToggleState {
    Off,
    On,
    Indeterminate,
}

impl UiaToggleState {
    pub const fn as_uia_i32(self) -> i32 {
        match self {
            Self::Off => ToggleState_Off.0,
            Self::On => ToggleState_On.0,
            Self::Indeterminate => ToggleState_Indeterminate.0,
        }
    }
}

/// Retained accessibility metadata snapshot for one widget or grid item.
#[derive(Debug, Clone, PartialEq)]
pub struct UiaNodeInfo {
    pub automation_id: String,
    pub name: String,
    pub control_type: UiaControlType,
    pub bounds: RectF,
    pub is_enabled: bool,
    pub is_keyboard_focusable: bool,
    pub has_keyboard_focus: bool,
    pub value: Option<String>,
    pub toggle_state: Option<UiaToggleState>,
    pub is_selected: Option<bool>,
    pub children: Vec<usize>,
}

/// Complete snapshot of UIA nodes exported by a frame for screen readers and `windows-desktop-e2e`.
#[derive(Debug, Clone, Default)]
pub struct UiaTreeSnapshot {
    nodes: Vec<UiaNodeInfo>,
}

impl UiaTreeSnapshot {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
    }

    pub fn push_node(&mut self, node: UiaNodeInfo) -> usize {
        let idx = self.nodes.len();
        self.nodes.push(node);
        idx
    }

    pub fn extend_nodes(&mut self, nodes: impl IntoIterator<Item = UiaNodeInfo>) {
        self.nodes.extend(nodes);
    }

    pub fn nodes(&self) -> &[UiaNodeInfo] {
        &self.nodes
    }

    pub fn find_by_automation_id(&self, automation_id: &str) -> Option<&UiaNodeInfo> {
        self.nodes.iter().find(|n| n.automation_id == automation_id)
    }

    pub fn find_by_name(&self, name: &str) -> Option<&UiaNodeInfo> {
        self.nodes.iter().find(|n| n.name == name)
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<&UiaNodeInfo> {
        self.nodes.iter().rev().find(|n| n.bounds.contains(x, y))
    }
}

/// Live Win32 COM `IRawElementProviderSimple` bridge backed by [`UiaNodeInfo`].
pub struct UiaNodeProvider {
    info: UiaNodeInfo,
    hwnd: HWND,
    is_root: bool,
}

impl UiaNodeProvider {
    /// Creates a root window-hosted UIA provider associated with `hwnd`.
    pub fn new_root(hwnd: HWND, info: UiaNodeInfo) -> Self {
        Self {
            info,
            hwnd,
            is_root: true,
        }
    }

    /// Creates a child widget UIA provider (`HostRawElementProvider` yields `S_OK` + `NULL`).
    pub fn new_child(info: UiaNodeInfo) -> Self {
        Self {
            info,
            hwnd: HWND::default(),
            is_root: false,
        }
    }

    pub fn info(&self) -> &UiaNodeInfo {
        &self.info
    }

    #[inline]
    pub fn is_root(&self) -> bool {
        self.is_root
    }

    pub fn into_interface(self) -> IRawElementProviderSimple {
        into_com_interface(self)
    }

    fn get_property_value(&self, propertyid: UIA_PROPERTY_ID) -> WinResult<VARIANT> {
        let info = &self.info;
        let var = if propertyid == UIA_ControlTypePropertyId {
            variant_from_i32(info.control_type.as_uia_id().0)
        } else if propertyid == UIA_NamePropertyId {
            variant_from_str(&info.name)
        } else if propertyid == UIA_AutomationIdPropertyId {
            variant_from_str(&info.automation_id)
        } else if propertyid == UIA_IsEnabledPropertyId {
            variant_from_bool(info.is_enabled)
        } else if propertyid == UIA_IsKeyboardFocusablePropertyId {
            variant_from_bool(info.is_keyboard_focusable)
        } else if propertyid == UIA_HasKeyboardFocusPropertyId {
            variant_from_bool(info.has_keyboard_focus)
        } else if propertyid == UIA_BoundingRectanglePropertyId {
            let rect_vals = [
                f64::from(info.bounds.x),
                f64::from(info.bounds.y),
                f64::from(info.bounds.width),
                f64::from(info.bounds.height),
            ];
            unsafe { InitVariantFromDoubleArray(&rect_vals) }?
        } else if propertyid == UIA_ValueValuePropertyId {
            match info.value.as_deref() {
                Some(v) => variant_from_str(v),
                None => VARIANT::default(),
            }
        } else if propertyid == UIA_ToggleToggleStatePropertyId {
            match info.toggle_state {
                Some(state) => variant_from_i32(state.as_uia_i32()),
                None => VARIANT::default(),
            }
        } else {
            VARIANT::default()
        };
        Ok(var)
    }
}

impl From<UiaNodeProvider> for IRawElementProviderSimple {
    fn from(provider: UiaNodeProvider) -> Self {
        provider.into_interface()
    }
}

unsafe extern "system" fn uia_provider_options(
    this: *mut c_void,
    pretval: *mut ProviderOptions,
) -> HRESULT {
    if pretval.is_null() {
        return E_POINTER;
    }
    let Some(_box_ref) =
        (unsafe { deref_com_box::<IRawElementProviderSimple, UiaNodeProvider>(this) })
    else {
        return E_POINTER;
    };
    com_catch_hr(
        || {
            let opts = ProviderOptions(
                ProviderOptions_ServerSideProvider.0 | ProviderOptions_UseComThreading.0,
            );
            unsafe {
                *pretval = opts;
            }
            S_OK
        },
        E_UNEXPECTED,
    )
}

unsafe extern "system" fn uia_get_pattern_provider(
    this: *mut c_void,
    _patternid: UIA_PATTERN_ID,
    pretval: *mut *mut c_void,
) -> HRESULT {
    if pretval.is_null() {
        return E_POINTER;
    }
    unsafe {
        *pretval = std::ptr::null_mut();
    }
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hr(
        || {
            unsafe {
                *pretval = std::ptr::null_mut();
            }
            S_OK
        },
        E_UNEXPECTED,
    )
}

unsafe extern "system" fn uia_get_property_value(
    this: *mut c_void,
    propertyid: UIA_PROPERTY_ID,
    pretval: *mut VARIANT,
) -> HRESULT {
    if pretval.is_null() {
        return E_POINTER;
    }
    unsafe {
        std::ptr::write(pretval, VARIANT::default());
    }
    let Some(box_ref) =
        (unsafe { deref_com_box::<IRawElementProviderSimple, UiaNodeProvider>(this) })
    else {
        return E_POINTER;
    };
    com_catch_hr(
        || match box_ref.inner.get_property_value(propertyid) {
            Ok(var) => {
                unsafe {
                    std::ptr::write(pretval, var);
                }
                S_OK
            }
            Err(err) => err.code(),
        },
        E_UNEXPECTED,
    )
}

unsafe extern "system" fn uia_host_raw_element_provider(
    this: *mut c_void,
    pretval: *mut *mut c_void,
) -> HRESULT {
    if pretval.is_null() {
        return E_POINTER;
    }
    unsafe {
        *pretval = std::ptr::null_mut();
    }
    let Some(box_ref) =
        (unsafe { deref_com_box::<IRawElementProviderSimple, UiaNodeProvider>(this) })
    else {
        return E_POINTER;
    };
    com_catch_hr(
        || {
            if !box_ref.inner.is_root {
                unsafe {
                    *pretval = std::ptr::null_mut();
                }
                return S_OK;
            }
            if box_ref.inner.hwnd.is_invalid() {
                return E_NOTIMPL;
            }
            match unsafe { UiaHostProviderFromHwnd(box_ref.inner.hwnd) } {
                Ok(host) => {
                    unsafe {
                        *pretval = host.into_raw();
                    }
                    S_OK
                }
                Err(err) => err.code(),
            }
        },
        E_UNEXPECTED,
    )
}

impl SingleComImpl<IRawElementProviderSimple> for UiaNodeProvider {
    const VTABLE: &'static IRawElementProviderSimple_Vtbl = &IRawElementProviderSimple_Vtbl {
        base__: iunknown_vtable::<IRawElementProviderSimple, Self>(),
        ProviderOptions: uia_provider_options,
        GetPatternProvider: uia_get_pattern_provider,
        GetPropertyValue: uia_get_property_value,
        HostRawElementProvider: uia_host_raw_element_provider,
    };
}

fn variant_from_i32(val: i32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_I4,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { lVal: val },
            }),
        },
    }
}

fn variant_from_bool(val: bool) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_BOOL,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 {
                    boolVal: VARIANT_BOOL::from(val),
                },
            }),
        },
    }
}

fn variant_from_str(val: &str) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_BSTR,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 {
                    bstrVal: ManuallyDrop::new(BSTR::from(val)),
                },
            }),
        },
    }
}
