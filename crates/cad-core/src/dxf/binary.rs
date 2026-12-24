//! バイナリ形式の DXF を、テキスト形式と同じ「グループコードの行・値の行」の並びにする（ADR-0070）。
//!
//! 先頭の印の後に、グループコードと値の組がそのまま並ぶ。値の型はグループコードの範囲で決まる。
//! 文字列は元のバイトのまま写すので、文字コードはテキスト形式と同じ所（[`super::encoding`]）で決まる。

use std::io::Write as _;

use crate::error::{CadError, Result};

/// バイナリ形式の先頭の印。
const SENTINEL: &[u8] = b"AutoCAD Binary DXF\r\n\x1a\0";

/// 値の型。
#[derive(Clone, Copy)]
enum Kind {
    /// 0 で終わる文字列。
    Text,
    Double,
    Int16,
    Int32,
    Int64,
    /// 1 バイトの真偽値。
    Bool,
    /// 長さ（1 バイト）つきのバイト列。
    Chunk,
}

impl Kind {
    /// グループコードから。DXF に無いコードなら `None`。
    fn of(code: u16) -> Option<Self> {
        Some(match code {
            10..=59 | 110..=149 | 210..=239 | 460..=469 | 1010..=1059 => Self::Double,
            60..=79 | 170..=179 | 270..=289 | 370..=389 | 400..=409 | 1060..=1070 => Self::Int16,
            90..=99 | 420..=429 | 440..=459 | 1071 => Self::Int32,
            160..=169 => Self::Int64,
            290..=299 => Self::Bool,
            310..=319 | 1004 => Self::Chunk,
            0..=1009 => Self::Text,
            _ => return None,
        })
    }
}

/// バイナリ形式なら、テキスト形式の並びにして返す。そうでなければ `None`。
///
/// 途中で切れているファイルは、最後まで書かれている組までを返す。終わりの印が無いので、
/// 読み取りの側ではテキスト形式の途中切れと同じ扱いになる。
///
/// # Errors
///
/// DXF に無いグループコードか、種類の名前（グループコード 0）になっていない値が出てきたら
/// [`CadError::Format`]。途中のバイトが抜けていて、続きを読むと図形がでたらめになるため。
pub(super) fn to_text(file: &[u8]) -> Result<Option<Vec<u8>>> {
    let Some(body) = file.strip_prefix(SENTINEL) else {
        return Ok(None);
    };
    // グループコードは R13 から 2 バイト。R12 までは 1 バイトで、255 のときだけ次の 2 バイト。
    // どのファイルも `0 SECTION` か注釈（999）で始まるので、その並びで見分ける。
    let wide = !matches!(body, [0, 1..=255, ..] | [255, ..]);
    let mut out = Vec::with_capacity(2 * body.len());
    let mut cursor = Cursor { rest: body };
    loop {
        let offset = file.len() - cursor.rest.len();
        let Some(code) = cursor.code(wide) else { break };
        let kind = Kind::of(code).ok_or_else(|| CadError::Format {
            offset,
            message: format!(
                "グループコード {code} は DXF にありません。このファイルは壊れているようです"
            ),
        })?;
        let start = out.len();
        let _ = writeln!(out, "{code}");
        let value = out.len();
        if cursor.value(kind, &mut out).is_none() {
            out.truncate(start);
            break;
        }
        // R12 までのグループコードは 1 バイトなので、ずれて読んでも、たいてい DXF にあるコードになる。
        let value = &out[value..];
        if code == 0 && (value.is_empty() || !value.iter().all(u8::is_ascii_graphic)) {
            return Err(CadError::Format {
                offset,
                message: "図形などの種類の名前が読めません。ここより前でバイトが抜けているか、\
                          余分なバイトがあります"
                    .to_owned(),
            });
        }
        out.push(b'\n');
        if out[start..] == *b"0\nEOF\n" {
            break;
        }
    }
    Ok(Some(out))
}

