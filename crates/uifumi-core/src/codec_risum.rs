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
    let layout = inspect_risum_reader(std::io::Cursor::new(buf))?;
    let mut assets = Vec::with_capacity(layout.asset_spans.len());
    for (offset, len) in layout.asset_spans {
        let start = offset as usize;
        let end = start + (len as usize);
        assets.push(rpack::decode(&buf[start..end]));
    }
    Ok(RisumArchive {
        module_json: layout.module_json,
        assets,
    })
}

pub fn build_risum(module_json: &Value, assets: &[Vec<u8>]) -> Result<Vec<u8>> {
    let mut out = encode_risum_header(module_json)?;
    out.reserve_exact(1 + assets.iter().map(|a| a.len() + 5).sum::<usize>());
    write_risum_payloads(assets.iter().map(Ok), &mut out)?;
    Ok(out)
}

// The same framing is used for a standalone file and the module inside a
// CHARX. Embedded blobs can be decoded from the sidecar one at a time.
pub(crate) fn write_risum_bytes(
    module_json: &Value,
    assets: impl IntoIterator<Item = Result<impl AsRef<[u8]>>>,
    mut out: impl Write,
) -> Result<()> {
    let mut header = encode_risum_header(module_json)?;
    let mut assets = assets.into_iter().peekable();
    // A metadata-only module used to be written in one call. Splitting that
    // write can change the DEFLATE stream and hence the published ZIP digest.
    if assets.peek().is_none() {
        header.push(0);
        out.write_all(&header)?;
        return Ok(());
    }
    out.write_all(&header)?;
    drop(header);
    write_risum_payloads(assets, out)
}

fn write_risum_payloads(
    assets: impl IntoIterator<Item = Result<impl AsRef<[u8]>>>,
    mut out: impl Write,
) -> Result<()> {
    for data in assets {
        let data = data?;
        let mut bytes = data.as_ref();
        write_asset_header(bytes.len() as u64, &mut out)?;
        rpack::copy_encoded(&mut bytes, &mut out)?;
    }
    out.write_all(&[0])?;
    Ok(())
}

fn write_asset_header(len: u64, mut out: impl Write) -> Result<()> {
    let len = u32::try_from(len)
        .map_err(|_| UifumiError::Format("RISUM 에셋 크기가 4GB 제한을 초과합니다.".into()))?;
    out.write_all(&[0x01])?;
    out.write_all(&len.to_le_bytes())?;
    Ok(())
}

pub(crate) fn inspect_risum_reader(mut reader: impl Read + Seek) -> Result<RisumFileLayout> {
    let total_len = reader.seek(SeekFrom::End(0))?;
    reader.rewind()?;
    if total_len < 6 {
        return Err(UifumiError::Format("RISUM 데이터가 너무 짧습니다.".into()));
    }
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
        .filter(|&end| end <= total_len)
        .ok_or_else(|| UifumiError::Format("RISUM 본문 길이가 파일 크기를 초과합니다.".into()))?;

    let mut main_buf = vec![0u8; main_len as usize];
    reader.read_exact(&mut main_buf)?;
    rpack::decode_in_place(&mut main_buf);
    let module_json: Value = serde_json::from_slice(&main_buf)?;

    let mut offset = main_end;
    let mut asset_spans = Vec::new();
    while offset < total_len {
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
        if offset + 4 > total_len {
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
            .filter(|&end| end <= total_len)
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

pub fn inspect_risum_file(path: &Path) -> Result<RisumFileLayout> {
    inspect_risum_reader(BufReader::new(File::open(path)?))
}

pub fn peek_risum_asset_magic(src_path: &Path, offset: u64, len: u32) -> Result<[u8; 16]> {
    peek_risum_magic(File::open(src_path)?, offset, len)
}

pub(crate) fn peek_risum_magic(
    mut file: impl Read + Seek,
    offset: u64,
    len: u32,
) -> Result<[u8; 16]> {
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
    let src = File::open(src_path)?;
    if let Some(parent) = dst_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    crate::archive_io::write_atomic_asset(dst_path, |out| hash_risum_asset(src, offset, len, out))
}

pub(crate) fn hash_risum_asset(
    mut src: impl Read + Seek,
    offset: u64,
    len: u32,
    mut writer: impl Write,
) -> Result<String> {
    src.seek(SeekFrom::Start(offset))?;
    let mut limited = src.take(len as u64);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total_read: u64 = 0;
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
    if total_read != len as u64 {
        return Err(UifumiError::Format(format!(
            "RISUM 에셋 데이터가 예상 길이({len} B)보다 짧습니다({total_read} B)."
        )));
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn encode_risum_header(module_json: &Value) -> Result<Vec<u8>> {
    let mut header = vec![RISUM_MAGIC, 0, 0, 0, 0, 0];
    serde_json::to_writer(&mut header, module_json)?;
    let main_len = u32::try_from(header.len() - 6)
        .map_err(|_| UifumiError::Format("RISUM 본문 크기가 4GB 제한을 초과합니다.".into()))?;
    header[2..6].copy_from_slice(&main_len.to_le_bytes());
    rpack::encode_in_place(&mut header[6..]);
    Ok(header)
}

pub fn build_risum_streaming_to_writer<W: Write>(
    module_json: &Value,
    asset_paths: &[PathBuf],
    writer: W,
) -> Result<u64> {
    let mut out = BufWriter::with_capacity(64 * 1024, writer);
    let header = encode_risum_header(module_json)?;
    out.write_all(&header)?;
    let mut written = header.len() as u64;
    drop(header);

    for path in asset_paths {
        let mut file = File::open(path)?;
        let expected_len = file.metadata()?.len();
        write_asset_header(expected_len, &mut out)?;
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
