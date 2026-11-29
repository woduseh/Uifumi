use crate::{rpack, Result, UifumiError};
use serde_json::Value;

// RisuAI .risum binary framing:
// [0x6F, 0x00] + u32_le(len) + rpack(json) + repeat([0x01] + u32_le(len) + rpack(asset)) + [0x00]
const RISUM_MAGIC: u8 = 0x6F;

#[derive(Debug, Clone)]
pub struct RisumArchive {
    pub module_json: Value,
    pub assets: Vec<Vec<u8>>,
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

    let mut offset = 2;
    let main_len = u32::from_le_bytes(
        buf[offset..offset + 4]
            .try_into()
            .map_err(|_| UifumiError::Format("RISUM 본문 길이를 읽을 수 없습니다.".into()))?,
    ) as usize;
    offset += 4;

    if offset + main_len > buf.len() {
        return Err(UifumiError::Format(
            "RISUM 본문 길이가 파일 크기를 초과합니다.".into(),
        ));
    }

    let decoded_main = rpack::decode(&buf[offset..offset + main_len]);
    offset += main_len;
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
        if offset + asset_len > buf.len() {
            return Err(UifumiError::Format(
                "RISUM 에셋 데이터가 파일 크기를 초과합니다.".into(),
            ));
        }
        assets.push(rpack::decode(&buf[offset..offset + asset_len]));
        offset += asset_len;
    }

    Ok(RisumArchive {
        module_json,
        assets,
    })
}

pub fn build_risum(module_json: &Value, assets: &[Vec<u8>]) -> Result<Vec<u8>> {
    let json_bytes = serde_json::to_vec(module_json)?;
    let encoded_main = rpack::encode(&json_bytes);

    let encoded_assets: Vec<Vec<u8>> = assets.iter().map(|a| rpack::encode(a)).collect();
    let total_len = 2
        + 4
        + encoded_main.len()
        + encoded_assets.iter().map(|a| 1 + 4 + a.len()).sum::<usize>()
        + 1;

    let mut out = Vec::with_capacity(total_len);
    out.push(RISUM_MAGIC);
    out.push(0x00);
    out.extend_from_slice(&(encoded_main.len() as u32).to_le_bytes());
    out.extend_from_slice(&encoded_main);

    for encoded in encoded_assets {
        out.push(0x01);
        out.extend_from_slice(&(encoded.len() as u32).to_le_bytes());
        out.extend_from_slice(&encoded);
    }

    out.push(0x00);
    Ok(out)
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
