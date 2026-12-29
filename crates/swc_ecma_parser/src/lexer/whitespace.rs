use swc_common::input::Input;

use crate::Lexer;

/// U+000B VERTICAL TAB, abbreviated `<VT>`.
const B_VT: u8 = 0x0b;

/// U+000C FORM FEED, abbreviated `<FF>`.
const B_FF: u8 = 0x0c;

/// 8-byte little-endian SWAR broadcast words for ASCII space (`0x20`) and tab
/// (`0x09`).
const SWAR_SPACES: u64 = u64::from_le_bytes([b' '; 8]);
const SWAR_TABS: u64 = u64::from_le_bytes([b'\t'; 8]);

// https://github.com/oxc-project/oxc/blob/ec6721c458d64c5b27b78542aa205d70b06edf9a/crates/oxc_syntax/src/identifier.rs#L70
#[inline]
pub fn is_irregular_whitespace(c: char) -> bool {
    /// U+FEFF ZERO WIDTH NO-BREAK SPACE, abbreviated `<ZWNBSP>`.
    /// Considered a whitespace character in JS.
    const ZWNBSP: char = '\u{feff}';

    /// U+000B VERTICAL TAB, abbreviated `<VT>`.
    const VT: char = '\u{b}';

    /// U+000C FORM FEED, abbreviated `<FF>`.
    const FF: char = '\u{c}';

    /// U+00A0 NON-BREAKING SPACE, abbreviated `<NBSP>`.
    const NBSP: char = '\u{a0}';

    /// U+0085 NEXT LINE, abbreviated `<NEL>`.
    const NEL: char = '\u{85}';

    const OGHAM_SPACE_MARK: char = '\u{1680}';

    const EN_QUAD: char = '\u{2000}';

    /// U+200B ZERO WIDTH SPACE, abbreviated `<ZWSP>`.
    const ZWSP: char = '\u{200b}';

    /// Narrow NO-BREAK SPACE, abbreviated `<NNBSP>`.
    const NNBSP: char = '\u{202f}';

    /// U+205F MEDIUM MATHEMATICAL SPACE, abbreviated `<MMSP>`.
    const MMSP: char = '\u{205f}';

    const IDEOGRAPHIC_SPACE: char = '\u{3000}';
    matches!(
        c,
        VT | FF | NBSP | ZWNBSP | NEL | OGHAM_SPACE_MARK | EN_QUAD
            ..=ZWSP | NNBSP | MMSP | IDEOGRAPHIC_SPACE
    )
}

// https://github.com/oxc-project/oxc/blob/ec6721c458d64c5b27b78542aa205d70b06edf9a/crates/oxc_syntax/src/identifier.rs#L102
#[inline]
pub fn is_irregular_line_terminator(c: char) -> bool {
    /// U+2028 LINE SEPARATOR, abbreviated `<LS>`.
    const LS: char = '\u{2028}';

    /// U+2029 PARAGRAPH SEPARATOR, abbreviated `<PS>`.
    const PS: char = '\u{2029}';

    matches!(c, LS | PS)
}

/// Returns `true` for ASCII bytes in `0x21..=0x7f` other than `'/'`, which can
/// never start whitespace or a comment.
#[inline(always)]
fn is_fast_non_whitespace(byte: u8) -> bool {
    byte.wrapping_sub(b'!') < 0x5f && byte != b'/'
}

/// Advance `pos` past a maximal run of `target` bytes using 8-byte
/// little-endian SWAR loads.
///
/// Using `u64::from_le_bytes` places byte `pos + i` in bits `8*i..8*(i+1)` on
/// both little- and big-endian targets, so `(word ^ fill_word).trailing_zeros()
/// >> 3` locates the first differing byte `i` in `0..8`.
///
/// # Safety
///
/// Caller must ensure `pos <= bytes.len()`.
#[inline(always)]
unsafe fn skip_ascii_run(bytes: &[u8], mut pos: usize, target: u8, fill_word: u64) -> usize {
    debug_assert!(pos <= bytes.len());
    let len = bytes.len();
    let ptr = bytes.as_ptr();
    while len - pos >= 8 {
        // Safety: `pos <= len` and `len - pos >= 8`, so `pos..pos + 8` is in
        // bounds.
        let chunk = unsafe { ptr.add(pos).cast::<[u8; 8]>().read_unaligned() };
        let diff = u64::from_le_bytes(chunk) ^ fill_word;
        if diff != 0 {
            return pos + (diff.trailing_zeros() >> 3) as usize;
        }
        pos += 8;
    }
    while pos < len && unsafe { *ptr.add(pos) } == target {
        pos += 1;
    }
    pos
}

