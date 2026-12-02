use super::*;
use openssl::symm::{decrypt_aead, encrypt_aead, Cipher};
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

pub struct MasterKey([u8; 32]);

impl MasterKey {
    pub fn load_or_init(upload: &Path, has_credentials: bool) -> anyhow::Result<Self> {
        match env::var("PICCOVE_MASTER_KEY") {
            Ok(s) => return Self::from_hex(&s),
            Err(env::VarError::NotPresent) => (),
            Err(e) => return Err(e.into()),
        }
        let path = env::var_os("PICCOVE_MASTER_KEY_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                if upload.file_name().is_some_and(|n| n == "uploads") {
                    upload.parent().unwrap_or(upload).join("master.key")
                } else {
                    upload.join(".piccove.master.key")
                }
            });
        Self::from_file(&path, has_credentials)
    }
    pub fn from_hex(s: &str) -> anyhow::Result<Self> {
        let mut bytes = [0; 32];
        hex::decode_to_slice(s, &mut bytes)
            .map_err(|_| anyhow::anyhow!("PICCOVE_MASTER_KEY 必须是 64 位十六进制主密钥"))?;
        Ok(Self(bytes))
    }
    fn from_file(path: &Path, has_credentials: bool) -> anyhow::Result<Self> {
        match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
        {
            Ok(mut f) => {
                let m = f.metadata()?;
                anyhow::ensure!(
                    m.is_file() && m.permissions().mode() & 0o077 == 0 && m.len() == 32,
                    "主密钥文件无效，请检查长度和 0600 权限"
                );
                let mut bytes = [0; 32];
                f.read_exact(&mut bytes)?;
                Ok(Self(bytes))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                anyhow::ensure!(!has_credentials, "已保存存储凭据，请从备份恢复主密钥");
                let parent = path.parent().context("主密钥路径缺少父目录")?;
                let mut bytes = [0; 32];
                openssl::rand::rand_bytes(&mut bytes)?;
                let mut f = tempfile::NamedTempFile::new_in(parent)?;
                f.write_all(&bytes)?;
                f.as_file().sync_all()?;
                f.persist_noclobber(path)?;
                std::fs::File::open(parent)?.sync_all()?;
                Ok(Self(bytes))
            }
            Err(e) => Err(e.into()),
        }
    }
    fn aad(id: Uuid, kind: StorageKind) -> String {
        format!("piccove-storage-v1:{id}:{}", kind.as_str())
    }
    pub fn encrypt(
        &self,
        id: Uuid,
        kind: StorageKind,
        value: &serde_json::Value,
    ) -> ApiResult<Vec<u8>> {
        let mut nonce = [0; 12];
        openssl::rand::rand_bytes(&mut nonce).map_err(internal)?;
        let mut tag = [0; 16];
        let encrypted = encrypt_aead(
            Cipher::aes_256_gcm(),
            &self.0,
            Some(&nonce),
            Self::aad(id, kind).as_bytes(),
            &serde_json::to_vec(value).map_err(internal)?,
            &mut tag,
        )
        .map_err(internal)?;
        let mut out = vec![1];
        out.extend(nonce);
        out.extend(tag);
        out.extend(encrypted);
        Ok(out)
    }
    pub fn decrypt(
        &self,
        id: Uuid,
        kind: StorageKind,
        data: &[u8],
    ) -> ApiResult<serde_json::Value> {
        if data.len() < 29 || data[0] != 1 {
            return Err(bad("存储凭据格式无效"));
        }
        let plain = decrypt_aead(
            Cipher::aes_256_gcm(),
            &self.0,
            Some(&data[1..13]),
            Self::aad(id, kind).as_bytes(),
            &data[29..],
            &data[13..29],
        )
        .map_err(|_| bad("存储凭据解密失败，请核对主密钥与存储实例"))?;
        serde_json::from_slice(&plain).map_err(|_| bad("存储凭据内容无效"))
    }
}
pub(super) fn sensitive_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "access_token"
            | "refresh_token"
            | "x-amz-signature"
            | "x-amz-credential"
            | "sign"
            | "token"
            | "password"
            | "secret_access_key"
            | "client_secret"
            | "secret_key"
            | "session_token"
            | "x-amz-security-token"
            | "api_key"
            | "private_key"
            | "passphrase"
            | "bearer_token"
    )
}
pub fn redact_secrets(msg: &str) -> String {
    let mut out = String::with_capacity(msg.len());
    let mut rest = msg;
    while let Some(i) = rest.find("://") {
        let start = rest[..i]
            .rfind(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '-' | '.'))
            .map_or(0, |n| n + rest[n..].chars().next().unwrap().len_utf8());
        let end = rest[i + 3..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']'))
            .map_or(rest.len(), |n| i + 3 + n);
        out.push_str(&rest[..start]);
        let raw = &rest[start..end];
        if let Ok(mut u) = url::Url::parse(raw) {
            let pairs: Vec<_> = u
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            let password = u.password().is_some();
            let secret_query = pairs.iter().any(|(k, _)| sensitive_name(k));
            if password {
                u.set_password(Some("REDACTED"))
                    .expect("URL with password has an authority");
            }
            if secret_query {
                let mut query = u.query_pairs_mut();
                query.clear();
                for (k, v) in &pairs {
                    query.append_pair(k, if sensitive_name(k) { "REDACTED" } else { v });
                }
            }
            out.push_str(if password || secret_query {
                u.as_str()
            } else {
                raw
            });
        } else {
            out.push_str("[无效 URL 已隐藏]");
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn key_is_private_persistent_and_authenticated() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("master.key");
        assert!(MasterKey::from_file(&path, true).is_err());
        assert!(!path.exists());
        let key = MasterKey::from_file(&path, false).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let id = Uuid::new_v4();
        let val = serde_json::json!({"password":"test"});
        let mut cipher = key.encrypt(id, StorageKind::S3, &val).unwrap();
        assert_eq!(
            MasterKey::from_file(&path, true)
                .unwrap()
                .decrypt(id, StorageKind::S3, &cipher)
                .unwrap(),
            val
        );
        assert!(key.decrypt(id, StorageKind::Ftp, &cipher).is_err());
        assert!(key
            .decrypt(Uuid::new_v4(), StorageKind::S3, &cipher)
            .is_err());
        cipher[15] ^= 1;
        assert!(key.decrypt(id, StorageKind::S3, &cipher).is_err());
        let msg = redact_secrets(
            "错误 https://u:hunter2@host/p?x=2&X-Amz-Signature=signed&access_token=secret 结束",
        );
        assert!(
            msg.contains("x=2")
                && !["hunter2", "signed", "secret"]
                    .iter()
                    .any(|x| msg.contains(x))
        );
    }
}
