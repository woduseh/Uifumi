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

use thiserror::Error;

#[derive(Debug, Error)]
pub enum UifumiError {
    #[error("입출력 오류: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON 처리 오류: {0}")]
    Json(#[from] serde_json::Error),
    #[error("YAML 처리 오류: {0}")]
    Yaml(#[from] serde_yml::Error),
    #[error("ZIP 처리 오류: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("포맷 오류: {0}")]
    Format(String),
    #[error("암호화 오류: {0}")]
    Crypto(String),
    #[error("이미지 처리 오류: {0}")]
    Image(String),
}

pub type Result<T> = std::result::Result<T, UifumiError>;