/// Scan the maximal prefix of ASCII whitespace (`' '`, `'\t'`, `'\n'`, `'\r'`,
/// `<VT>`, `<FF>`) in `bytes`, returning `(consumed_bytes, had_line_break)`.
#[inline(always)]
fn scan_ascii_whitespace(bytes: &[u8]) -> (usize, bool) {
    let len = bytes.len();
    let mut pos = 0usize;
    let mut had_line_break = false;

    while pos < len {
        // Safety: `pos < len`.
        let byte = unsafe { *bytes.get_unchecked(pos) };

        if byte == b' ' {
            // Safety: `pos < len`, so `pos + 1 <= len`.
            pos = unsafe { skip_ascii_run(bytes, pos + 1, b' ', SWAR_SPACES) };
        } else if byte == b'\n' {
            had_line_break = true;
            pos += 1;
        } else if byte > b' ' {
            break;
        } else if byte == b'\t' {
            // Safety: `pos < len`, so `pos + 1 <= len`.
            pos = unsafe { skip_ascii_run(bytes, pos + 1, b'\t', SWAR_TABS) };
        } else if byte == b'\r' {
            had_line_break = true;
            pos += 1;
        } else if byte == B_VT || byte == B_FF {
            pos += 1;
        } else {
            break;
        }
    }

    (pos, had_line_break)
}

impl<'a> Lexer<'a> {
    /// Skip comments or whitespaces.
    ///
    /// See https://tc39.github.io/ecma262/#sec-white-space
    #[inline]
    pub fn skip_space(&mut self) {
        let bytes = self.input.as_str().as_bytes();
        let Some(&first) = bytes.first() else {
            return;
        };

        if is_fast_non_whitespace(first) {
            return;
        }

        // Common case between adjacent tokens: a single ASCII space followed
        // immediately by a non-slash printable ASCII byte or EOF.
        if first == b' ' {
            if let Some(&second) = bytes.get(1) {
                if is_fast_non_whitespace(second) {
                    // Safety: `b' '` is 1-byte ASCII and `bytes.len() >= 2`.
                    unsafe {
                        self.input.bump_bytes(1);
                    }
                    return;
                }
            } else {
                // Safety: `b' '` is 1-byte ASCII and `bytes.len() == 1`.
                unsafe {
                    self.input.bump_bytes(1);
                }
                return;
            }
        }

        self.skip_space_slow();
    }

    #[cold]
    #[inline(never)]
    fn skip_comment_after_slash(&mut self, next: u8) {
        if next == b'/' {
            self.skip_line_comment(2);
        } else {
            self.skip_block_comment();
        }
    }

    #[cold]
    #[inline(never)]
    fn skip_unicode_whitespace(&mut self) -> bool {
        let Some(c) = self.cur_as_char() else {
            return false;
        };

        if is_irregular_whitespace(c) {
            self.bump(c.len_utf8());
            true
        } else if is_irregular_line_terminator(c) {
            self.bump(c.len_utf8());
            self.state.had_line_break = true;
            true
        } else {
            false
        }
    }

