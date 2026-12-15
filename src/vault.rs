//! Сейф паролей: один зашифрованный файл `%APPDATA%\ari-neo\vault.bin`.
//! Ключ выводится из мастер-пароля (Argon2id), данные шифруются
//! XChaCha20-Poly1305. Сервер не нужен: всё локально.

use std::path::{Path, PathBuf};

use argon2::Argon2;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use chacha20poly1305::{
    aead::{Aead, KeyInit},
    XChaCha20Poly1305, XNonce,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub site: String,
    pub login: String,
    pub password: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Contents {
    #[serde(default)]
    entries: Vec<Entry>,
    #[serde(default)]
    next_id: u64,
}

#[derive(Serialize, Deserialize)]
struct VaultFile {
    version: u8,
    salt: String,
    nonce: String,
    data: String,
}

pub struct Vault {
    path: PathBuf,
    salt: [u8; SALT_LEN],
    key: [u8; 32],
    contents: Contents,
}

impl Drop for Vault {
    fn drop(&mut self) {
        self.key.zeroize();
        for entry in &mut self.contents.entries {
            entry.password.zeroize();
        }
    }
}

pub fn exists(path: &Path) -> bool {
    path.exists()
}

fn derive_key(master: &str, salt: &[u8]) -> Result<[u8; 32], String> {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(master.as_bytes(), salt, &mut key)
        .map_err(|_| "не удалось посчитать ключ".to_string())?;
    Ok(key)
}

fn cipher(key: &[u8; 32]) -> Result<XChaCha20Poly1305, String> {
    XChaCha20Poly1305::new_from_slice(key).map_err(|_| "неверный ключ".to_string())
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes
}

impl Vault {
    /// Создаёт новый сейф под мастер-пароль.
    pub fn create(path: &Path, master: &str) -> Result<Self, String> {
        if master.chars().count() < 4 {
            return Err("мастер-пароль слишком короткий".into());
        }
        if path.exists() {
            return Err("сейф уже существует".into());
        }
        let salt = random_bytes::<SALT_LEN>();
        let key = derive_key(master, &salt)?;
        let vault = Self {
            path: path.to_path_buf(),
            salt,
            key,
            contents: Contents {
                entries: Vec::new(),
                next_id: 1,
            },
        };
        vault.save()?;
        Ok(vault)
    }

    /// Отпирает существующий сейф; неверный пароль сюда не пройдёт.
    pub fn unlock(path: &Path, master: &str) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|_| "сейф не найден".to_string())?;
        let file: VaultFile =
            serde_json::from_slice(&bytes).map_err(|_| "сейф повреждён".to_string())?;
        let salt: [u8; SALT_LEN] = B64
            .decode(&file.salt)
            .ok()
            .and_then(|v| v.try_into().ok())
            .ok_or("сейф повреждён")?;
        let nonce = B64.decode(&file.nonce).map_err(|_| "сейф повреждён")?;
        let data = B64.decode(&file.data).map_err(|_| "сейф повреждён")?;
        if nonce.len() != NONCE_LEN {
            return Err("сейф повреждён".into());
        }
        let key = derive_key(master, &salt)?;
        let mut plain = cipher(&key)?
            .decrypt(XNonce::from_slice(&nonce), data.as_ref())
            .map_err(|_| "неверный мастер-пароль".to_string())?;
        let contents: Contents = serde_json::from_slice(&plain).map_err(|_| "сейф повреждён")?;
        plain.zeroize();
        Ok(Self {
            path: path.to_path_buf(),
            salt,
            key,
            contents,
        })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.contents.entries
    }

    pub fn entry(&self, id: u64) -> Option<&Entry> {
        self.contents.entries.iter().find(|entry| entry.id == id)
    }

    pub fn has(&self, site: &str, login: &str) -> bool {
        self.contents
            .entries
            .iter()
            .any(|entry| entry.site == site && entry.login == login)
    }

    /// Ключ сейфа: нужен, чтобы запомнить его в защите Windows.
    pub fn key(&self) -> &[u8; 32] {
        &self.key
    }

    /// Открывает сейф по готовому ключу (авто-вход через защиту Windows,
    /// без мастер-пароля).
    pub fn unlock_with_key(path: &Path, key: &[u8; 32]) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|_| "сейф не найден".to_string())?;
        let file: VaultFile =
            serde_json::from_slice(&bytes).map_err(|_| "сейф повреждён".to_string())?;
        let salt: [u8; SALT_LEN] = B64
            .decode(&file.salt)
            .ok()
            .and_then(|v| v.try_into().ok())
            .ok_or("сейф повреждён")?;
        let nonce = B64.decode(&file.nonce).map_err(|_| "сейф повреждён")?;
        let data = B64.decode(&file.data).map_err(|_| "сейф повреждён")?;
        if nonce.len() != NONCE_LEN {
            return Err("сейф повреждён".into());
        }
        let mut plain = cipher(key)?
            .decrypt(XNonce::from_slice(&nonce), data.as_ref())
            .map_err(|_| "сохранённый ключ не подходит".to_string())?;
        let contents: Contents = serde_json::from_slice(&plain).map_err(|_| "сейф повреждён")?;
        plain.zeroize();
        Ok(Self {
            path: path.to_path_buf(),
            salt,
            key: *key,
            contents,
        })
    }

    /// Добавляет запись и сразу сохраняет сейф на диск.
    pub fn add(&mut self, site: &str, login: &str, password: &str, note: &str) -> Result<u64, String> {
        if site.trim().is_empty() {
            return Err("укажи сайт".into());
        }
        let id = self.contents.next_id.max(1);
        self.contents.next_id = id + 1;
        self.contents.entries.push(Entry {
            id,
            site: site.trim().to_string(),
            login: login.to_string(),
            password: password.to_string(),
            note: note.to_string(),
        });
        self.save()?;
        Ok(id)
    }

    pub fn remove(&mut self, id: u64) -> Result<bool, String> {
        let before = self.contents.entries.len();
        self.contents.entries.retain(|entry| entry.id != id);
        if self.contents.entries.len() == before {
            return Ok(false);
        }
        self.save()?;
        Ok(true)
    }

    fn save(&self) -> Result<(), String> {
        let mut plain =
            serde_json::to_vec(&self.contents).map_err(|_| "не удалось собрать данные")?;
        let nonce = random_bytes::<NONCE_LEN>();
        let data = cipher(&self.key)?
            .encrypt(XNonce::from_slice(&nonce), plain.as_ref())
            .map_err(|_| "не удалось зашифровать")?;
        plain.zeroize();
        let file = VaultFile {
            version: 1,
            salt: B64.encode(self.salt),
            nonce: B64.encode(nonce),
            data: B64.encode(&data),
        };
        let json = serde_json::to_vec(&file).map_err(|_| "не удалось записать сейф")?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|_| "нет папки для сейфа")?;
        }
        // атомарно: сначала временный файл, потом переименование
        let tmp = self.path.with_extension("bin.tmp");
        write_file(&tmp, &json)?;
        std::fs::rename(&tmp, &self.path).map_err(|_| "не удалось сохранить сейф".to_string())
    }
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|_| "не удалось сохранить сейф".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("ari-vault-test-{name}.bin"));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn roundtrip() {
        let path = temp_path("roundtrip");
        {
            let mut vault = Vault::create(&path, "мастер-пароль").unwrap();
            vault.add("example.com", "user", "секрет", "").unwrap();
        }
        let vault = Vault::unlock(&path, "мастер-пароль").unwrap();
        assert_eq!(vault.entries().len(), 1);
        assert_eq!(vault.entries()[0].password, "секрет");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn wrong_password_fails() {
        let path = temp_path("wrong");
        drop(Vault::create(&path, "правильный").unwrap());
        assert!(Vault::unlock(&path, "неправильный").is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn file_keeps_no_plaintext() {
        let path = temp_path("plain");
        let mut vault = Vault::create(&path, "мастер").unwrap();
        vault
            .add("example.com", "логин", "уникальный-пароль-123", "")
            .unwrap();
        let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).to_string();
        assert!(!text.contains("уникальный-пароль-123"));
        assert!(!text.contains("example.com"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn tampered_file_fails() {
        let path = temp_path("tamper");
        drop(Vault::create(&path, "мастер").unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        let file: VaultFile = serde_json::from_str(&text).unwrap();
        let mut data = B64.decode(&file.data).unwrap();
        data[0] ^= 0xff;
        let broken = VaultFile {
            version: file.version,
            salt: file.salt,
            nonce: file.nonce,
            data: B64.encode(data),
        };
        std::fs::write(&path, serde_json::to_vec(&broken).unwrap()).unwrap();
        assert!(Vault::unlock(&path, "мастер").is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn key_opens_vault() {
        let path = temp_path("key");
        let vault = Vault::create(&path, "мастер").unwrap();
        let key = *vault.key();
        drop(vault);
        let mut vault = Vault::unlock_with_key(&path, &key).unwrap();
        vault.add("example.com", "user", "secret", "").unwrap();
        let vault = Vault::unlock_with_key(&path, &key).unwrap();
        assert_eq!(vault.entries().len(), 1);
        let _ = std::fs::remove_file(&path);
    }

}
