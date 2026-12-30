//! Starting at login. macOS itself is asked for the state, so the setting
//! never lies.

use crate::log;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

pub fn is_on() -> bool {
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}

/// Fails outside an app bundle.
pub fn apply(on: bool) -> bool {
    if on == is_on() {
        return true;
    }
    let s = unsafe { SMAppService::mainAppService() };
    let r = unsafe { if on { s.registerAndReturnError() } else { s.unregisterAndReturnError() } };
    if let Err(e) = &r {
        log::write(&format!("start at login: {}", e.localizedDescription()));
    }
    r.is_ok()
}
