use crate::{rpack, Result, UifumiError};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

// RisuAI .risum binary framing:
// [0x6F, 0x00] + u32_le(len) + rpack(json) + repeat([0x01] + u32_le(len) + rpack(asset)) + [0x00]
const RISUM_MAGIC: u8 = 0x6F;
const MAX_RISUM_JSON_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct RisumArchive {
    pub module_json: Value,
    pub assets: Vec<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct RisumFileLayout {
    pub module_json: Value,
    pub asset_spans: Vec<(u64, u32)>,
}

pub fn parse_risum(buf: &[u8]) -> Result<RisumArchive> {
    if buf.len() < 6 {
        return Err(UifumiError::Format("RISUM 데이터가 너무 짧습니다.".into()));
    }
    if buf[0] != RISUM_MAGIC {
        return Err(UifumiError::Format(format!(
            "유효하지 않은 RISUM 매직 바이트입니다: 0x{:02X}",
            buf[0]
        )));
    }
    if buf[1] != 0x00 {
        return Err(UifumiError::Format(format!(
            "지원하지 않는 RISUM 헤더 버전 바이트입니다: 0x{:02X}",
            buf[1]
        )));
    }

    let mut offset = 2;
    let main_len = u32::from_le_bytes(
        buf[offset..offset + 4]
            .try_into()
            .map_err(|_| UifumiError::Format("RISUM 본문 길이를 읽을 수 없습니다.".into()))?,
    ) as usize;
    if (main_len as u64) > MAX_RISUM_JSON_BYTES {
        return Err(UifumiError::Format(
            "RISUM 본문 크기가 허용 한도(128 MiB)를 초과합니다.".into(),
        ));
    }
    offset += 4;

    let main_end = offset
        .checked_add(main_len)
        .filter(|&end| end <= buf.len())
        .ok_or_else(|| UifumiError::Format("RISUM 본문 길이가 파일 크기를 초과합니다.".into()))?;

    let decoded_main = rpack::decode(&buf[offset..main_end]);
    offset = main_end;
    let module_json: Value = serde_json::from_slice(&decoded_main)?;

    let mut assets = Vec::new();
    while offset < buf.len() {
        let marker = buf[offset];
        offset += 1;
        if marker == 0x00 {
            break;
        }
        if marker != 0x01 {
            return Err(UifumiError::Format(format!(
                "예상치 못한 RISUM 에셋 마커입니다: 0x{:02X}",
                marker
            )));
        }
        if offset + 4 > buf.len() {
            return Err(UifumiError::Format(
                "RISUM 에셋 길이 헤더가 손상되었습니다.".into(),
            ));
        }
        let asset_len = u32::from_le_bytes(
            buf[offset..offset + 4]
                .try_into()
                .map_err(|_| UifumiError::Format("RISUM 에셋 길이를 읽을 수 없습니다.".into()))?,
        ) as usize;
        offset += 4;
        let asset_end = offset
            .checked_add(asset_len)
            .filter(|&end| end <= buf.len())
            .ok_or_else(|| {
                UifumiError::Format("RISUM 에셋 데이터가 파일 크기를 초과합니다.".into())
            })?;
        assets.push(rpack::decode(&buf[offset..asset_end]));
        offset = asset_end;
    }

    Ok(RisumArchive {
        module_json,
        assets,
    })
}

pub fn build_risum(module_json: &Value, assets: &[Vec<u8>]) -> Result<Vec<u8>> {
    let json_bytes = serde_json::to_vec(module_json)?;
    let main_len = u32::try_from(json_bytes.len())
        .map_err(|_| UifumiError::Format("RISUM 본문 크기가 4GB 제한을 초과합니다.".into()))?;

    let total_len = 2
        + 4
        + json_bytes.len()
        + assets.iter().map(|a| 1 + 4 + a.len()).sum::<usize>()
        + 1;

    let mut out = Vec::with_capacity(total_len);
    out.push(RISUM_MAGIC);
    out.push(0x00);
    out.extend_from_slice(&main_len.to_le_bytes());
    rpack::encode_into(&json_bytes, &mut out);

    for asset in assets {
        let asset_len = u32::try_from(asset.len())
            .map_err(|_| UifumiError::Format("RISUM 에셋 크기가 4GB 제한을 초과합니다.".into()))?;
        out.push(0x01);
        out.extend_from_slice(&asset_len.to_le_bytes());
        rpack::encode_into(asset, &mut out);
    }

    out.push(0x00);
    Ok(out)
}

pub fn inspect_risum_file(path: &Path) -> Result<RisumFileLayout> {
    let file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < 6 {
        return Err(UifumiError::Format("RISUM 데이터가 너무 짧습니다.".into()));
    }
    let mut reader = BufReader::new(file);
    let mut header = [0u8; 6];
    reader.read_exact(&mut header)?;
    if header[0] != RISUM_MAGIC {
        return Err(UifumiError::Format(format!(
            "유효하지 않은 RISUM 매직 바이트입니다: 0x{:02X}",
            header[0]
        )));
    }
    if header[1] != 0x00 {
        return Err(UifumiError::Format(format!(
            "지원하지 않는 RISUM 헤더 버전 바이트입니다: 0x{:02X}",
            header[1]
        )));
    }

    let main_len = u32::from_le_bytes([header[2], header[3], header[4], header[5]]) as u64;
    if main_len > MAX_RISUM_JSON_BYTES {
        return Err(UifumiError::Format(
            "RISUM 본문 크기가 허용 한도(128 MiB)를 초과합니다.".into(),
        ));
    }
    let main_end = 6u64
        .checked_add(main_len)
        .filter(|&end| end <= file_len)
        .ok_or_else(|| UifumiError::Format("RISUM 본문 길이가 파일 크기를 초과합니다.".into()))?;

    let mut main_buf = vec![0u8; main_len as usize];
    reader.read_exact(&mut main_buf)?;
    rpack::decode_in_place(&mut main_buf);
    let module_json: Value = serde_json::from_slice(&main_buf)?;

    let mut offset = main_end;
    let mut asset_spans = Vec::new();
    while offset < file_len {
        let mut marker = [0u8; 1];
        reader.read_exact(&mut marker)?;
        offset += 1;
        if marker[0] == 0x00 {
            break;
        }
        if marker[0] != 0x01 {
            return Err(UifumiError::Format(format!(
                "예상치 못한 RISUM 에셋 마커입니다: 0x{:02X}",
                marker[0]
            )));
        }
        if offset + 4 > file_len {
            return Err(UifumiError::Format(
                "RISUM 에셋 길이 헤더가 손상되었습니다.".into(),
            ));
        }
        let mut len_bytes = [0u8; 4];
        reader.read_exact(&mut len_bytes)?;
        offset += 4;
        let asset_len = u32::from_le_bytes(len_bytes);
        let asset_end = offset
            .checked_add(asset_len as u64)
            .filter(|&end| end <= file_len)
            .ok_or_else(|| {
                UifumiError::Format("RISUM 에셋 데이터가 파일 크기를 초과합니다.".into())
            })?;
        asset_spans.push((offset, asset_len));
        reader.seek(SeekFrom::Start(asset_end))?;
        offset = asset_end;
    }

    Ok(RisumFileLayout {
        module_json,
        asset_spans,
    })
}

pub fn peek_risum_asset_magic(src_path: &Path, offset: u64, len: u32) -> Result<[u8; 16]> {
    let mut file = File::open(src_path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut head = [0u8; 16];
    let n = (len as usize).min(head.len());
    file.read_exact(&mut head[..n])?;
    rpack::decode_in_place(&mut head[..n]);
    Ok(head)
}

pub fn extract_risum_asset_streaming(
    src_path: &Path,
    offset: u64,
    len: u32,
    dst_path: &Path,
) -> Result<String> {
    let mut src = File::open(src_path)?;
    src.seek(SeekFrom::Start(offset))?;
    let mut limited = src.take(len as u64);

    if let Some(parent) = dst_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let parent = dst_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::Builder::new()
        .prefix(".uifumi-")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    let mut total_read: u64 = 0;
    {
        let mut writer = BufWriter::with_capacity(64 * 1024, tmp.as_file());
        loop {
            let n = limited.read(&mut buf)?;
            if n == 0 {
                break;
            }
            rpack::decode_in_place(&mut buf[..n]);
            hasher.update(&buf[..n]);
            writer.write_all(&buf[..n])?;
            total_read += n as u64;
        }
        writer.flush()?;
    }
    if total_read != len as u64 {
        return Err(UifumiError::Format(format!(
            "RISUM 에셋 데이터가 예상 길이({len} B)보다 짧습니다({total_read} B)."
        )));
    }
    tmp.persist(dst_path).map_err(|e| e.error)?;

    Ok(format!("{:x}", hasher.finalize()))
}

pub fn build_risum_streaming_to_writer<W: Write>(
    module_json: &Value,
    asset_paths: &[PathBuf],
    writer: W,
) -> Result<u64> {
    let mut out = BufWriter::with_capacity(64 * 1024, writer);
    let mut json_bytes = serde_json::to_vec(module_json)?;
    let main_len = u32::try_from(json_bytes.len())
        .map_err(|_| UifumiError::Format("RISUM 본문 크기가 4GB 제한을 초과합니다.".into()))?;

    out.write_all(&[RISUM_MAGIC, 0x00])?;
    out.write_all(&main_len.to_le_bytes())?;
    rpack::encode_in_place(&mut json_bytes);
    out.write_all(&json_bytes)?;
    let mut written = 6u64 + json_bytes.len() as u64;

    for path in asset_paths {
        let mut file = File::open(path)?;
        let expected_len = file.metadata()?.len();
        let asset_len = u32::try_from(expected_len)
            .map_err(|_| UifumiError::Format("RISUM 에셋 크기가 4GB 제한을 초과합니다.".into()))?;
        out.write_all(&[0x01])?;
        out.write_all(&asset_len.to_le_bytes())?;
        let copied = rpack::copy_encoded(&mut file, &mut out)?;
        if copied != expected_len {
            return Err(UifumiError::Format(format!(
                "RISUM 에셋 스트리밍 중 파일 크기가 변경되었습니다: {}",
                path.display()
            )));
        }
        written += 5 + copied;
    }

    out.write_all(&[0x00])?;
    out.flush()?;
    Ok(written + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn risum_roundtrip() {
        let doc = json!({
            "type": "risuModule",
            "module": {
                "name": "테스트 모듈",
                "description": "설명",
                "id": "mod-1",
                "lorebook": [],
                "regex": [],
                "trigger": [],
                "assets": [["hero", "", "png"]]
            }
        });
        let raw_assets = vec![vec![0x89, 0x50, 0x4E, 0x47, 1, 2, 3]];
        let bytes = build_risum(&doc, &raw_assets).unwrap();
        let parsed = parse_risum(&bytes).unwrap();
        assert_eq!(parsed.module_json, doc);
        assert_eq!(parsed.assets, raw_assets);
    }
}
