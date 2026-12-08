use crate::{rpack, Result, UifumiError};
use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use flate2::{
    read::{DeflateDecoder, GzDecoder, ZlibDecoder},
    write::{DeflateEncoder, GzEncoder, ZlibEncoder},
    Compression,
};
use rmpv::Value as MpValue;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value as JsonValue};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    io::{Cursor, Read, Write},
    sync::OnceLock,
};

// RisuAI .risup encryption uses AES-256-GCM with SHA-256("risupreset") and a 12-byte zero IV.
const RISUP_KEY_PASSPHRASE: &[u8] = b"risupreset";
const RISUP_IV: [u8; 12] = [0u8; 12];
const BINARY_MARKER_KEY: &str = "__uifumi_bin_b64__";
const MAX_RISUP_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;
const SENSITIVE_PRESET_KEYS: [&str; 6] = [
    "openAIKey",
    "proxyKey",
    "claudeKey",
    "googleKey",
    "oobaKey",
    "novelaiKey",
];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum RisupCompressionMode {
    #[default]
    Gzip,
    Zlib,
    Raw,
}

#[derive(Debug, Clone)]
pub struct RisupArchive {
    pub preset: JsonValue,
    pub envelope_extras: Map<String, JsonValue>,
    pub compression_mode: RisupCompressionMode,
}

fn derive_key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(|| {
        let mut hasher = Sha256::new();
        hasher.update(RISUP_KEY_PASSPHRASE);
        hasher.finalize().into()
    })
}

fn read_bounded_decompress<R: Read>(reader: R) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let limit = (MAX_RISUP_DECOMPRESSED_BYTES as u64).saturating_add(1);
    reader.take(limit).read_to_end(&mut out)?;
    if out.len() > MAX_RISUP_DECOMPRESSED_BYTES {
        return Err(UifumiError::Format(format!(
            ".risup 압축 해제 크기가 허용 한도({} MiB)를 초과합니다.",
            MAX_RISUP_DECOMPRESSED_BYTES / (1024 * 1024)
        )));
    }
    Ok(out)
}

fn decompress_auto(data: &[u8]) -> Result<(Vec<u8>, RisupCompressionMode)> {
    if data.len() >= 2 && data[0] == 0x1f && data[1] == 0x8b {
        let out = read_bounded_decompress(GzDecoder::new(data))?;
        return Ok((out, RisupCompressionMode::Gzip));
    }
    if data.len() >= 2
        && data[0] == 0x78
        && ((data[0] as u16) * 256 + (data[1] as u16)).is_multiple_of(31)
    {
        let out = read_bounded_decompress(ZlibDecoder::new(data))?;
        return Ok((out, RisupCompressionMode::Zlib));
    }
    let out = read_bounded_decompress(DeflateDecoder::new(data))?;
    Ok((out, RisupCompressionMode::Raw))
}

fn compress_with_mode(data: &[u8], mode: RisupCompressionMode) -> Result<Vec<u8>> {
    match mode {
        RisupCompressionMode::Gzip => {
            let mut enc = GzEncoder::new(Vec::new(), Compression::default());
            enc.write_all(data)?;
            Ok(enc.finish()?)
        }
        RisupCompressionMode::Zlib => {
            let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
            enc.write_all(data)?;
            Ok(enc.finish()?)
        }
        RisupCompressionMode::Raw => {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(data)?;
            Ok(enc.finish()?)
        }
    }
}

