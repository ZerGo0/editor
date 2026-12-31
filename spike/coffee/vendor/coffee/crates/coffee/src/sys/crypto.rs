//! SHA-256 and AES-256-GCM through CommonCrypto, and Ed25519 verification through
//! Security.framework. No elliptic-curve code lives here: the curve arithmetic is the platform's.

use super::cf::{self, Cf, CfDict, CFTypeRef};
use super::dyld;
use std::ffi::c_void;
use std::io::{self, Read};
use std::ptr;

#[repr(C)]
struct Sha256Ctx {
    count: [u32; 2],
    hash: [u32; 8],
    wbuf: [u32; 16],
}

unsafe extern "C" {
    fn CC_SHA256_Init(c: *mut Sha256Ctx) -> i32;
    fn CC_SHA256_Update(c: *mut Sha256Ctx, data: *const c_void, len: u32) -> i32;
    fn CC_SHA256_Final(md: *mut u8, c: *mut Sha256Ctx) -> i32;
    fn CCCrypt(
        operation: u32,
        algorithm: u32,
        options: u32,
        key: *const c_void,
        key_length: usize,
        iv: *const c_void,
        data_in: *const c_void,
        data_in_length: usize,
        data_out: *mut c_void,
        data_out_available: usize,
        data_out_moved: *mut usize,
    ) -> i32;
}

struct Sha256(Sha256Ctx);

impl Sha256 {
    fn new() -> Sha256 {
        let mut ctx = Sha256Ctx { count: [0; 2], hash: [0; 8], wbuf: [0; 16] };
        // SAFETY: `ctx` is owned, aligned storage for CC_SHA256_CTX, initialized by Init.
        let status = unsafe { CC_SHA256_Init(&mut ctx) };
        assert!(status == 1, "CC_SHA256_Init failed ({status})");
        Sha256(ctx)
    }

    fn update(&mut self, bytes: &[u8]) {
        const CHUNK: usize = 1 << 30;
        for chunk in bytes.chunks(CHUNK) {
            // SAFETY: `chunk` is valid for its length; CC_LONG is u32, and each chunk fits.
            let status = unsafe { CC_SHA256_Update(&mut self.0, chunk.as_ptr() as *const c_void, chunk.len() as u32) };
            assert!(status == 1, "CC_SHA256_Update failed ({status})");
        }
    }

    fn finish(mut self) -> [u8; 32] {
        let mut digest = [0u8; 32];
        // SAFETY: `digest` is 32 writable bytes, the SHA-256 digest length.
        let status = unsafe { CC_SHA256_Final(digest.as_mut_ptr(), &mut self.0) };
        assert!(status == 1, "CC_SHA256_Final failed ({status})");
        digest
    }
}

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finish()
}

pub(crate) fn sha256_file(path: &std::path::Path) -> io::Result<[u8; 32]> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finish())
}

const KCC_ENCRYPT: u32 = 0;
const KCC_ALGORITHM_AES: u32 = 0;
const KCC_OPTION_ECB_MODE: u32 = 2;

fn aes256_encrypt_block(key: &[u8; 32], block: &[u8; 16]) -> Option<[u8; 16]> {
    let mut output = [0u8; 16];
    let mut moved = 0usize;
    // SAFETY: `key` is 32 bytes and `block` 16; `output` is 16 writable bytes, and CCCrypt with
    // ECB and a null IV writes one block for one block of input. `moved` is an out slot.
    let status = unsafe {
        CCCrypt(
            KCC_ENCRYPT,
            KCC_ALGORITHM_AES,
            KCC_OPTION_ECB_MODE,
            key.as_ptr().cast(),
            32,
            ptr::null(),
            block.as_ptr().cast(),
            16,
            output.as_mut_ptr().cast(),
            16,
            &mut moved,
        )
    };
    (status == 0 && moved == 16).then_some(output)
}

fn ghash_mul(x: u128, y: u128) -> u128 {
    let mut result = 0u128;
    let mut value = y;
    for bit in (0..128).rev() {
        if (x >> bit) & 1 != 0 {
            result ^= value;
        }
        let carry = value & 1 != 0;
        value >>= 1;
        if carry {
            value ^= 0xe1u128 << 120;
        }
    }
    result
}

