//! 운영체제의 자격 증명 저장소(맥은 키체인, 윈도우는 자격 증명 관리자)에 글 하나를 보관한다.
//!
//! `security`나 `cmdkey` 같은 명령을 부르면 비밀값이 명령줄 인자로 다른 프로세스에 보이므로 함수를 직접 부른다.
//! 파일에는 쓰지 않는다. 저장소를 쓸 수 없을 때 어떻게 할지는 부른 쪽이 정한다.

/// 이 앱만 쓰는 이름. 다른 앱과 토큰을 함께 쓰면 갱신할 때 서로 무효가 된다.
#[cfg(any(target_os = "macos", windows))]
const SERVICE: &str = "kr.hossam.ideaboard.feedback";
#[cfg(any(target_os = "macos", windows))]
const ACCOUNT: &str = "github";
/// 접근을 묻는 창과 키체인 앱에 보이는 이름.
#[cfg(any(target_os = "macos", windows))]
const LABEL: &str = "Hossam Idea Board";

/// 저장소가 잠겼거나 접근을 거부했다.
#[derive(Debug)]
pub struct Unusable;

pub trait Store: Send + Sync {
    /// 보관한 값이 있는지. 맥에서는 값을 읽지 않으므로 접근 허용을 묻지 않는다.
    fn exists(&self) -> Result<bool, Unusable>;
    fn load(&self) -> Result<Option<String>, Unusable>;
    fn save(&self, value: &str) -> Result<(), Unusable>;
    /// 없으면 아무 일도 하지 않는다.
    fn delete(&self) -> Result<(), Unusable>;
}

pub struct System;

#[cfg(target_os = "macos")]
impl Store for System {
    fn exists(&self) -> Result<bool, Unusable> {
        use security_framework::item::{ItemClass, ItemSearchOptions};
        let mut search = ItemSearchOptions::new();
        search.class(ItemClass::generic_password()).service(SERVICE).account(ACCOUNT);
        Ok(found(search.search())?.is_some())
    }

    fn load(&self) -> Result<Option<String>, Unusable> {
        let value = found(security_framework::passwords::get_generic_password(SERVICE, ACCOUNT))?;
        value.map(|bytes| String::from_utf8(bytes).map_err(|_| Unusable)).transpose()
    }

    fn save(&self, value: &str) -> Result<(), Unusable> {
        use security_framework::passwords::{set_generic_password_options, PasswordOptions};
        // 있던 항목을 고치지 않고 새로 넣는다. 접근을 허용하는 앱이 지금 실행 중인 앱으로 새로 정해진다.
        self.delete()?;
        let mut options = PasswordOptions::new_generic_password(SERVICE, ACCOUNT);
        options.set_label(LABEL);
        set_generic_password_options(value.as_bytes(), options).map_err(|_| Unusable)
    }

    fn delete(&self) -> Result<(), Unusable> {
        found(security_framework::passwords::delete_generic_password(SERVICE, ACCOUNT)).map(|_| ())
    }
}

/// 항목이 없다는 답은 실패가 아니다.
#[cfg(target_os = "macos")]
fn found<T>(result: security_framework::base::Result<T>) -> Result<Option<T>, Unusable> {
    const NOT_FOUND: i32 = -25300; // errSecItemNotFound
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.code() == NOT_FOUND => Ok(None),
        Err(_) => Err(Unusable),
    }
}

#[cfg(windows)]
impl Store for System {
    fn exists(&self) -> Result<bool, Unusable> {
        Ok(self.load()?.is_some())
    }

    fn load(&self) -> Result<Option<String>, Unusable> {
        use windows_sys::Win32::Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC};
        let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: 이름은 널로 끝나고, 성공했을 때만 돌려받은 구조체를 읽은 뒤 놓는다.
        let bytes = unsafe {
            if !succeeded(CredReadW(wide(SERVICE).as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential))? {
                return Ok(None);
            }
            let CREDENTIALW { CredentialBlob: blob, CredentialBlobSize: size, .. } = *credential;
            let bytes = if blob.is_null() { Vec::new() } else { std::slice::from_raw_parts(blob, size as usize).to_vec() };
            CredFree(credential.cast());
            bytes
        };
        String::from_utf8(bytes).map(Some).map_err(|_| Unusable)
    }

    fn save(&self, value: &str) -> Result<(), Unusable> {
        use windows_sys::Win32::Security::Credentials::{CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC};
        let (mut target, mut comment, mut user) = (wide(SERVICE), wide(LABEL), wide(ACCOUNT));
        // SAFETY: 정수와 포인터뿐인 구조체라 0으로 채워도 되고, 가리키는 글은 부르는 동안 살아 있다. 값은 읽기만 한다.
        let written = unsafe {
            let credential = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: target.as_mut_ptr(),
                Comment: comment.as_mut_ptr(),
                UserName: user.as_mut_ptr(),
                CredentialBlobSize: value.len() as u32,
                CredentialBlob: value.as_ptr().cast_mut(),
                // 이 컴퓨터의 이 사용자만 쓴다. 다른 컴퓨터로 옮겨 가지 않는다.
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                ..std::mem::zeroed()
            };
            CredWriteW(&credential, 0)
        };
        if succeeded(written)? { Ok(()) } else { Err(Unusable) }
    }

    fn delete(&self) -> Result<(), Unusable> {
        use windows_sys::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};
        // SAFETY: 이름은 널로 끝난다.
        succeeded(unsafe { CredDeleteW(wide(SERVICE).as_ptr(), CRED_TYPE_GENERIC, 0) }).map(|_| ())
    }
}

/// 항목이 없으면 거짓이다. 바로 앞에서 부른 함수의 오류 번호를 읽는다.
#[cfg(windows)]
fn succeeded(ok: i32) -> Result<bool, Unusable> {
    const NOT_FOUND: i32 = 1168; // ERROR_NOT_FOUND
    if ok != 0 {
        return Ok(true);
    }
    if std::io::Error::last_os_error().raw_os_error() == Some(NOT_FOUND) { Ok(false) } else { Err(Unusable) }
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(not(any(target_os = "macos", windows)))]
impl Store for System {
    fn exists(&self) -> Result<bool, Unusable> {
        Err(Unusable)
    }
    fn load(&self) -> Result<Option<String>, Unusable> {
        Err(Unusable)
    }
    fn save(&self, _: &str) -> Result<(), Unusable> {
        Err(Unusable)
    }
    fn delete(&self) -> Result<(), Unusable> {
        Err(Unusable)
    }
}