fn mp_to_json(v: MpValue) -> JsonValue {
    match v {
        MpValue::Nil => JsonValue::Null,
        MpValue::Boolean(b) => JsonValue::Bool(b),
        MpValue::Integer(i) => {
            if let Some(n) = i.as_i64() {
                JsonValue::Number(n.into())
            } else if let Some(u) = i.as_u64() {
                JsonValue::Number(u.into())
            } else {
                JsonValue::Null
            }
        }
        MpValue::F32(f) => Number::from_f64(f as f64)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        MpValue::F64(f) => Number::from_f64(f)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        MpValue::String(s) => {
            let text = match s.as_str() {
                Some(valid) => valid.to_string(),
                None => String::from_utf8_lossy(s.as_bytes()).into_owned(),
            };
            JsonValue::String(text)
        }
        MpValue::Binary(bytes) => {
            let mut map = Map::new();
            map.insert(
                BINARY_MARKER_KEY.to_string(),
                JsonValue::String(B64.encode(bytes)),
            );
            JsonValue::Object(map)
        }
        MpValue::Array(items) => JsonValue::Array(items.into_iter().map(mp_to_json).collect()),
        MpValue::Map(entries) => {
            let mut map = Map::new();
            for (k, val) in entries {
                let key = match k {
                    MpValue::String(s) => match s.as_str() {
                        Some(valid) => valid.to_string(),
                        None => String::from_utf8_lossy(s.as_bytes()).into_owned(),
                    },
                    other => other.to_string(),
                };
                map.insert(key, mp_to_json(val));
            }
            JsonValue::Object(map)
        }
        MpValue::Ext(tag, bytes) => {
            let mut map = Map::new();
            map.insert("__uifumi_ext_tag__".into(), JsonValue::Number(tag.into()));
            map.insert(
                BINARY_MARKER_KEY.to_string(),
                JsonValue::String(B64.encode(bytes)),
            );
            JsonValue::Object(map)
        }
    }
}

fn json_to_mp(v: &JsonValue) -> Result<MpValue> {
    Ok(match v {
        JsonValue::Null => MpValue::Nil,
        JsonValue::Bool(b) => MpValue::Boolean(*b),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                MpValue::Integer(i.into())
            } else if let Some(u) = n.as_u64() {
                MpValue::Integer(u.into())
            } else if let Some(f) = n.as_f64() {
                MpValue::F64(f)
            } else {
                MpValue::Nil
            }
        }
        JsonValue::String(s) => MpValue::String(s.clone().into()),
        JsonValue::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(json_to_mp(item)?);
            }
            MpValue::Array(out)
        }
        JsonValue::Object(map) => {
            if map.len() == 1 {
                if let Some(JsonValue::String(b64)) = map.get(BINARY_MARKER_KEY) {
                    let bytes = B64
                        .decode(b64)
                        .map_err(|e| UifumiError::Format(format!("Base64 디코드 실패: {e}")))?;
                    return Ok(MpValue::Binary(bytes));
                }
            }
            if map.len() == 2 {
                if let (Some(tag_val), Some(JsonValue::String(b64))) =
                    (map.get("__uifumi_ext_tag__"), map.get(BINARY_MARKER_KEY))
                {
                    if let Some(tag) = tag_val.as_i64().and_then(|t| i8::try_from(t).ok()) {
                        let bytes = B64
                            .decode(b64)
                            .map_err(|e| UifumiError::Format(format!("Base64 디코드 실패: {e}")))?;
                        return Ok(MpValue::Ext(tag, bytes));
                    }
                }
            }
            let mut entries = Vec::with_capacity(map.len());
            for (k, val) in map {
                entries.push((MpValue::String(k.clone().into()), json_to_mp(val)?));
            }
            MpValue::Map(entries)
        }
    })
}

pub(crate) fn strip_sensitive_keys(preset: &mut JsonValue) {
    if let Some(obj) = preset.as_object_mut() {
        for key in SENSITIVE_PRESET_KEYS {
            obj.remove(key);
        }
    }
}

fn has_sensitive_keys(preset: &JsonValue) -> bool {
    preset
        .as_object()
        .is_some_and(|obj| SENSITIVE_PRESET_KEYS.iter().any(|k| obj.contains_key(*k)))
}

