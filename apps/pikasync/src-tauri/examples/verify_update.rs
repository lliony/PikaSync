// 使用与客户端相同的验签库，发布前核对实际安装包和签名绑定版本。
use anyhow::{Context, Result, ensure};
use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;
use std::{fs, io, path::PathBuf};

#[derive(Deserialize)]
struct Batch {
    key: String,
    version: String,
    files: Vec<Artifact>,
}

#[derive(Deserialize)]
struct Artifact {
    file: PathBuf,
    signature: String,
}

fn main() -> Result<()> {
    let batch: Batch = serde_json::from_reader(io::stdin())?;
    verify(batch)
}

fn verify(batch: Batch) -> Result<()> {
    let key = PublicKey::decode(&batch.key)?;
    ensure!(!batch.files.is_empty(), "没有待验签的更新包");
    for artifact in batch.files {
        let sig = Signature::decode(&artifact.signature)?;
        key.verify(&fs::read(&artifact.file)?, &sig, true)
            .with_context(|| format!("更新包验签失败 {}", artifact.file.display()))?;
        let versions: Vec<_> = sig
            .trusted_comment()
            .split('\t')
            .filter_map(|field| field.strip_prefix("version:"))
            .collect();
        ensure!(versions == [batch.version.as_str()], "签名版本不匹配");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // 临时测试密钥签出的固定样本，仅保存公钥和签名。
    #[test]
    fn rejects_modified_bytes_and_wrong_version_then_allows_retry() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let batch = |version: &str| Batch {
            key: r#"untrusted comment: minisign public key: 34E459D14BC8CC66
RWRmzMhL0VnkNErkF4eoKONKS52dTVdLBM3iB7I0bgq9eNyagvJl/z3e
"#
            .into(),
            version: version.into(),
            files: vec![Artifact {
                file: file.path().into(),
                signature: "untrusted comment: signature from tauri secret key
RURmzMhL0VnkNPv0ykBdOwJkgI1B7VUo6tI+ew4ZGzX4L47x/C6BVZohOdBlRkxuOPpnPXyO2u1cGm1YR44KVRq3uP41ExlOGgs=
trusted comment: timestamp:1797866993\tfile:sample\tversion:1.2.3
RntdcGiXqXjLUusRD28QRvZZ0Q6TEot00tzdQu6MnZdsVhwPj5CD6GHv7d6OgbAu3HMAx6PYmIn2tJLoNqQMBQ==
"
                .into(),
            }],
        };
        fs::write(file.path(), b"changed")?;
        assert!(verify(batch("1.2.3")).is_err());
        fs::write(file.path(), b"PikaSync release verification fixture\n")?;
        assert!(verify(batch("1.2.4")).is_err());
        verify(batch("1.2.3"))
    }
}
