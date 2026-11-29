pub mod assets;
pub mod cbs;
pub mod codec_charx;
pub mod codec_risum;
pub mod codec_risup;
pub mod danbooru;
pub mod diagnose;
pub mod diff;
pub mod doctor;
pub mod frontmatter;
pub mod lua_analysis;
pub mod lua_eval;
pub mod refactor;
pub mod rpack;
pub mod sections;
pub mod session;
pub mod simulate;
pub mod uimori;
pub mod workspace;

#[cfg(test)]
mod ts_contract;

use sha2::{Digest, Sha256};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum UifumiError {
    #[error("입출력 오류: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON 처리 오류: {0}")]
    Json(#[from] serde_json::Error),
    #[error("YAML 처리 오류: {0}")]
    Yaml(String),
    #[error("ZIP 처리 오류: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("포맷 오류: {0}")]
    Format(String),
    #[error("암호화 오류: {0}")]
    Crypto(String),
    #[error("이미지 처리 오류: {0}")]
    Image(String),
}

impl From<serde_saphyr::Error> for UifumiError {
    fn from(err: serde_saphyr::Error) -> Self {
        Self::Yaml(err.to_string())
    }
}

impl From<serde_saphyr::SerializeError> for UifumiError {
    fn from(err: serde_saphyr::SerializeError) -> Self {
        Self::Yaml(err.to_string())
    }
}

pub type Result<T> = std::result::Result<T, UifumiError>;

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}
