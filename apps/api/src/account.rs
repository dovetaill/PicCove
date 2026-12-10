use anyhow::{anyhow, ensure, Result};
use argon2::{
    password_hash::{rand_core::OsRng, Error, PasswordHash, SaltString},
    Argon2, PasswordHasher, PasswordVerifier,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const IMAGES_UPLOAD: &str = "images:upload";
pub const IMAGES_READ: &str = "images:read";
pub const IMAGES_TRASH: &str = "images:trash";
pub const ALBUMS_READ: &str = "albums:read";
pub const ALBUMS_CREATE: &str = "albums:create";
pub const TOKEN_SCOPES: [&str; 5] = [
    IMAGES_UPLOAD,
    IMAGES_READ,
    IMAGES_TRASH,
    ALBUMS_READ,
    ALBUMS_CREATE,
];
pub const TOKEN_PREFIX: &str = "pcv_";
pub const TOKEN_UPLOAD_RATE: i32 = 300;
pub const MAX_API_TOKENS: i64 = 50;

fn prefix_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

fn legacy_root(root: &str) -> bool {
    !root.is_empty()
        && root.bytes().all(prefix_char)
        && ![
            "api",
            "app",
            "assets",
            "i",
            "s",
            "auth",
            "login",
            "register",
            "favicon.svg",
            "manifest.webmanifest",
        ]
        .iter()
        .any(|reserved| root.eq_ignore_ascii_case(reserved))
}

pub fn validate_legacy_key(raw: &str) -> Result<&str, &'static str> {
    let valid = raw.split_once('/').is_some_and(|(root, path)| {
        legacy_root(root)
            && path.rsplit_once('.').is_some_and(|(stem, ext)| {
                !stem.is_empty()
                    && stem
                        .bytes()
                        .all(|b| prefix_char(b) || matches!(b, b'.' | b'/'))
                    && !ext.is_empty()
                    && ext.bytes().all(|b| b.is_ascii_alphanumeric())
            })
    });
    if valid
        && (3..=255).contains(&raw.len())
        && !raw.contains("..")
        && !raw.contains("//")
        && !raw.contains("/.")
        && !raw.contains("./")
    {
        Ok(raw)
    } else {
        Err("原路径须为非保留前缀下带扩展名的 ASCII 相对路径，最长 255 字节，不可含空段、点段或连续点")
    }
}

pub fn normalize_legacy_prefix(raw: &str) -> Result<String, &'static str> {
    let prefix = raw.trim_matches('/');
    let mut parts = prefix.split('/');
    if prefix.len() <= 120
        && parts.next().is_some_and(legacy_root)
        && parts.all(|s| !s.is_empty() && s.bytes().all(prefix_char))
    {
        Ok(prefix.to_owned())
    } else {
        Err("原路径前缀最长 120 字节，各段仅允许字母、数字、下划线和连字符，并须避开站点保留名称")
    }
}

pub fn token_name(name: &str) -> Result<&str, &'static str> {
    let name = name.trim();
    if (1..=80).contains(&name.chars().count()) {
        Ok(name)
    } else {
        Err("令牌名称须为 1–80 字符")
    }
}

pub fn token_expiry_days(days: i32) -> Result<i32, &'static str> {
    if (1..=3650).contains(&days) {
        Ok(days)
    } else {
        Err("令牌有效期须为 1–3650 天")
    }
}

pub fn token_hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

pub fn random_hex<const N: usize>() -> Result<String, openssl::error::ErrorStack> {
    let mut bytes = [0; N];
    openssl::rand::rand_bytes(&mut bytes)?;
    Ok(hex::encode(bytes))
}

pub fn generate_api_token() -> Result<(String, String, String), openssl::error::ErrorStack> {
    let token = format!("{TOKEN_PREFIX}{}", random_hex::<32>()?);
    let prefix = token[..12].to_owned();
    let hash = token_hash(&token);
    Ok((token, prefix, hash))
}

pub fn valid_username(username: &str) -> bool {
    (3..=32).contains(&username.len())
        && username
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

pub fn valid_password(password: &str) -> bool {
    (12..=128).contains(&password.len())
}

pub fn hash_password_raw(password: &str) -> Result<String> {
    Argon2::default()
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|hash| hash.to_string())
        .map_err(|e| anyhow!("生成密码哈希失败：{e}"))
}

