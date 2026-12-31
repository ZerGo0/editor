//! Generic passwords in the user's login keychain, stored by service and account. Values are
//! bytes and are never logged. Errors are the OSStatus returned by Security.framework.

use crate::sys::keychain as imp;

/// Reads the generic password for `service` and `account`, or `None` if none is stored.
pub fn get(service: &str, account: &str) -> Result<Option<Vec<u8>>, i32> {
    imp::get(service, account)
}

/// Stores `value` as the generic password for `service` and `account`, replacing any existing one.
pub fn set(service: &str, account: &str, value: &[u8]) -> Result<(), i32> {
    imp::set(service, account, value)
}

/// Removes the generic password for `service` and `account`; deleting one that isn't there succeeds.
pub fn delete(service: &str, account: &str) -> Result<(), i32> {
    imp::delete(service, account)
}