    #[inline(never)]
    fn skip_space_slow(&mut self) {
        loop {
            let bytes = self.input.as_str().as_bytes();
            let (pos, had_line_break) = scan_ascii_whitespace(bytes);
            if pos > 0 {
                // Safety: every byte in `0..pos` is ASCII (`< 0x80`).
                unsafe {
                    self.input.bump_bytes(pos);
                }
            }
            if had_line_break {
                self.state.had_line_break = true;
            }

            let rem = self.input.as_str().as_bytes();
            let Some(&next) = rem.first() else {
                return;
            };

            if next == b'/' {
                if let Some(&after) = rem.get(1) {
                    if after == b'/' || after == b'*' {
                        self.skip_comment_after_slash(after);
                        continue;
                    }
                }
                return;
            }

            if next >= 0x80 && self.skip_unicode_whitespace() {
                continue;
            }

            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use swc_common::{comments::SingleThreadedComments, input::StringInput, BytePos};
    use swc_ecma_ast::EsVersion;

    use super::*;
    use crate::Syntax;

    fn ref_scan_ascii(bytes: &[u8]) -> (usize, bool) {
        let mut pos = 0;
        let mut had_nl = false;
        while pos < bytes.len() {
            match bytes[pos] {
                b' ' | b'\t' | B_VT | B_FF => pos += 1,
                b'\n' | b'\r' => {
                    had_nl = true;
                    pos += 1;
                }
                _ => break,
            }
        }
        (pos, had_nl)
    }

    fn lex_after_prefix(ws_and_tail: &str) -> Option<(usize, bool)> {
        let src = format!("x;{ws_and_tail}");
        let input = StringInput::new(&src, BytePos(0), BytePos(src.len() as u32));
        let mut lexer = Lexer::new(Syntax::default(), EsVersion::latest(), input, None);
        let _x = lexer.next();
        let _semi = lexer.next();
        lexer
            .next()
            .map(|tok| ((tok.span.lo.0 as usize) - 2, tok.had_line_break))
    }

    #[test]
    fn scan_ascii_whitespace_matches_scalar_reference() {
        assert_eq!(scan_ascii_whitespace(b""), (0, false));

        let prefixes: [&[u8]; 4] = [b"", b" ", b"        ", b"\n\t\t"];
        for b in 0u8..=255 {
            for prefix in prefixes {
                let mut buf = prefix.to_vec();
                buf.push(b);
                buf.push(b'a');
                assert_eq!(
                    scan_ascii_whitespace(&buf),
                    ref_scan_ascii(&buf),
                    "mismatch for byte 0x{b:02x} with prefix {prefix:?}"
                );
            }
        }

        for n in 0..=33 {
            let spaces = vec![b' '; n];
            assert_eq!(scan_ascii_whitespace(&spaces), (n, false));
            let tabs = vec![b'\t'; n];
            assert_eq!(scan_ascii_whitespace(&tabs), (n, false));
            assert_eq!(unsafe { skip_ascii_run(&spaces, 0, b' ', SWAR_SPACES) }, n);
            assert_eq!(unsafe { skip_ascii_run(&tabs, 0, b'\t', SWAR_TABS) }, n);

            let mut mixed = vec![b' '; n];
            mixed.push(b'\r');
            mixed.extend(std::iter::repeat_n(b'\t', n));
            mixed.push(B_VT);
            mixed.push(B_FF);
            mixed.extend(std::iter::repeat_n(b' ', n));
            mixed.push(b'z');
            assert_eq!(scan_ascii_whitespace(&mixed), ref_scan_ascii(&mixed));
        }

        // Direct `skip_ascii_run` boundary checks across mixed
        // space/tab/newline bytes.
        assert_eq!(
            unsafe { skip_ascii_run(b"\t        a", 1, b'\t', SWAR_TABS) },
            1
        );
        assert_eq!(
            unsafe { skip_ascii_run(b" \t\t\t\t\t\t\t\ta", 1, b' ', SWAR_SPACES) },
            1
        );
        assert_eq!(scan_ascii_whitespace(b"\t\n\n\n\n\n\n\n\na"), (9, true));
        assert_eq!(scan_ascii_whitespace(b" \n\n\n\n\n\n\n\na"), (9, true));
    }

    #[test]
    fn skip_space_fast_paths_and_boundaries() {
        // 0-space and 1-space printable fast paths
        assert_eq!(lex_after_prefix("a"), Some((0, false)));
        assert_eq!(lex_after_prefix(" a"), Some((1, false)));
        assert_eq!(lex_after_prefix(" "), None);
        assert_eq!(lex_after_prefix(""), None);

        // 1-space followed by slash / comment / whitespace / unicode must not
        // misclassify
        assert_eq!(lex_after_prefix(" / a"), Some((1, false)));
        assert_eq!(lex_after_prefix(" // c\na"), Some((6, true)));
        assert_eq!(lex_after_prefix(" /* c */a"), Some((8, false)));
        assert_eq!(lex_after_prefix("  a"), Some((2, false)));
        assert_eq!(lex_after_prefix(" \na"), Some((2, true)));
        assert_eq!(lex_after_prefix(" \ra"), Some((2, true)));
        assert_eq!(lex_after_prefix(" \x0ba"), Some((2, false)));
        assert_eq!(lex_after_prefix(" \x0ca"), Some((2, false)));
        assert_eq!(lex_after_prefix(" \u{00a0}a"), Some((3, false)));
        assert_eq!(lex_after_prefix(" \u{2028}a"), Some((4, true)));

        // SWAR 8-byte boundaries across 0..=33 for spaces and tabs
        for n in 0..=33 {
            let sp = " ".repeat(n);
            let tb = "\t".repeat(n);
            assert_eq!(lex_after_prefix(&format!("{sp}a")), Some((n, false)));
            assert_eq!(lex_after_prefix(&format!("{tb}a")), Some((n, false)));
            assert_eq!(lex_after_prefix(&sp), None);
            assert_eq!(lex_after_prefix(&tb), None);
            assert_eq!(
                lex_after_prefix(&format!("{sp}\n{tb}a")),
                Some((n + 1 + n, true))
            );
            assert_eq!(
                lex_after_prefix(&format!("{tb}\r\n{sp}a")),
                Some((n + 2 + n, true))
            );
            assert_eq!(
                lex_after_prefix(&format!("{sp}\x0b\x0c{tb}a")),
                Some((n + 2 + n, false))
            );
        }
    }

    #[test]
    fn skip_space_preserves_existing_line_break_and_comments() {
        // `skip_space` must never clear an existing `had_line_break = true`
        // (for example, `Tokens::first_token` sets `had_line_break = true`
        // before calling `skip_space`).
        for src in ["a", " a", "          a", "\t\t\t\t\t\t\t\t\ta"] {
            let input = StringInput::new(src, BytePos(0), BytePos(src.len() as u32));
            let mut lexer = Lexer::new(Syntax::default(), EsVersion::latest(), input, None);
            lexer.state.had_line_break = true;
            lexer.skip_space();
            assert!(
                lexer.state.had_line_break,
                "skip_space must preserve had_line_break for {src:?}"
            );
            assert_eq!(lexer.cur(), Some(b'a'));
        }

        // Comments interleaved with SWAR-length whitespace and division `/`.
        let src = "a / b;   /* c1 */\n        // c2\n\t\t\t\t\t\t\t\t\tc";
        let comments = SingleThreadedComments::default();
        let input = StringInput::new(src, BytePos(0), BytePos(src.len() as u32));
        let tokens: Vec<_> = Lexer::new(
            Syntax::default(),
            EsVersion::latest(),
            input,
            Some(&comments),
        )
        .collect();
        assert_eq!(tokens.len(), 5);
        assert!(tokens[4].had_line_break);
        let (leading, trailing) = comments.borrow_all();
        assert_eq!(leading.len() + trailing.len(), 2);
    }

    #[test]
    fn skip_space_unicode_irregular_whitespace_and_terminators() {
        let non_nl = [
            '\u{0085}', '\u{00a0}', '\u{1680}', '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}',
            '\u{2004}', '\u{2005}', '\u{2006}', '\u{2007}', '\u{2008}', '\u{2009}', '\u{200a}',
            '\u{200b}', '\u{202f}', '\u{205f}', '\u{3000}', '\u{feff}',
        ];
        for c in non_nl {
            for pad in [0usize, 1, 7, 8, 9, 16] {
                let s = format!("{}{c}  a", " ".repeat(pad));
                assert_eq!(
                    lex_after_prefix(&s),
                    Some((pad + c.len_utf8() + 2, false)),
                    "failed for U+{:04X} pad={pad}",
                    c as u32
                );
            }
        }

        for c in ['\u{2028}', '\u{2029}'] {
            for pad in [0usize, 1, 7, 8, 9, 16] {
                let s = format!("{}{c}  a", " ".repeat(pad));
                assert_eq!(
                    lex_after_prefix(&s),
                    Some((pad + c.len_utf8() + 2, true)),
                    "failed for U+{:04X} pad={pad}",
                    c as u32
                );
            }
        }

        // Non-whitespace UTF-8 stops without consuming.
        assert_eq!(lex_after_prefix("α"), Some((0, false)));
        assert_eq!(lex_after_prefix("        α"), Some((8, false)));
    }
}
