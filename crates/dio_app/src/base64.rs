//! base64 编码（RFC 4648，带 padding）。
//!
//! 手写而不是加依赖：整个 crate 图里没有 base64，为两处调用拉一个依赖不如
//! 六十行能对着标准向量核对一遍的代码。
//!
//! 两个调用方：立绘参考图（塞进 ComfyUI 工作流）与图片输入（把用户贴的图编码成
//! data URL）。共用这一份，而不是各写一遍 —— 同一个文件在两条路上必须编码成
//! 逐字节相同的字符串，否则会被当成两张图。

/// 编码成标准 base64（带 `=` padding）。
pub(crate) fn encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((triple >> 18) & 0x3F) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// 解码标准 base64（带 `=` padding）。
///
/// 严格：遇到非法字符、长度不是 4 的倍数、padding 位置不对，一律报错。贴图数据
/// 来自前端进程边界之外，宽松解码会把「一串乱码」变成「一张坏图」，而坏图会被
/// 原样发给模型 —— 那时报错的地方已经离原因太远了。
pub(crate) fn decode(text: &str) -> Result<Vec<u8>, String> {
    // 前端可能带换行（`btoa` 不会，但读文件的方式五花八门），先去掉空白。
    let cleaned: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = cleaned.as_bytes();
    if bytes.len() % 4 != 0 {
        return Err("base64 长度不是 4 的倍数".to_string());
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for (index, chunk) in bytes.chunks(4).enumerate() {
        let last = index == bytes.len() / 4 - 1;
        let mut values = [0u32; 4];
        let mut padding = 0usize;
        // padding 一旦出现，后面只能是 padding —— `ab=c` 不是合法的 base64，
        // 而按位解码会把它悄悄变成一个字节。
        let mut seen_padding = false;
        for (slot, byte) in chunk.iter().enumerate() {
            if seen_padding && *byte != b'=' {
                return Err("base64 的 padding 之后还有数据".to_string());
            }
            values[slot] = match byte {
                b'A'..=b'Z' => (byte - b'A') as u32,
                b'a'..=b'z' => (byte - b'a') as u32 + 26,
                b'0'..=b'9' => (byte - b'0') as u32 + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => {
                    // padding 只允许出现在最后一组的末尾，且最多两个。
                    if !last || slot < 2 {
                        return Err("base64 的 padding 位置不对".to_string());
                    }
                    padding += 1;
                    seen_padding = true;
                    0
                }
                other => return Err(format!("base64 里出现非法字符：{}", *other as char)),
            };
        }
        let triple = (values[0] << 18) | (values[1] << 12) | (values[2] << 6) | values[3];
        out.push(((triple >> 16) & 0xFF) as u8);
        if padding < 2 {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if padding < 1 {
            out.push((triple & 0xFF) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::encode;

    #[test]
    fn decode_round_trips_every_padding_case() {
        for text in [
            b"".as_slice(),
            b"f",
            b"fo",
            b"foo",
            b"foob",
            b"fooba",
            b"foobar",
        ] {
            let encoded = encode(text);
            assert_eq!(super::decode(&encoded).expect("decode"), text, "{encoded}");
        }
    }

    #[test]
    fn decode_refuses_malformed_input() {
        assert!(super::decode("abc").is_err(), "长度不是 4 的倍数");
        assert!(super::decode("ab!c").is_err(), "非法字符");
        assert!(super::decode("=abc").is_err(), "padding 在开头");
        assert!(super::decode("ab=c").is_err(), "padding 在中间");
    }

    #[test]
    fn decode_ignores_whitespace_from_wrapped_input() {
        assert_eq!(super::decode("Zm9v\nYmFy").expect("decode"), b"foobar");
    }

    /// RFC 4648 §10 的标准向量。
    #[test]
    fn encode_matches_rfc_4648_vectors() {
        assert_eq!(encode(b""), "");
        assert_eq!(encode(b"f"), "Zg==");
        assert_eq!(encode(b"fo"), "Zm8=");
        assert_eq!(encode(b"foo"), "Zm9v");
        assert_eq!(encode(b"foob"), "Zm9vYg==");
        assert_eq!(encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode(b"foobar"), "Zm9vYmFy");
    }
}
