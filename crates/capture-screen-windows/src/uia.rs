//! Geometry is checked before each character is fetched. No full DocumentRange,
//! ValuePattern or element Name is used as a fallback for an unseen document.
use crate::native::visibility;
use crate::*;
use memoweave_domain::Epochs;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use windows::Win32::{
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
        Variant::{VT_BOOL, VT_R8, VariantClear},
    },
    UI::Accessibility::*,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisibleTextSnapshot {
    pub window: WindowSession,
    pub viewport: PixelRect,
    pub text: Vec<VisibleText>,
    pub gaps: Vec<String>,
    pub elements_visited: usize,
    pub characters_examined: usize,
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
struct Rectangles(*mut SAFEARRAY);
impl Drop for Rectangles {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let _ = unsafe { SafeArrayDestroy(self.0) };
        }
    }
}
fn bounds(range: &IUIAutomationTextRange) -> Option<Vec<PixelRect>> {
    let array = Rectangles(unsafe { range.GetBoundingRectangles() }.ok()?);
    if array.0.is_null() {
        return Some(vec![]);
    }
    if unsafe { SafeArrayGetDim(array.0) } != 1
        || unsafe { SafeArrayGetVartype(array.0) }.ok()? != VT_R8
    {
        return None;
    }
    let low = unsafe { SafeArrayGetLBound(array.0, 1) }.ok()?;
    let high = unsafe { SafeArrayGetUBound(array.0, 1) }.ok()?;
    let count = i64::from(high) - i64::from(low) + 1;
    if !(0..=4096).contains(&count) || count % 4 != 0 {
        return None;
    }
    if count == 0 {
        return Some(vec![]);
    }
    let mut data = std::ptr::null_mut();
    unsafe { SafeArrayAccessData(array.0, &mut data) }.ok()?;
    if data.is_null() {
        let _ = unsafe { SafeArrayUnaccessData(array.0) };
        return None;
    }
    let copied = unsafe { std::slice::from_raw_parts(data as *const f64, count as usize) }.to_vec();
    let _ = unsafe { SafeArrayUnaccessData(array.0) };
    let mut result = vec![];
    for chunk in copied.as_chunks::<4>().0 {
        if chunk.iter().any(|x| !x.is_finite()) || chunk[2] <= 0.0 || chunk[3] <= 0.0 {
            continue;
        }
        let left = chunk[0].floor();
        let top = chunk[1].floor();
        let right = (chunk[0] + chunk[2]).ceil();
        let bottom = (chunk[1] + chunk[3]).ceil();
        if left < i32::MIN as f64
            || top < i32::MIN as f64
            || right > i32::MAX as f64
            || bottom > i32::MAX as f64
        {
            return None;
        }
        let r = PixelRect {
            left: left as i32,
            top: top as i32,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        };
        if !r.valid() {
            return None;
        }
        result.push(r);
    }
    Some(result)
}
fn explicitly_not_hidden(range: &IUIAutomationTextRange) -> bool {
    let Ok(mut value) = (unsafe { range.GetAttributeValue(UIA_IsHiddenAttributeId) }) else {
        return false;
    };
    let visible = unsafe {
        value.Anonymous.Anonymous.vt == VT_BOOL
            && value.Anonymous.Anonymous.Anonymous.boolVal.0 == 0
    };
    let _ = unsafe { VariantClear(&mut value) };
    visible
}
fn rect(value: RECT) -> Option<PixelRect> {
    if value.right <= value.left || value.bottom <= value.top {
        return None;
    }
    let r = PixelRect {
        left: value.left,
        top: value.top,
        width: (i64::from(value.right) - i64::from(value.left)) as u32,
        height: (i64::from(value.bottom) - i64::from(value.top)) as u32,
    };
    r.valid().then_some(r)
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
fn append(output: &mut Vec<VisibleText>, text: String, bounds: PixelRect) {
    if let Some(last) = output.last_mut() {
        let old_right = i64::from(last.bounds.left) + i64::from(last.bounds.width);
        if (i64::from(last.bounds.top) - i64::from(bounds.top)).abs() <= 2
            && i64::from(bounds.left) >= old_right - 2
            && i64::from(bounds.left) - old_right <= i64::from(bounds.height)
            && last.text.len() + text.len() < 65536
        {
            if i64::from(bounds.left) - old_right > i64::from(bounds.height) / 3 {
                last.text.push(' ')
            }
            last.text.push_str(&text);
            let right = old_right.max(i64::from(bounds.left) + i64::from(bounds.width));
            last.bounds.width = (right - i64::from(last.bounds.left)) as u32;
            last.bounds.height = last.bounds.height.max(bounds.height);
            return;
        }
    }
    output.push(VisibleText {
        text,
        bounds,
        origin: VisibleTextOrigin::UiaVisibleRange,
        confidence: None,
    });
}
pub fn visible_text_in_helper(
    window: WindowSession,
    epochs: Epochs,
    gate: ScreenGate,
) -> Result<VisibleTextSnapshot, ScreenError> {
    if !(gate)(&window, &epochs) {
        return Err(ScreenError::Revoked);
    }
    let before = visibility(&window)?;
    if before.0 != Visibility::Foreground {
        return Err(ScreenError::Unavailable(before.0));
    }
    let viewport = before.1.ok_or(ScreenError::Invalid)?;
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|_| ScreenError::Platform)?;
    let _apartment = Apartment;
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .map_err(|_| ScreenError::Platform)?;
    let root = unsafe {
        automation.ElementFromHandle(HWND(window.hwnd as usize as *mut std::ffi::c_void))
    }
    .map_err(|_| ScreenError::Platform)?;
    let walker = unsafe { automation.RawViewWalker() }.map_err(|_| ScreenError::Platform)?;
    let mut pending = vec![(root, viewport)];
    let mut output = vec![];
    let mut count = 0;
    let mut characters = 0;
    let mut gaps = vec![];
    let start = Instant::now();
    'elements: while let Some((element, parent_clip)) = pending.pop() {
        count += 1;
        if count > 512 || characters >= 5000 || start.elapsed() > Duration::from_millis(800) {
            gaps.push("uia_budget_exceeded".into());
            break;
        }
        if !(gate)(&window, &epochs) {
            return Err(ScreenError::Revoked);
        }
        if !unsafe { element.CurrentIsOffscreen() }.is_ok_and(|x| !x.as_bool())
            || !unsafe { element.CurrentIsPassword() }.is_ok_and(|x| !x.as_bool())
        {
            continue;
        }
        let Some(element_rect) = unsafe { element.CurrentBoundingRectangle() }
            .ok()
            .and_then(rect)
        else {
            continue;
        };
        let Some(clip) = intersection(parent_clip, element_rect) else {
            continue;
        };
        if let Ok(mut child) = unsafe { walker.GetFirstChildElement(&element) } {
            let mut children = vec![];
            loop {
                children.push((child.clone(), clip));
                if children.len() + pending.len() + count > 1024 {
                    gaps.push("uia_tree_limit".into());
                    break;
                }
                match unsafe { walker.GetNextSiblingElement(&child) } {
                    Ok(next) => child = next,
                    Err(_) => break,
                }
            }
            children.reverse();
            pending.extend(children);
        }
        let Ok(pattern) =
            (unsafe { element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) })
        else {
            continue;
        };
        let Ok(ranges) = (unsafe { pattern.GetVisibleRanges() }) else {
            continue;
        };
        let length = unsafe { ranges.Length() }
            .map_err(|_| ScreenError::Platform)?
            .clamp(0, 128);
        for index in 0..length {
            let range = unsafe { ranges.GetElement(index) }.map_err(|_| ScreenError::Platform)?;
            let cursor = unsafe { range.Clone() }.map_err(|_| ScreenError::Platform)?;
            unsafe {
                cursor.MoveEndpointByRange(
                    TextPatternRangeEndpoint_End,
                    &range,
                    TextPatternRangeEndpoint_Start,
                )
            }
            .map_err(|_| ScreenError::Platform)?;
            loop {
                if characters >= 5000 || start.elapsed() > Duration::from_millis(800) {
                    gaps.push("uia_budget_exceeded".into());
                    break 'elements;
                }
                if unsafe {
                    cursor.CompareEndpoints(
                        TextPatternRangeEndpoint_Start,
                        &range,
                        TextPatternRangeEndpoint_End,
                    )
                }
                .unwrap_or(0)
                    >= 0
                {
                    break;
                }
                if unsafe {
                    cursor.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, 1)
                }
                .unwrap_or(0)
                    != 1
                {
                    break;
                }
                characters += 1;
                // The sole text-fetch call follows all spatial, hidden and
                // password checks; let-chains short-circuit in that order.
                if explicitly_not_hidden(&cursor)
                    && let Some(rectangles) = bounds(&cursor)
                    && rectangles.len() == 1
                    && clip.contains(&rectangles[0])
                    && unsafe { cursor.GetEnclosingElement() }
                        .is_ok_and(|e| unsafe { e.CurrentIsPassword() }.is_ok_and(|x| !x.as_bool()))
                    && let Ok(text) = unsafe { cursor.GetText(8) }
                {
                    let text = text.to_string();
                    if !text.trim().is_empty() && text.len() <= 64 {
                        append(&mut output, text, rectangles[0]);
                    }
                }
                unsafe {
                    cursor.MoveEndpointByRange(
                        TextPatternRangeEndpoint_Start,
                        &cursor,
                        TextPatternRangeEndpoint_End,
                    )
                }
                .map_err(|_| ScreenError::Platform)?;
            }
        }
    }
    if visibility(&window)? != before || !(gate)(&window, &epochs) {
        return Err(ScreenError::Revoked);
    }
    if output.is_empty() {
        gaps.push("uia_visible_text_unavailable_use_local_ocr".into())
    }
    Ok(VisibleTextSnapshot {
        window,
        viewport,
        text: output,
        gaps,
        elements_visited: count,
        characters_examined: characters,
    })
}