pub fn hash_account_password(password: &str) -> Result<String> {
    ensure!(valid_password(password), "密码须为 12–128 字节");
    hash_password_raw(password)
}

pub fn verify_password_raw(password: &str, hash: &str) -> Result<bool> {
    let hash = PasswordHash::new(hash).map_err(|e| anyhow!("密码哈希格式无效：{e}"))?;
    ensure!(
        hash.salt.is_some() && hash.hash.is_some(),
        "密码哈希缺少盐或摘要"
    );
    match Argon2::default().verify_password(password.as_bytes(), &hash) {
        Ok(()) => Ok(true),
        Err(Error::Password) => Ok(false),
        Err(e) => Err(anyhow!("验证密码哈希失败：{e}")),
    }
}

const PASSWORD_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";

pub fn generate_password() -> Result<String> {
    let mut password = String::with_capacity(24);
    let limit = 256 / PASSWORD_ALPHABET.len() * PASSWORD_ALPHABET.len();
    while password.len() < 24 {
        let mut bytes = [0; 32];
        openssl::rand::rand_bytes(&mut bytes)?;
        for byte in bytes.map(usize::from) {
            if byte < limit {
                password.push(char::from(
                    PASSWORD_ALPHABET[byte % PASSWORD_ALPHABET.len()],
                ));
                if password.len() == 24 {
                    break;
                }
            }
        }
    }
    Ok(password)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    X86_64,
    Aarch64,
}

impl Arch {
    pub const ALL: [Self; 2] = [Self::X86_64, Self::Aarch64];

    pub fn from_uname_or_rust(s: &str) -> Option<Self> {
        match s {
            "x86_64" => Some(Self::X86_64),
            "aarch64" | "arm64" => Some(Self::Aarch64),
            _ => None,
        }
    }
    pub fn current() -> Option<Self> {
        Self::from_uname_or_rust(std::env::consts::ARCH)
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }
    pub fn musl_target(&self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64-unknown-linux-musl",
            Self::Aarch64 => "aarch64-unknown-linux-musl",
        }
    }
    pub fn archive_name(&self, version: &str) -> String {
        format!("piccove-v{version}-linux-{}.tar.gz", self.as_str())
    }
    pub fn cli_asset(&self) -> &'static str {
        match self {
            Self::X86_64 => "piccovectl-linux-x86_64",
            Self::Aarch64 => "piccovectl-linux-aarch64",
        }
    }
}

pub fn master_key_path(upload_dir: &Path, explicit_file: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit_file.filter(|p| !p.as_os_str().is_empty()) {
        path.to_owned()
    } else if upload_dir.ends_with("uploads") {
        upload_dir.parent().unwrap_or(upload_dir).join("master.key")
    } else {
        upload_dir.join(".piccove.master.key")
    }
}

pub const CLEAR_TOTP: &str = "totp_secret=NULL, totp_pending=NULL, totp_pending_until=NULL,
    totp_last_step=-1, totp_recovery_hashes='[]'::jsonb";

