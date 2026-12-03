use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::Path,
};

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    pub target: String,
    pub commit: String,
    pub dirty: bool,
    #[serde(default)]
    pub files: BTreeMap<String, String>,
}

pub fn digest(path: &Path) -> Result<String> {
    digest_reader(File::open(path)?)
}

pub fn digest_reader(mut reader: impl Read) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut reader, &mut hash)?;
    Ok(hex::encode(hash.finalize()))
}

pub fn manager_name(root: &Path) -> String {
    if root == Path::new("/opt/piccove") {
        "piccove-web-manager".into()
    } else {
        format!(
            "piccove-web-manager-{:x}",
            Sha256::digest(root.as_os_str().as_encoded_bytes())
        )
    }
}