struct Cursor<'a> {
    rest: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.rest.split_at_checked(n)?;
        self.rest = rest;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn code(&mut self, wide: bool) -> Option<u16> {
        if !wide {
            let [code] = self.array()?;
            if code != 255 {
                return Some(u16::from(code));
            }
        }
        self.array().map(u16::from_le_bytes)
    }

    /// 値を 1 行ぶん書く（改行は書かない）。途中で切れていれば `None`。
    fn value(&mut self, kind: Kind, out: &mut Vec<u8>) -> Option<()> {
        match kind {
            Kind::Text => {
                self.rest.first()?;
                // 終わりの 0 は、最後の `EOF` の後だけ無いファイルがある。
                let len = self.rest.iter().position(|&b| b == 0);
                let text = self.take(len.unwrap_or(self.rest.len()))?;
                self.take(usize::from(len.is_some()))?;
                // 改行が残ると、行の組がずれる。
                out.extend(text.iter().map(|&b| match b {
                    b'\r' | b'\n' => b' ',
                    b => b,
                }));
                Some(())
            }
            // `{:?}` は読み直すと同じ値に戻る最短の書き方。`{}` は大きい値で 300 桁になる。
            Kind::Double => write!(out, "{:?}", f64::from_le_bytes(self.array()?)).ok(),
            Kind::Int16 => write!(out, "{}", i16::from_le_bytes(self.array()?)).ok(),
            Kind::Int32 => write!(out, "{}", i32::from_le_bytes(self.array()?)).ok(),
            Kind::Int64 => write!(out, "{}", i64::from_le_bytes(self.array()?)).ok(),
            Kind::Bool => write!(out, "{}", self.array::<1>()?[0]).ok(),
            Kind::Chunk => {
                // 中身（サムネイルなど）は使わないので写さない。
                let [len] = self.array()?;
                self.take(usize::from(len)).map(|_| ())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 手で組み立てたバイナリ形式。`wide` は R13 以降（グループコードが 2 バイト）。
    fn encode(wide: bool, pairs: &[(u16, &[u8])]) -> Vec<u8> {
        let mut out = SENTINEL.to_vec();
        for (code, value) in pairs {
            match u8::try_from(*code) {
                Ok(code) if !wide && code != 255 => out.push(code),
                _ if !wide => {
                    out.push(255);
                    out.extend(code.to_le_bytes());
                }
                _ => out.extend(code.to_le_bytes()),
            }
            out.extend(*value);
        }
        out
    }

    fn text_of(file: &[u8]) -> String {
        String::from_utf8(to_text(file).unwrap().expect("バイナリ形式")).unwrap()
    }

    #[test]
    fn values_become_lines_by_the_range_of_the_code() {
        let pairs: [(u16, &[u8]); 12] = [
            (0, b"SECTION\0"),
            (2, b"ENTITIES\0"),
            (1, b"a\r\nb\0"),
            (10, &(-1.5_f64).to_le_bytes()),
            (40, &1.0e300_f64.to_le_bytes()),
            (62, &(-7_i16).to_le_bytes()),
            (1000, b"x\0"),
            (1040, &0.1_f64.to_le_bytes()),
            (1070, &3_i16.to_le_bytes()),
            (1071, &70000_i32.to_le_bytes()),
            (1004, b"\x02\x00\xFF"),
            (0, b"EOF\0"),
        ];
        let want = "0\nSECTION\n2\nENTITIES\n1\na  b\n10\n-1.5\n40\n1e300\n62\n-7\n1000\nx\n\
                    1040\n0.1\n1070\n3\n1071\n70000\n1004\n\n0\nEOF\n";
        for wide in [false, true] {
            assert_eq!(text_of(&encode(wide, &pairs)), want, "{wide}");
        }

        // R13 からの型。
        let pairs: [(u16, &[u8]); 5] = [
            (0, b"SECTION\0"),
            (90, &(-5_i32).to_le_bytes()),
            (160, &(1_i64 << 40).to_le_bytes()),
            (290, b"\x01"),
            (330, b"1F\0"),
        ];
        assert_eq!(
            text_of(&encode(true, &pairs)),
            "0\nSECTION\n90\n-5\n160\n1099511627776\n290\n1\n330\n1F\n"
        );
    }

    /// 注釈（999）で始まるファイルでも、グループコードの幅を見分ける。
    #[test]
    fn code_width_is_detected_when_a_comment_comes_first() {
        for wide in [false, true] {
            let file = encode(wide, &[(999, b"c\0"), (0, b"EOF\0")]);
            assert_eq!(text_of(&file), "999\nc\n0\nEOF\n", "{wide}");
        }
    }

    /// `EOF` の後ろは読まない。最後の 0 が無くても読む。
    #[test]
    fn reading_stops_at_eof() {
        let mut file = encode(true, &[(0, b"EOF\0")]);
        file.extend(b"\xFF\xFF\xFF");
        assert_eq!(text_of(&file), "0\nEOF\n");
        assert_eq!(text_of(&encode(true, &[(0, b"EOF")])), "0\nEOF\n");
    }

    /// 値の途中で切れたら、その組を残さない。
    #[test]
    fn a_cut_value_is_dropped_with_its_code() {
        let file = encode(true, &[(0, b"LINE\0"), (10, &1.5_f64.to_le_bytes())]);
        assert_eq!(text_of(&file[..file.len() - 1]), "0\nLINE\n");
        assert_eq!(text_of(&file[..file.len() - 9]), "0\nLINE\n");
        for code in [0, 8] {
            let file = encode(true, &[(0, b"LINE\0"), (code, b"")]);
            assert_eq!(text_of(&file), "0\nLINE\n", "{code}");
        }
    }

    #[test]
    fn an_impossible_code_is_an_error_with_its_place() {
        let file = encode(true, &[(0, b"LINE\0"), (25000, b"")]);
        let err = to_text(&file).unwrap_err();
        let CadError::Format { offset, message } = &err else {
            panic!("{err}");
        };
        assert_eq!(*offset, SENTINEL.len() + 7);
        assert!(message.contains("25000"), "{message}");
    }

    /// バイトが抜けてずれると、種類の名前のところに、ほかの値のバイトが来る。
    #[test]
    fn a_record_name_that_is_not_a_name_is_an_error_with_its_place() {
        for name in [&b"\0"[..], b"\x1F@\0", b"LINE\r\n\0", b"\xC0\xB1\0"] {
            let file = encode(false, &[(0, b"SECTION\0"), (0, name), (0, b"EOF\0")]);
            let CadError::Format { offset, message } = to_text(&file).unwrap_err() else {
                panic!("{name:?}");
            };
            assert_eq!(offset, SENTINEL.len() + 9);
            assert!(message.contains("種類の名前が読めません"), "{message}");
        }
    }

    #[test]
    fn text_files_are_left_alone() {
        assert_eq!(to_text(b"0\nSECTION\n").unwrap(), None);
    }
}
