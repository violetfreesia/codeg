//! Best-effort detection of whether the host desktop session is currently
//! screen-locked.
//!
//! Used by the chat-channel event subscriber when "Only push when screen is
//! locked" is enabled: passive desktop notifications (turn complete, errors,
//! permission/question prompts) are suppressed while the user is actively at
//! an unlocked desktop, and delivered once the screen is locked.
//!
//! Design choices:
//! - Strict lock check only (display sleep without lock does not count).
//! - Zero extra OS permissions required (no Screen Recording / Accessibility
//!   TCC prompt on macOS).
//! - Fail open (`true`) when no GUI session exists (e.g. headless
//!   `codeg-server`, SSH session, or unsupported platform) so remote/headless
//!   hosts never silently drop notifications.

/// Returns `true` when the desktop session is locked (or when lock state cannot
/// be observed because there is no interactive GUI session).
pub fn is_screen_locked() -> bool {
    platform::is_screen_locked()
}

#[cfg(target_os = "macos")]
mod platform {
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::number::CFNumber;
    use core_foundation::string::CFString;
    use core_foundation_sys::dictionary::CFDictionaryRef;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
    }

    pub(super) fn is_screen_locked() -> bool {
        // SAFETY: `CGSessionCopyCurrentDictionary` returns a newly retained
        // CFDictionaryRef (following the CoreFoundation Create Rule) or NULL
        // when no WindowServer GUI session is attached.
        let dict_ref = unsafe { CGSessionCopyCurrentDictionary() };
        if dict_ref.is_null() {
            // Headless / SSH / no GUI session: fail open so notifications are
            // still delivered.
            return true;
        }
        // SAFETY: `dict_ref` is non-null and owned by us under the Create Rule.
        let dict: CFDictionary<CFString, CFType> =
            unsafe { CFDictionary::wrap_under_create_rule(dict_ref) };

        let key = CFString::from_static_string("CGSSessionScreenIsLocked");
        match dict.find(&key) {
            Some(val) => {
                if let Some(b) = val.downcast::<CFBoolean>() {
                    bool::from(b)
                } else if let Some(n) = val.downcast::<CFNumber>() {
                    n.to_i64().map(|v| v != 0).unwrap_or(false)
                } else {
                    false
                }
            }
            // Key is absent while the desktop session is unlocked.
            None => false,
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, OpenInputDesktop, DESKTOP_SWITCHDESKTOP,
    };

    pub(super) fn is_screen_locked() -> bool {
        // SAFETY: Win32 `OpenInputDesktop` / `CloseDesktop` with valid flags.
        // When the secure lock screen desktop (Winlogon) is active, or when
        // running without an interactive desktop (headless service), opening
        // the input desktop fails and returns null.
        unsafe {
            let desktop = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
            if desktop.is_null() {
                true
            } else {
                CloseDesktop(desktop);
                false
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    pub(super) fn is_screen_locked() -> bool {
        // Linux / headless environments: fail open so notifications are not
        // silently suppressed.
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_lock_probe_does_not_panic() {
        let _locked = is_screen_locked();
    }
}
