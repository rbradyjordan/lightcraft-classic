//! macOS services LightCraft Classic asks the host for: whether Caps Lock is on (Lightroom's auto advance) and
//! moving a file to the Trash (Delete from Disk; the file can be put back from the Trash, nothing is deleted
//! outright).

use objc2_app_kit::{NSEvent, NSEventModifierFlags};
use objc2_foundation::{NSFileManager, NSString, NSURL};

/// Whether Caps Lock is on now.
pub fn caps_lock() -> bool {
    NSEvent::modifierFlags_class().contains(NSEventModifierFlags::CapsLock)
}

/// Move `path` to the user's Trash.
pub fn to_trash(path: &str) -> Result<(), String> {
    if !std::path::Path::new(path).exists() {
        return Err("the file is missing".into());
    }
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None).map_err(|e| e.localizedDescription().to_string())
}
