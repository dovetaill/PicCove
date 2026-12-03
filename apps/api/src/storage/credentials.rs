use anyhow::{bail, Context, Result};
use openssl::symm::{decrypt_aead, Cipher};
use uuid::Uuid;

pub fn aad(id: Uuid, kind: &str) -> String {
    format!("piccove-storage-v1:{id}:{kind}")
}

pub fn decrypt(key: &[u8; 32], id: Uuid, kind: &str, data: &[u8]) -> Result<serde_json::Value> {
    if data.len() < 29 || data[0] != 1 {
        bail!("存储凭据格式无效");
    }
    let plain = decrypt_aead(
        Cipher::aes_256_gcm(),
        key,
        Some(&data[1..13]),
        aad(id, kind).as_bytes(),
        &data[29..],
        &data[13..29],
    )
    .context("存储凭据解密失败，请核对主密钥与存储实例")?;
    serde_json::from_slice(&plain).context("存储凭据内容无效")
}