pub(crate) fn open_aes256_gcm(key: &[u8; 32], sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < 28 {
        return None;
    }
    let (nonce, rest) = sealed.split_at(12);
    let (ciphertext, tag) = rest.split_at(rest.len() - 16);
    let hash_key = u128::from_be_bytes(aes256_encrypt_block(key, &[0u8; 16])?);
    let mut j0 = [0u8; 16];
    j0[..12].copy_from_slice(nonce);
    j0[15] = 1;
    let mask = u128::from_be_bytes(aes256_encrypt_block(key, &j0)?);
    let mut state = 0u128;
    for chunk in ciphertext.chunks(16) {
        let mut block = [0u8; 16];
        block[..chunk.len()].copy_from_slice(chunk);
        state ^= u128::from_be_bytes(block);
        state = ghash_mul(state, hash_key);
    }
    let bit_length = (ciphertext.len() as u64).checked_mul(8)?;
    let mut lengths = [0u8; 16];
    lengths[8..].copy_from_slice(&bit_length.to_be_bytes());
    state ^= u128::from_be_bytes(lengths);
    let expected = (ghash_mul(state, hash_key) ^ mask).to_be_bytes();
    let mut difference = 0u8;
    for (left, right) in expected.iter().zip(tag) {
        difference |= left ^ right;
    }
    if difference != 0 {
        return None;
    }
    let mut plaintext = Vec::with_capacity(ciphertext.len());
    let mut counter = 2u32;
    for chunk in ciphertext.chunks(16) {
        let mut block = [0u8; 16];
        block[..12].copy_from_slice(nonce);
        block[12..].copy_from_slice(&counter.to_be_bytes());
        let keystream = aes256_encrypt_block(key, &block)?;
        for (index, byte) in chunk.iter().enumerate() {
            plaintext.push(byte ^ keystream[index]);
        }
        counter = counter.checked_add(1)?;
    }
    Some(plaintext)
}

#[cfg_attr(not(coffee_dev), link(name = "Security", kind = "framework"))]
unsafe extern "C" {
    static kSecAttrKeyType: CFTypeRef;
    static kSecAttrKeyClass: CFTypeRef;
    static kSecAttrKeyClassPublic: CFTypeRef;
    fn SecKeyCreateWithData(key_data: CFTypeRef, attributes: CFTypeRef, error: *mut CFTypeRef) -> CFTypeRef;
    fn SecKeyVerifySignature(key: CFTypeRef, algorithm: CFTypeRef, signed_data: CFTypeRef, signature: CFTypeRef, error: *mut CFTypeRef) -> u8;
}

fn security_constant(name: &std::ffi::CStr) -> Option<CFTypeRef> {
    let address = dyld::symbol(name)?;
    // SAFETY: the address is a live Security framework CFStringRef global, so reading it yields
    // the retained pointer it holds.
    Some(unsafe { *(address as *const CFTypeRef) })
}

pub(crate) fn verify_ed25519(public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    let (Some(key_type_ed25519), Some(algorithm)) = (
        security_constant(c"kSecAttrKeyTypeEd25519"),
        security_constant(c"kSecKeyAlgorithmEdDSASignatureMessageCurve25519SHA512"),
    ) else {
        return false;
    };
    let key_data = cf::data(public_key);
    let message_data = cf::data(message);
    let signature_data = cf::data(signature);
    let attribute_keys = [unsafe { kSecAttrKeyType }, unsafe { kSecAttrKeyClass }];
    let attribute_values = [key_type_ed25519, unsafe { kSecAttrKeyClassPublic }];
    // SAFETY: a key and class CFString constant retained by the dictionary.
    let attributes = unsafe { CfDict::new_raw(&attribute_keys, &attribute_values) };
    let mut error: CFTypeRef = ptr::null();
    // SAFETY: live CFData and CFDictionary arguments; Create returns a +1 SecKeyRef or null, and
    // a +1 CFErrorRef in `error` when it fails.
    let key = unsafe { SecKeyCreateWithData(key_data.ptr(), attributes.cf().ptr(), &mut error) };
    release_error(error);
    // SAFETY: on success `key` is a +1 object owned by the returned Cf, released on drop.
    let Some(key) = (unsafe { Cf::own(key) }) else {
        return false;
    };
    let mut error: CFTypeRef = ptr::null();
    // SAFETY: a live SecKey, CFData message and signature, and the algorithm constant; error is
    // a +1 CFErrorRef when non-null.
    let ok = unsafe { SecKeyVerifySignature(key.ptr(), algorithm, message_data.ptr(), signature_data.ptr(), &mut error) };
    release_error(error);
    ok != 0
}

fn release_error(error: CFTypeRef) {
    if !error.is_null() {
        // SAFETY: Security's error out-parameter is a +1 CFErrorRef.
        drop(unsafe { Cf::own(error) });
    }
}