pub fn parse_version(value: &str) -> Option<(u64, u64, u64)> {
    let parts: Vec<_> = value
        .strip_prefix('v')
        .unwrap_or(value)
        .split('.')
        .collect();
    if parts.len() != 3
        || parts.iter().any(|p| {
            p.is_empty()
                || !p.bytes().all(|b| b.is_ascii_digit())
                || (p.len() > 1 && p.starts_with('0'))
        })
    {
        return None;
    }
    Some((
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_paths_and_prefix_boundaries() {
        for key in [
            "thumb/thunm_90246.jpg",
            "old-covers/2025/NC_old.2.PNG",
            "_/a.1",
        ] {
            assert_eq!(validate_legacy_key(key), Ok(key));
        }
        for key in [
            "/thumb/a.jpg",
            "thumb/.jpg",
            "t/dir/.jpg",
            "t/.hidden/a.jpg",
            "t/dir./a.jpg",
            "thumb/a.",
            "thumb/a",
            "thumb/./a.jpg",
            "thumb/a..b.jpg",
            "thumb//a.jpg",
            "thumb/../a.jpg",
            "thumb/a.jpg\n",
            "thumb/a%2fb.jpg",
            "图/a.jpg",
        ] {
            assert!(validate_legacy_key(key).is_err(), "{key:?}");
        }
        for root in [
            "Api",
            "APP",
            "aSseTs",
            "I",
            "s",
            "Auth",
            "Login",
            "register",
            "favicon.svg",
            "manifest.webmanifest",
        ] {
            assert!(validate_legacy_key(&format!("{root}/a.jpg")).is_err());
            assert!(normalize_legacy_prefix(&format!("/{root}/2025/")).is_err());
        }
        let limit = format!("t/{}.jpg", "a".repeat(249));
        assert_eq!(validate_legacy_key(&limit), Ok(limit.as_str()));
        assert!(validate_legacy_key(&format!("{limit}x")).is_err());
        assert_eq!(
            normalize_legacy_prefix("//thumb/2025/"),
            Ok("thumb/2025".into())
        );
        assert!(normalize_legacy_prefix(&"a".repeat(120)).is_ok());
        for prefix in ["", "///", "a//b", "a/.", "a/b.c", "b/ c", &"a".repeat(121)] {
            assert!(normalize_legacy_prefix(prefix).is_err(), "{prefix}");
        }
    }

    #[test]
    fn issued_api_token_matches_the_bearer_and_storage_contract() {
        let (raw, prefix, hash) = generate_api_token().unwrap();
        let secret = raw.strip_prefix("pcv_").unwrap();
        assert_eq!(secret.len(), 64);
        assert!(secret
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(prefix, raw[..12]);
        assert_eq!(hash, hex::encode(Sha256::digest(raw.as_bytes())));
        assert_eq!(token_name("  旅行 🏝️  "), Ok("旅行 🏝️"));
    }

    #[test]
    fn account_passwords_and_short_share_codes_use_the_same_phc_format() {
        assert!(!valid_password(&"a".repeat(11)));
        assert!(valid_password(&"密".repeat(4)));
        assert!(valid_password(&"é".repeat(64)));
        assert!(!valid_password(&format!("{}x", "é".repeat(64))));
        assert_eq!(
            hash_account_password("1234").unwrap_err().to_string(),
            "密码须为 12–128 字节"
        );
        let password = generate_password().unwrap();
        assert_eq!(password.len(), 24);
        assert!(password.bytes().all(|b| PASSWORD_ALPHABET.contains(&b)));
        assert_ne!(generate_password().unwrap(), password);
        let hash = hash_account_password(&password).unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password_raw(&password, &hash).unwrap());
        assert!(!verify_password_raw("wrong", &hash).unwrap());
        let code = hash_password_raw("1234").unwrap();
        assert!(verify_password_raw("1234", &code).unwrap());
        for invalid in ["broken", "$argon2id", "$argon2id$v=19$m=19456,t=2,p=1"] {
            assert!(verify_password_raw("1234", invalid).is_err());
        }
    }

    #[test]
    fn architecture_names_match_release_assets() {
        for (alias, arch, name, target, cli) in [
            (
                "x86_64",
                Arch::X86_64,
                "x86_64",
                "x86_64-unknown-linux-musl",
                "piccovectl-linux-x86_64",
            ),
            (
                "aarch64",
                Arch::Aarch64,
                "aarch64",
                "aarch64-unknown-linux-musl",
                "piccovectl-linux-aarch64",
            ),
            (
                "arm64",
                Arch::Aarch64,
                "aarch64",
                "aarch64-unknown-linux-musl",
                "piccovectl-linux-aarch64",
            ),
        ] {
            assert_eq!(Arch::from_uname_or_rust(alias), Some(arch));
            assert_eq!(arch.as_str(), name);
            assert_eq!(arch.musl_target(), target);
            assert_eq!(arch.cli_asset(), cli);
            assert_eq!(
                arch.archive_name("0.8.0"),
                format!("piccove-v0.8.0-linux-{name}.tar.gz")
            );
        }
        assert_eq!(Arch::from_uname_or_rust("i686"), None);
        assert_eq!(
            Arch::current(),
            Arch::from_uname_or_rust(std::env::consts::ARCH)
        );
    }

    #[test]
    fn key_path_honors_nonempty_overrides_and_upload_directory() {
        for (dir, file, expected) in [
            ("/data/uploads", None, "/data/master.key"),
            ("uploads", None, "master.key"),
            ("/pictures", Some(""), "/pictures/.piccove.master.key"),
            ("/pictures/uploads", Some("/keys/pic.key"), "/keys/pic.key"),
        ] {
            assert_eq!(
                master_key_path(Path::new(dir), file.map(Path::new)),
                Path::new(expected)
            );
        }
    }
}