pub fn parse_risup(raw: &[u8]) -> Result<RisupArchive> {
    let decoded = rpack::decode(raw);
    let (decompressed, compression_mode) = decompress_auto(&decoded)?;

    let mut env_cursor = Cursor::new(&decompressed);
    let envelope_mp = rmpv::decode::read_value(&mut env_cursor)
        .map_err(|e| UifumiError::Format(format!("RISUP 외곽 MsgPack 디코드 실패: {e}")))?;

    let envelope_entries = match envelope_mp {
        MpValue::Map(entries) => entries,
        _ => {
            return Err(UifumiError::Format(
                "RISUP 외곽 구조가 맵이 아닙니다.".into(),
            ))
        }
    };

    let mut encrypted_bytes: Option<Vec<u8>> = None;
    let mut envelope_extras = Map::new();

    for (k, v) in envelope_entries {
        let key = match k {
            MpValue::String(s) => match s.as_str() {
                Some(valid) => valid.to_string(),
                None => String::from_utf8_lossy(s.as_bytes()).into_owned(),
            },
            other => other.to_string(),
        };
        if key == "preset" || key == "pres" {
            match v {
                MpValue::Binary(b) => encrypted_bytes = Some(b),
                MpValue::Array(arr) => {
                    let bytes: Vec<u8> = arr
                        .into_iter()
                        .filter_map(|x| x.as_u64().map(|n| n as u8))
                        .collect();
                    encrypted_bytes = Some(bytes);
                }
                _ => {
                    return Err(UifumiError::Format(
                        "RISUP 암호화 페이로드가 바이너리가 아닙니다.".into(),
                    ))
                }
            }
        } else {
            envelope_extras.insert(key, mp_to_json(v));
        }
    }

    let encrypted = encrypted_bytes
        .ok_or_else(|| UifumiError::Format("RISUP에 preset 페이로드가 없습니다.".into()))?;

    let key = derive_key();
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| UifumiError::Crypto(format!("AES 키 초기화 실패: {e}")))?;
    let nonce = Nonce::from_slice(&RISUP_IV);
    let decrypted = cipher
        .decrypt(nonce, encrypted.as_ref())
        .map_err(|_| UifumiError::Crypto("RISUP AES-256-GCM 복호화에 실패했습니다.".into()))?;

    let mut preset_cursor = Cursor::new(&decrypted);
    let preset_mp = rmpv::decode::read_value(&mut preset_cursor)
        .map_err(|e| UifumiError::Format(format!("RISUP 본문 MsgPack 디코드 실패: {e}")))?;
    let mut preset = mp_to_json(preset_mp);
    if !preset.is_object() {
        return Err(UifumiError::Format(
            "RISUP 프리셋 본문이 객체가 아닙니다.".into(),
        ));
    }
    strip_sensitive_keys(&mut preset);

    Ok(RisupArchive {
        preset,
        envelope_extras,
        compression_mode,
    })
}

