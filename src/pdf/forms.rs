//! AcroForm widgets → machine-readable data.
//!
//! A form is only "hard" when tools treat it as pictures. fpdf_annot gives
//! us every widget's name, type, flags and current value, directly and
//! deterministically. This module turns them into triples an LLM can act
//! on (and a user can be told to fill).
//!
//! Requires an FPDF_FORMHANDLE (the form-fill environment), which
//! engine::load_document initializes when `LoadOpts::want_forms` is set.

#![allow(dead_code)]
use std::os::raw::c_ulong;

use super::sys::*;

/// What the widget IS, at the PDF level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidgetKind {
    PushButton,
    Checkbox,
    RadioButton,
    ComboBox,
    ListBox,
    TextField,
    Signature,
    Unknown(i32),
}

impl WidgetKind {
    fn from_raw(t: i32) -> Self {
        match t {
            FPDF_FORMFIELD_PUSHBUTTON => WidgetKind::PushButton,
            FPDF_FORMFIELD_CHECKBOX => WidgetKind::Checkbox,
            FPDF_FORMFIELD_RADIOBUTTON => WidgetKind::RadioButton,
            FPDF_FORMFIELD_COMBOBOX => WidgetKind::ComboBox,
            FPDF_FORMFIELD_LISTBOX => WidgetKind::ListBox,
            FPDF_FORMFIELD_TEXTFIELD => WidgetKind::TextField,
            FPDF_FORMFIELD_SIGNATURE => WidgetKind::Signature,
            other => WidgetKind::Unknown(other),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            WidgetKind::PushButton => "button",
            WidgetKind::Checkbox => "checkbox",
            WidgetKind::RadioButton => "radio",
            WidgetKind::ComboBox => "dropdown",
            WidgetKind::ListBox => "list",
            WidgetKind::TextField => "text",
            WidgetKind::Signature => "signature",
            WidgetKind::Unknown(_) => "field",
        }
    }
}

/// One form widget, de-serialized.
#[derive(Clone, Debug)]
pub struct FormWidget {
    /// PDF-user-space rect: left, top, right, bottom (PDFium FS_RECTF).
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub kind: WidgetKind,
    pub name: String,
    pub value: String,
    /// The export label of this checkbox or radio button.
    pub export_value: String,
    /// Selection is per widget. The field value is shared by the group.
    pub checked: bool,
    pub read_only: bool,
    pub required: bool,
}

impl FormWidget {
    /// True only for the selected checkable widget, even in a shared field.
    pub fn checked(&self) -> bool {
        self.checked
    }

    /// Display name: Acrobat chains field names as
    /// `topmostSubform[0].Page1[0]....`. The last segment is the
    /// human-meaningful one.
    fn display_name(&self) -> String {
        let last = self.name.rsplit('.').next().unwrap_or(&self.name);
        let trimmed = last
            .strip_suffix(']')
            .and_then(|s| {
                let before_digits = s.trim_end_matches(|ch: char| ch.is_ascii_digit());
                (before_digits.len() < s.len())
                    .then(|| before_digits.strip_suffix('['))
                    .flatten()
            })
            .unwrap_or(last);
        if trimmed.is_empty() {
            self.name.clone()
        } else {
            trimmed.to_string()
        }
    }

    /// One-line render for the document stream. Placement (which section it
    /// belongs to) is done by the layout pipeline via the rect.
    pub fn markdown_line(&self) -> String {
        let mut s = String::new();
        let name = self.display_name();
        match self.kind {
            WidgetKind::Checkbox | WidgetKind::RadioButton => {
                let marker = if self.checked() { "[x]" } else { "[ ]" };
                let label = if self.export_value.is_empty() || self.export_value == "Off" {
                    name.as_str()
                } else {
                    self.export_value.as_str()
                };
                s.push_str(&format!("- {marker} {label}"));
                // Unrelated fields often share an export value such as "Yes".
                if !name.is_empty() && label != name {
                    s.push_str(&format!(" ({name})"));
                }
            }
            WidgetKind::TextField | WidgetKind::ListBox | WidgetKind::ComboBox => {
                if self.value.is_empty() {
                    s.push_str(&format!("- **{name}**: _"));
                    s.push('\u{2002}');
                    s.push_str("___");
                } else {
                    s.push_str(&format!("- **{name}**: {}", self.value));
                }
            }
            WidgetKind::Signature => {
                s.push_str(&format!(
                    "- **[signature field{}]**",
                    if name.is_empty() {
                        String::new()
                    } else {
                        format!(" `{name}`")
                    }
                ));
            }
            WidgetKind::PushButton | WidgetKind::Unknown(_) => {
                s.push_str(&format!("- [{}: {}]", self.kind.label(), name));
            }
        }
        let mut hints = String::new();
        if self.required {
            hints.push_str(" (required)");
        }
        if self.read_only {
            hints.push_str(" (read-only)");
        }
        s.push_str(&hints);
        s
    }
}

