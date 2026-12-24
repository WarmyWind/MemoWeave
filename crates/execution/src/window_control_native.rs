use super::*;
use memoweave_capture_screen_windows::{Visibility, native::visibility};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, SAFEARRAY,
            },
            Ole::{
                SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetLBound,
                SafeArrayGetUBound, SafeArrayGetVartype, SafeArrayUnaccessData,
            },
            Variant::VT_I4,
        },
        UI::Accessibility::*,
    },
    core::BSTR,
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
struct Array(*mut SAFEARRAY);
impl Drop for Array {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let _ = unsafe { SafeArrayDestroy(self.0) };
        }
    }
}
fn runtime(element: &IUIAutomationElement) -> Option<Vec<i32>> {
    let array = Array(unsafe { element.GetRuntimeId() }.ok()?);
    if array.0.is_null()
        || unsafe { SafeArrayGetDim(array.0) } != 1
        || unsafe { SafeArrayGetVartype(array.0) }.ok()? != VT_I4
    {
        return None;
    }
    let low = unsafe { SafeArrayGetLBound(array.0, 1) }.ok()?;
    let high = unsafe { SafeArrayGetUBound(array.0, 1) }.ok()?;
    let count = i64::from(high) - i64::from(low) + 1;
    if !(1..=32).contains(&count) {
        return None;
    }
    let mut pointer = std::ptr::null_mut();
    unsafe { SafeArrayAccessData(array.0, &mut pointer) }.ok()?;
    if pointer.is_null() {
        let _ = unsafe { SafeArrayUnaccessData(array.0) };
        return None;
    }
    let ids = unsafe { std::slice::from_raw_parts(pointer as *const i32, count as usize) }.to_vec();
    let _ = unsafe { SafeArrayUnaccessData(array.0) };
    Some(ids)
}
fn rect(value: RECT) -> Option<PixelRect> {
    if value.right <= value.left || value.bottom <= value.top {
        return None;
    }
    let value = PixelRect {
        left: value.left,
        top: value.top,
        width: (i64::from(value.right) - i64::from(value.left)) as u32,
        height: (i64::from(value.bottom) - i64::from(value.top)) as u32,
    };
    value.valid().then_some(value)
}
fn intersection(a: PixelRect, b: PixelRect) -> Option<PixelRect> {
    let left = a.left.max(b.left);
    let top = a.top.max(b.top);
    let right =
        (i64::from(a.left) + i64::from(a.width)).min(i64::from(b.left) + i64::from(b.width));
    let bottom =
        (i64::from(a.top) + i64::from(a.height)).min(i64::from(b.top) + i64::from(b.height));
    if right <= i64::from(left) || bottom <= i64::from(top) {
        return None;
    }
    Some(PixelRect {
        left,
        top,
        width: (right - i64::from(left)) as u32,
        height: (bottom - i64::from(top)) as u32,
    })
}
fn flags(element: &IUIAutomationElement) -> bool {
    unsafe { element.CurrentIsPassword() }.is_ok_and(|v| !v.as_bool())
        && unsafe { element.CurrentIsOffscreen() }.is_ok_and(|v| !v.as_bool())
        && unsafe { element.CurrentIsEnabled() }.is_ok_and(|v| v.as_bool())
}
fn describe(element: &IUIAutomationElement, clip: PixelRect) -> Option<NativeControl> {
    if !flags(element) {
        return None;
    }
    let bounds = rect(unsafe { element.CurrentBoundingRectangle() }.ok()?)?;
    if !clip.contains(&bounds) {
        return None;
    }
    let role = unsafe { element.CurrentControlType() }.ok()?.0;
    let interactive = matches!(
        role,
        50000 | 50002 | 50003 | 50004 | 50005 | 50007 | 50011 | 50013 | 50019 | 50024
    );
    let scrollable = matches!(role, 50008 | 50023 | 50030 | 50033);
    if !interactive && !scrollable {
        return None;
    }
    let mut actions = vec![];
    if interactive {
        if unsafe { element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) }
            .is_ok()
        {
            actions.push("invoke".into());
        }
        if role == 50004
            && let Ok(value) = unsafe {
                element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            }
            && unsafe { value.CurrentIsReadOnly() }.is_ok_and(|v| !v.as_bool())
        {
            actions.push("set_value".into());
        }
        if unsafe { element.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) }
            .is_ok()
        {
            actions.push("toggle".into());
        }
        if unsafe {
            element.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                UIA_SelectionItemPatternId,
            )
        }
        .is_ok()
        {
            actions.push("select".into());
        }
    }
    if (interactive || scrollable)
        && unsafe { element.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId) }
            .is_ok()
    {
        actions.extend(["scroll_up".into(), "scroll_down".into()]);
    }
    if actions.is_empty() {
        return None;
    }
    // Document/container names can expose document metadata unrelated to the
    // visible controls. Never fetch their Name, Text or Value as a fallback.
    let accessible_label = if interactive {
        unsafe { element.CurrentName() }
            .ok()?
            .to_string()
            .chars()
            .take(128)
            .collect()
    } else {
        String::new()
    };
    if !flags(element) {
        return None;
    }
    let control = NativeControl {
        runtime_id: runtime(element)?,
        role,
        accessible_label,
        bounds,
        actions,
    };
    control.validate(clip).then_some(control)
}
fn live(
    request: &ControlRequest,
    allowed: &dyn Fn() -> bool,
    viewport: Option<PixelRect>,
) -> Result<PixelRect, ControlError> {
    if !allowed() {
        return Err(ControlError::Denied);
    }
    let (state, area) = visibility(&request.window).map_err(|_| ControlError::Denied)?;
    if state != Visibility::Foreground {
        return Err(ControlError::Denied);
    }
    let area = area.ok_or(ControlError::Denied)?;
    if viewport.is_some_and(|old| old != area) {
        return Err(ControlError::Denied);
    }
    Ok(area)
}
fn dispatch(element: &IUIAutomationElement, action: &ControlAction) -> windows::core::Result<()> {
    unsafe {
        match action {
            ControlAction::Invoke => element
                .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?
                .Invoke(),
            ControlAction::SetValue { text } => {
                let value =
                    element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)?;
                if value.CurrentIsReadOnly()?.as_bool() {
                    return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                        0x80070005u32 as i32,
                    )));
                }
                value.SetValue(&BSTR::from(text))
            }
            ControlAction::Toggle => element
                .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)?
                .Toggle(),
            ControlAction::Select => element
                .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                    UIA_SelectionItemPatternId,
                )?
                .Select(),
            ControlAction::ScrollUp | ControlAction::ScrollDown => element
                .GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)?
                .Scroll(
                    ScrollAmount_NoAmount,
                    if matches!(action, ControlAction::ScrollUp) {
                        ScrollAmount_SmallDecrement
                    } else {
                        ScrollAmount_SmallIncrement
                    },
                ),
        }
    }
}
pub fn execute_in_helper(
    request: &ControlRequest,
    allowed: &dyn Fn() -> bool,
) -> Result<ControlReply, ControlError> {
    use memoweave_domain::Validate;
    if request.schema_version != 1
        || request.window.validate().is_err()
        || request.epochs.validate().is_err()
    {
        return Err(ControlError::Invalid);
    }
    let viewport = live(request, allowed, None)?;
    if let ControlOperation::Act { target, action } = &request.operation {
        action.validate()?;
        if !target.validate(viewport) || !target.actions.iter().any(|a| a == action.name()) {
            return Err(ControlError::Invalid);
        }
    }
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|_| ControlError::Unavailable)?;
    let _apartment = Apartment;
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .map_err(|_| ControlError::Unavailable)?;
    let root =
        unsafe { automation.ElementFromHandle(HWND(request.window.hwnd as usize as *mut _)) }
            .map_err(|_| ControlError::Unavailable)?;
    let walker = unsafe { automation.RawViewWalker() }.map_err(|_| ControlError::Unavailable)?;
    let mut pending = vec![(root, viewport)];
    let mut controls = vec![];
    let mut gaps = vec![];
    let mut visited = 0;
    let started = Instant::now();
    while let Some((element, parent_clip)) = pending.pop() {
        live(request, allowed, Some(viewport))?;
        visited += 1;
        if visited > 512 || started.elapsed() > Duration::from_millis(800) {
            gaps.push("control_tree_budget".into());
            break;
        }
        if !unsafe { element.CurrentIsOffscreen() }.is_ok_and(|v| !v.as_bool())
            || !unsafe { element.CurrentIsPassword() }.is_ok_and(|v| !v.as_bool())
        {
            continue;
        }
        let Some(bounds) = unsafe { element.CurrentBoundingRectangle() }
            .ok()
            .and_then(rect)
        else {
            continue;
        };
        let Some(clip) = intersection(parent_clip, bounds) else {
            continue;
        };
        if let Some(descriptor) = describe(&element, clip) {
            match &request.operation {
                ControlOperation::Inspect => {
                    if controls.len() >= 128 {
                        gaps.push("control_result_budget".into());
                        break;
                    }
                    controls.push(descriptor);
                }
                ControlOperation::Act { target, action }
                    if descriptor.runtime_id == target.runtime_id =>
                {
                    if descriptor != *target || describe(&element, clip).as_ref() != Some(target) {
                        return Err(ControlError::Denied);
                    }
                    live(request, allowed, Some(viewport))?;
                    dispatch(&element, action).map_err(|_| ControlError::OutcomeUnknown)?;
                    live(request, allowed, Some(viewport))
                        .map_err(|_| ControlError::OutcomeUnknown)?;
                    return Ok(ControlReply {
                        schema_version: 1,
                        window: request.window.clone(),
                        epochs: request.epochs.clone(),
                        viewport,
                        result: ControlResult::Dispatched {
                            action: action.name().into(),
                            independently_verified: false,
                            next_observation_required: true,
                        },
                    });
                }
                _ => (),
            }
        }
        if let Ok(mut child) = unsafe { walker.GetFirstChildElement(&element) } {
            let mut children = vec![];
            loop {
                children.push((child.clone(), clip));
                if children.len() + pending.len() + visited > 1024 {
                    gaps.push("control_pending_budget".into());
                    break;
                }
                match unsafe { walker.GetNextSiblingElement(&child) } {
                    Ok(next) => child = next,
                    Err(_) => break,
                }
            }
            pending.extend(children.into_iter().rev());
        }
    }
    live(request, allowed, Some(viewport))?;
    if matches!(request.operation, ControlOperation::Act { .. }) {
        return Err(ControlError::Denied);
    }
    Ok(ControlReply {
        schema_version: 1,
        window: request.window.clone(),
        epochs: request.epochs.clone(),
        viewport,
        result: ControlResult::Controls {
            controls,
            gaps,
            elements_visited: visited,
        },
    })
}