pub fn build_risup(archive: &RisupArchive) -> Result<Vec<u8>> {
    let sanitized: Cow<'_, JsonValue> = if has_sensitive_keys(&archive.preset) {
        let mut copy = archive.preset.clone();
        strip_sensitive_keys(&mut copy);
        Cow::Owned(copy)
    } else {
        Cow::Borrowed(&archive.preset)
    };

    let preset_mp = json_to_mp(sanitized.as_ref())?;
    let mut preset_bytes = Vec::new();
    rmpv::encode::write_value(&mut preset_bytes, &preset_mp)
        .map_err(|e| UifumiError::Format(format!("RISUP 본문 MsgPack 인코드 실패: {e}")))?;

    let key = derive_key();
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| UifumiError::Crypto(format!("AES 키 초기화 실패: {e}")))?;
    let nonce = Nonce::from_slice(&RISUP_IV);
    let encrypted = cipher
        .encrypt(nonce, preset_bytes.as_ref())
        .map_err(|_| UifumiError::Crypto("RISUP AES-256-GCM 암호화에 실패했습니다.".into()))?;

    let mut env_entries: Vec<(MpValue, MpValue)> = Vec::new();
    let mut has_version = false;
    let mut has_type = false;
    for (k, v) in &archive.envelope_extras {
        if k == "preset" || k == "pres" {
            continue;
        }
        if k == "presetVersion" {
            has_version = true;
        }
        if k == "type" {
            has_type = true;
        }
        env_entries.push((MpValue::String(k.clone().into()), json_to_mp(v)?));
    }
    if !has_version {
        env_entries.push((MpValue::String("presetVersion".into()), MpValue::Integer(2.into())));
    }
    if !has_type {
        env_entries.push((
            MpValue::String("type".into()),
            MpValue::String("preset".into()),
        ));
    }
    env_entries.push((MpValue::String("preset".into()), MpValue::Binary(encrypted)));

    let mut env_bytes = Vec::new();
    rmpv::encode::write_value(&mut env_bytes, &MpValue::Map(env_entries))
        .map_err(|e| UifumiError::Format(format!("RISUP 외곽 MsgPack 인코드 실패: {e}")))?;

    let compressed = compress_with_mode(&env_bytes, archive.compression_mode)?;
    Ok(rpack::encode(&compressed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn risup_roundtrip_all_modes_preserves_envelope_and_strips_keys() {
        let mut extras = Map::new();
        extras.insert("customEnvelope".into(), json!({ "author": "uifumi" }));
        for mode in [
            RisupCompressionMode::Gzip,
            RisupCompressionMode::Zlib,
            RisupCompressionMode::Raw,
        ] {
            let archive = RisupArchive {
                preset: json!({
                    "name": "페메 테스트 프리셋",
                    "temperature": 80,
                    "promptTemplate": [
                        { "type": "plain", "type2": "main", "role": "system", "text": "안녕 {{user}}" }
                    ],
                    "customPromptTemplateToggle": "=기본=group\nmode=모드=select=소설,롤플\n==groupEnd",
                    "openAIKey": "sk-secret"
                }),
                envelope_extras: extras.clone(),
                compression_mode: mode,
            };
            let encoded = build_risup(&archive).unwrap();
            let decoded = parse_risup(&encoded).unwrap();
            assert_eq!(decoded.compression_mode, mode);
            assert_eq!(decoded.preset["name"], "페메 테스트 프리셋");
            assert!(decoded.preset.get("openAIKey").is_none());
            assert_eq!(
                decoded.envelope_extras.get("customEnvelope"),
                Some(&json!({ "author": "uifumi" }))
            );
        }
    }

    #[test]
    fn risup_rejects_corrupt_ciphertext_and_msgpack() {
        let bad_env = compress_with_mode(&[0xC1], RisupCompressionMode::Gzip).unwrap();
        assert!(matches!(
            parse_risup(&rpack::encode(&bad_env)),
            Err(UifumiError::Format(_))
        ));

        let mut env_bytes = Vec::new();
        rmpv::encode::write_value(
            &mut env_bytes,
            &MpValue::Map(vec![(
                MpValue::String("preset".into()),
                MpValue::Binary(vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17]),
            )]),
        )
        .unwrap();
        let bad_cipher = compress_with_mode(&env_bytes, RisupCompressionMode::Gzip).unwrap();
        assert!(matches!(
            parse_risup(&rpack::encode(&bad_cipher)),
            Err(UifumiError::Crypto(_))
        ));
    }

    #[test]
    fn risup_ext_and_binary_roundtrip() {
        let ext_val = MpValue::Ext(42, vec![1, 2, 3, 4]);
        let bin_val = MpValue::Binary(vec![9, 8, 7]);
        let ext_json = mp_to_json(ext_val.clone());
        let bin_json = mp_to_json(bin_val.clone());
        assert_eq!(json_to_mp(&ext_json).unwrap(), ext_val);
        assert_eq!(json_to_mp(&bin_json).unwrap(), bin_val);
    }
}
