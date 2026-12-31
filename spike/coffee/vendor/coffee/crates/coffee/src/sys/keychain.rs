//! Generic passwords in the login keychain through Security.framework: service and account only,
//! with no access group. Values are passed in and out as bytes and never logged.

use super::cf::{self, Cf, CfDict, CFTypeRef};
use std::ptr;

#[cfg_attr(not(coffee_dev), link(name = "Security", kind = "framework"))]
unsafe extern "C" {
    static kSecClass: CFTypeRef;
    static kSecClassGenericPassword: CFTypeRef;
    static kSecAttrService: CFTypeRef;
    static kSecAttrAccount: CFTypeRef;
    static kSecReturnData: CFTypeRef;
    static kSecMatchLimit: CFTypeRef;
    static kSecMatchLimitOne: CFTypeRef;
    static kSecValueData: CFTypeRef;
    fn SecItemCopyMatching(query: CFTypeRef, result: *mut CFTypeRef) -> i32;
    fn SecItemAdd(attributes: CFTypeRef, result: *mut CFTypeRef) -> i32;
    fn SecItemUpdate(query: CFTypeRef, attributes: CFTypeRef) -> i32;
    fn SecItemDelete(query: CFTypeRef) -> i32;
}

const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;

/// The dictionary matching one generic password: its class, service and account, and nothing else.
fn base_query(service: &str, account: &str) -> (cf::CfString, cf::CfString, CfDict) {
    let service = cf::CfString::new(service);
    let account = cf::CfString::new(account);
    let keys = [unsafe { kSecClass }, unsafe { kSecAttrService }, unsafe { kSecAttrAccount }];
    let values = [unsafe { kSecClassGenericPassword }, service.0.ptr(), account.0.ptr()];
    // SAFETY: every pointer is a live CFString, retained by the dictionary; the query owns it.
    let query = unsafe { CfDict::new_raw(&keys, &values) };
    (service, account, query)
}

pub(crate) fn get(service: &str, account: &str) -> Result<Option<Vec<u8>>, i32> {
    let service_string = cf::CfString::new(service);
    let account_string = cf::CfString::new(account);
    let keys = [
        unsafe { kSecClass },
        unsafe { kSecAttrService },
        unsafe { kSecAttrAccount },
        unsafe { kSecReturnData },
        unsafe { kSecMatchLimit },
    ];
    let values = [
        unsafe { kSecClassGenericPassword },
        service_string.0.ptr(),
        account_string.0.ptr(),
        unsafe { cf::kCFBooleanTrue },
        unsafe { kSecMatchLimitOne },
    ];
    // SAFETY: all keys and values are live CF objects; the dictionary retains them.
    let query = unsafe { CfDict::new_raw(&keys, &values) };
    let mut result: CFTypeRef = ptr::null();
    // SAFETY: a live query dictionary and an out pointer we initialize; the copy is +1 owned.
    let status = unsafe { SecItemCopyMatching(query.cf().ptr(), &mut result) };
    if status == ERR_SEC_ITEM_NOT_FOUND {
        return Ok(None);
    }
    if status != 0 {
        return Err(status);
    }
    // SAFETY: on success `result` is a +1 CFData returned by CopyMatching.
    let Some(data) = (unsafe { Cf::own(result) }) else {
        return Ok(None);
    };
    Ok(Some(cf::data_bytes(&data).to_vec()))
}

pub(crate) fn set(service: &str, account: &str, value: &[u8]) -> Result<(), i32> {
    let (_service, _account, query) = base_query(service, account);
    let data = cf::data(value);
    let update_keys = [unsafe { kSecValueData }];
    let update_values = [data.ptr()];
    // SAFETY: a live CFData value for kSecValueData; retained by the dictionary.
    let update = unsafe { CfDict::new_raw(&update_keys, &update_values) };
    // SAFETY: two live dictionaries and a null attributes-to-update pointer is not used; both
    // match the same item attributes.
    let status = unsafe { SecItemUpdate(query.cf().ptr(), update.cf().ptr()) };
    if status == 0 {
        return Ok(());
    }
    if status != ERR_SEC_ITEM_NOT_FOUND {
        return Err(status);
    }
    let service_string = cf::CfString::new(service);
    let account_string = cf::CfString::new(account);
    let add_keys = [unsafe { kSecClass }, unsafe { kSecAttrService }, unsafe { kSecAttrAccount }, unsafe { kSecValueData }];
    let add_values = [
        unsafe { kSecClassGenericPassword },
        service_string.0.ptr(),
        account_string.0.ptr(),
        data.ptr(),
    ];
    // SAFETY: all keys and values are live CF objects; the dictionary retains them.
    let add = unsafe { CfDict::new_raw(&add_keys, &add_values) };
    // SAFETY: a live attributes dictionary; no result is requested.
    let status = unsafe { SecItemAdd(add.cf().ptr(), ptr::null_mut()) };
    if status == ERR_SEC_DUPLICATE_ITEM {
        // SAFETY: live query and update dictionaries, as above.
        let retried = unsafe { SecItemUpdate(query.cf().ptr(), update.cf().ptr()) };
        return if retried == 0 { Ok(()) } else { Err(retried) };
    }
    if status == 0 { Ok(()) } else { Err(status) }
}

pub(crate) fn delete(service: &str, account: &str) -> Result<(), i32> {
    let (_service, _account, query) = base_query(service, account);
    // SAFETY: a live query dictionary matching the item's class, service and account.
    let status = unsafe { SecItemDelete(query.cf().ptr()) };
    if status == 0 || status == ERR_SEC_ITEM_NOT_FOUND { Ok(()) } else { Err(status) }
}
