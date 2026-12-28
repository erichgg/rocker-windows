//! The key everything is locked with. Windows keeps it for whoever is signed in, so the files can't be read from
//! another account or another PC. The locking itself is Windows' own AES-256-GCM.

use std::io;

use windows::Win32::Foundation::{HLOCAL, LocalFree, NTSTATUS};
use windows::Win32::Security::Cryptography::*;
use windows::core::PCWSTR;

/// Goes in front of everything locked: a number used once, and the seal that shows it hasn't changed.
pub const EXTRA: usize = 12 + 16;
/// Keeps another program's use of the same Windows call from being mistaken for ours. It isn't a secret.
const OURS: &[u8] = b"Desk Control clipboard history 1";

pub struct Key(BCRYPT_KEY_HANDLE);

// Windows lets one key be used from several threads when nothing is chained between calls, and nothing is here.
unsafe impl Send for Key {}
unsafe impl Sync for Key {}

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { BCryptDestroyKey(self.0) };
    }
}

fn ok(status: NTSTATUS) -> io::Result<()> {
    status.ok().map_err(io::Error::from)
}

fn random(into: &mut [u8]) -> io::Result<()> {
    ok(unsafe { BCryptGenRandom(None, into, BCRYPT_USE_SYSTEM_PREFERRED_RNG) })
}

/// Clear something out of memory, in a way the compiler can't leave out.
pub fn clear(bytes: &mut [u8]) {
    for b in bytes {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
}

impl Key {
    /// A new key, and the same key wrapped by Windows for keeping in a file.
    pub fn new() -> io::Result<(Key, Vec<u8>)> {
        let mut secret = [0u8; 32];
        random(&mut secret)?;
        let made = Key::from(&secret).and_then(|key| Ok((key, wrap(&mut secret)?)));
        clear(&mut secret);
        made
    }

    /// Fails for another account, another PC, or a damaged file.
    pub fn unwrap(wrapped: &[u8]) -> io::Result<Key> {
        let mut plain = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(&blob(wrapped), None, Some(&blob(OURS)), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut plain).map_err(io::Error::from)?;
            let secret = std::slice::from_raw_parts_mut(plain.pbData, plain.cbData as usize);
            let key = if secret.len() == 32 { Key::from(secret) } else { Err(io::ErrorKind::InvalidData.into()) };
            clear(secret);
            LocalFree(Some(HLOCAL(plain.pbData.cast())));
            key
        }
    }

    fn from(secret: &[u8]) -> io::Result<Key> {
        let mut key = BCRYPT_KEY_HANDLE::default();
        ok(unsafe { BCryptGenerateSymmetricKey(BCRYPT_AES_GCM_ALG_HANDLE, &mut key, None, secret, 0) })?;
        Ok(Key(key))
    }

    /// `about` isn't kept. It has to be the same again to open it, so nothing can be moved to another place.
    pub fn seal(&self, about: &[u8], plain: &[u8]) -> io::Result<Vec<u8>> {
        let mut out = vec![0; EXTRA + plain.len()];
        let (extra, body) = out.split_at_mut(EXTRA);
        let (nonce, tag) = extra.split_at_mut(12);
        random(nonce)?;
        let (info, mut done) = (info(nonce, tag, about), 0);
        ok(unsafe { BCryptEncrypt(self.0, Some(plain), Some(std::ptr::from_ref(&info).cast()), None, Some(body), &mut done, BCRYPT_FLAGS(0)) })?;
        Ok(out)
    }

    /// Nothing when even one bit is different from what was sealed.
    pub fn open(&self, about: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
        let (nonce, rest) = sealed.split_at_checked(12)?;
        let (tag, body) = rest.split_at_checked(16)?;
        let (mut plain, mut done) = (vec![0; body.len()], 0);
        let info = info(nonce, tag, about);
        let went = unsafe { BCryptDecrypt(self.0, Some(body), Some(std::ptr::from_ref(&info).cast()), None, Some(&mut plain), &mut done, BCRYPT_FLAGS(0)) };
        went.is_ok().then_some(plain)
    }
}

/// Windows only writes to the tag, and only when sealing.
fn info(nonce: &[u8], tag: &[u8], about: &[u8]) -> BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_ptr().cast_mut(),
        cbNonce: nonce.len() as u32,
        pbAuthData: about.as_ptr().cast_mut(),
        cbAuthData: about.len() as u32,
        pbTag: tag.as_ptr().cast_mut(),
        cbTag: tag.len() as u32,
        ..Default::default()
    }
}

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr().cast_mut() }
}

fn wrap(secret: &mut [u8]) -> io::Result<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&blob(secret), PCWSTR::null(), Some(&blob(OURS)), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).map_err(io::Error::from)?;
        let wrapped = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        Ok(wrapped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_with_the_same_key_and_nothing_else() {
        let (key, wrapped) = Key::new().unwrap();
        let sealed = key.seal(b"1", b"made-up words").unwrap();
        assert!(!sealed.windows(4).any(|w| w == b"made"));
        assert_eq!(Key::unwrap(&wrapped).unwrap().open(b"1", &sealed).unwrap(), b"made-up words");
        assert!(key.open(b"2", &sealed).is_none(), "moved to another place");
        assert!(Key::new().unwrap().0.open(b"1", &sealed).is_none(), "another key");
        for i in 0..sealed.len() {
            let mut bad = sealed.clone();
            bad[i] ^= 1;
            assert!(key.open(b"1", &bad).is_none(), "byte {i}");
        }
        assert!(key.open(b"1", &sealed[..20]).is_none());
        assert!(Key::unwrap(&wrapped[..wrapped.len() - 1]).is_err());
        assert_eq!(key.open(b"", &key.seal(b"", b"").unwrap()).unwrap(), b"");
    }
}