/// UTF-16LE field strings, pdfium-buffer convention (returns bytes incl NUL).
fn field_string(
    handle: FpdfFormhandle,
    annot: FpdfAnnotation,
    f: unsafe extern "C" fn(
        FpdfFormhandle,
        FpdfAnnotation,
        *mut std::ffi::c_void,
        c_ulong,
    ) -> c_ulong,
) -> String {
    unsafe {
        let need = f(handle, annot, std::ptr::null_mut(), 0) as usize;
        if need == 0 || need > 1 << 20 || !need.is_multiple_of(2) {
            return String::new();
        }
        let mut buf = vec![0u16; (need / 2).max(1)];
        let got = f(
            handle,
            annot,
            buf.as_mut_ptr() as *mut std::ffi::c_void,
            (buf.len() * 2) as c_ulong,
        ) as usize;
        let units = (got / 2).saturating_sub(1).min(buf.len());
        String::from_utf16_lossy(&buf[..units])
    }
}

/// Enumerate every widget on the given open page.
///
/// SAFETY: caller holds the global PDFium core lock; `handle` and `page`
/// are live.
pub(crate) unsafe fn collect_widgets(handle: FpdfFormhandle, page: FpdfPage) -> Vec<FormWidget> {
    let n = unsafe { FPDFPage_GetAnnotCount(page) };
    let mut out = Vec::new();
    if n <= 0 {
        return out;
    }
    // Per-widget state and export values require a loaded form page view.
    // Balance its lifetime inside the page and form guards in load_document.
    struct FormPage(FpdfPage, FpdfFormhandle);
    impl Drop for FormPage {
        fn drop(&mut self) {
            unsafe { FORM_OnBeforeClosePage(self.0, self.1) };
        }
    }
    unsafe { FORM_OnAfterLoadPage(page, handle) };
    let _view = FormPage(page, handle);
    for i in 0..n {
        let annot = unsafe { FPDFPage_GetAnnot(page, i) };
        if annot.is_null() {
            continue;
        }
        let is_widget = unsafe { FPDFAnnot_GetSubtype(annot) } == FPDF_ANNOT_ANNOTATION_WIDGET;
        if !is_widget {
            unsafe { FPDFPage_CloseAnnot(annot) };
            continue;
        }
        let mut rect = FsRect::default();
        let rect_ok = unsafe { FPDFAnnot_GetRect(annot, &mut rect as *mut _) } != 0;
        let kind = WidgetKind::from_raw(unsafe { FPDFAnnot_GetFormFieldType(handle, annot) });
        let flags = unsafe { FPDFAnnot_GetFormFieldFlags(handle, annot) };
        let name = field_string(handle, annot, FPDFAnnot_GetFormFieldName);
        let value = field_string(handle, annot, FPDFAnnot_GetFormFieldValue);
        let (export_value, checked) =
            if matches!(kind, WidgetKind::Checkbox | WidgetKind::RadioButton) {
                (
                    field_string(handle, annot, FPDFAnnot_GetFormFieldExportValue),
                    unsafe { FPDFAnnot_IsChecked(handle, annot) } != 0,
                )
            } else {
                (String::new(), false)
            };
        if rect_ok {
            out.push(FormWidget {
                left: rect.left,
                top: rect.top,
                right: rect.right,
                bottom: rect.bottom,
                kind,
                name: name.trim().to_string(),
                value: value.trim().to_string(),
                export_value: export_value.trim().to_string(),
                checked,
                read_only: (flags as u32 & 0x1) != 0,
                required: (flags as u32 & 0x2) != 0,
            });
        }
        unsafe { FPDFPage_CloseAnnot(annot) };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget(name: &str) -> FormWidget {
        FormWidget {
            left: 0.0,
            top: 0.0,
            right: 100.0,
            bottom: 20.0,
            kind: WidgetKind::TextField,
            name: name.to_string(),
            value: String::new(),
            export_value: String::new(),
            checked: false,
            read_only: false,
            required: false,
        }
    }

    #[test]
    fn checkboxes_keep_field_names_when_export_values_repeat() {
        let mut field = widget("Consent");
        field.kind = WidgetKind::Checkbox;
        field.export_value = "Yes".into();
        field.checked = true;
        assert_eq!(field.markdown_line(), "- [x] Yes (Consent)");
        field.name = "Subscribe".into();
        field.checked = false;
        assert_eq!(field.markdown_line(), "- [ ] Yes (Subscribe)");
        // No duplicated field name when it is also the option label.
        field.export_value = field.name.clone();
        assert_eq!(field.markdown_line(), "- [ ] Subscribe");
    }

    #[test]
    fn display_name_strips_array_index_suffix_and_preserves_plain_names() {
        assert_eq!(
            widget("topmostSubform[0].Page1[0].FirstName[0]").display_name(),
            "FirstName"
        );
        assert_eq!(widget("Line12[42]").display_name(), "Line12");
        // Negative: non-numeric bracket or trailing digits without brackets stay intact.
        assert_eq!(widget("Field2").display_name(), "Field2");
        assert_eq!(widget("Item[abc]").display_name(), "Item[abc]");
        assert_eq!(widget("Item[]").display_name(), "Item[]");
    }
}
