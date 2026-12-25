//! 증권사 키를 OS 보안 저장소에 보관한다 (설계서 10장).
//!
//! Windows 자격 증명 관리자, macOS 키체인, Linux Secret Service를 쓴다. 저장소를 쓸 수
//! 없으면 파일에 대신 저장하지 않는다. 오류에는 키의 일부가 들어 있을 수 있으므로 내용을
//! 출력하지 않는다. Linux에서는 응답을 기다리므로 비동기 코드에서는 [`run`]으로 부른다.

use keyring::{Entry, Error};
use serde::de::DeserializeOwned;
use serde::Serialize;

const SERVICE: &str = "dev.stockpet.desktop";
pub const TOSS: &str = "toss";
pub const KB: &str = "kb";

pub fn load<T: DeserializeOwned>(account: &str) -> Option<T> {
    let json = Entry::new(SERVICE, account).ok()?.get_password().ok()?;
    serde_json::from_str(&json).ok()
}

pub fn save(account: &str, keys: &impl Serialize) -> Result<(), String> {
    let failed = || "키를 OS 보안 저장소에 저장하지 못했습니다".to_string();
    let json = serde_json::to_string(keys).map_err(|_| failed())?;
    let entry = Entry::new(SERVICE, account).map_err(|_| failed())?;
    entry.set_password(&json).map_err(|_| failed())
}

pub fn delete(account: &str) -> Result<(), String> {
    match Entry::new(SERVICE, account).and_then(|entry| entry.delete_credential()) {
        // 저장소가 없으면 저장된 키도 없다.
        Ok(()) | Err(Error::NoEntry | Error::NoDefaultStore) => Ok(()),
        Err(_) => {
            Err("저장된 키를 지우지 못했습니다. OS의 자격 증명 관리에서 직접 지우세요".into())
        }
    }
}

/// 저장소 작업을 별도 스레드에서 실행한다.
pub async fn run(job: impl FnOnce() -> Result<(), String> + Send + 'static) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .unwrap_or_else(|_| Err("보안 저장소 작업이 중단됐습니다".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use stockpet_providers::toss::Credentials;

    /// 실제 OS 저장소를 쓰므로 직접 실행한다: `cargo test -p stockpet vault -- --ignored`
    #[test]
    #[ignore = "OS 보안 저장소가 필요함"]
    fn round_trip_in_os_store() {
        let account = "self-test";
        let keys = Credentials {
            client_id: "fake-id".into(),
            client_secret: "fake-secret".into(),
            account: Some(7),
        };
        save(account, &keys).unwrap();
        assert_eq!(
            load::<Credentials>(account).unwrap().client_secret,
            "fake-secret"
        );
        delete(account).unwrap();
        assert!(load::<Credentials>(account).is_none());
        delete(account).unwrap();
    }
}
