//! Romanización ligera de Hiragana, Katakana y Hangul a alfabeto latino.

pub fn romanize_if_cjk(text: &str) -> Option<String> {
    let has_kana_or_hangul = text.chars().any(|c| {
        ('\u{3040}'..='\u{309F}').contains(&c)
            || ('\u{30A0}'..='\u{30FF}').contains(&c)
            || ('\u{AC00}'..='\u{D7A3}').contains(&c)
    });
    if !has_kana_or_hangul {
        return None;
    }

    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() * 2);
    let mut i = 0usize;
    let mut geminate = false;

    while i < chars.len() {
        let ch = chars[i];
        if ('\u{AC00}'..='\u{D7A3}').contains(&ch) {
            out.push_str(&romanize_hangul(ch));
            i += 1;
            continue;
        }
        let norm = katakana_to_hiragana(ch);
        if norm == 'っ' {
            geminate = true;
            i += 1;
            continue;
        }
        if norm == 'ー' {
            if let Some(last) = out.chars().last() {
                if matches!(last, 'a' | 'e' | 'i' | 'o' | 'u') {
                    out.push(last);
                }
            }
            i += 1;
            continue;
        }
        if i + 1 < chars.len() {
            let next_norm = katakana_to_hiragana(chars[i + 1]);
            if let Some(digraph) = kana_digraph(norm, next_norm) {
                push_with_geminate(&mut out, digraph, &mut geminate);
                i += 2;
                continue;
            }
        }
        if let Some(mono) = kana_mono(norm) {
            push_with_geminate(&mut out, mono, &mut geminate);
        } else {
            geminate = false;
            out.push(ch);
        }
        i += 1;
    }

    let trimmed = out.trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn push_with_geminate(out: &mut String, s: &str, geminate: &mut bool) {
    if *geminate {
        if let Some(c) = s.chars().next() {
            if c.is_ascii_alphabetic() && !matches!(c, 'a' | 'e' | 'i' | 'o' | 'u') {
                out.push(c);
            }
        }
        *geminate = false;
    }
    out.push_str(s);
}

fn katakana_to_hiragana(ch: char) -> char {
    if ('\u{30A1}'..='\u{30F6}').contains(&ch) {
        char::from_u32(ch as u32 - 0x60).unwrap_or(ch)
    } else {
        ch
    }
}

fn kana_digraph(a: char, b: char) -> Option<&'static str> {
    Some(match (a, b) {
        ('き', 'ゃ') => "kya", ('き', 'ゅ') => "kyu", ('き', 'ょ') => "kyo",
        ('ぎ', 'ゃ') => "gya", ('ぎ', 'ゅ') => "gyu", ('ぎ', 'ょ') => "gyo",
        ('し', 'ゃ') => "sha", ('し', 'ゅ') => "shu", ('し', 'ょ') => "sho",
        ('じ', 'ゃ') => "ja",  ('じ', 'ゅ') => "ju",  ('じ', 'ょ') => "jo",
        ('ち', 'ゃ') => "cha", ('ち', 'ゅ') => "chu", ('ち', 'ょ') => "cho",
        ('に', 'ゃ') => "nya", ('に', 'ゅ') => "nyu", ('に', 'ょ') => "nyo",
        ('ひ', 'ゃ') => "hya", ('ひ', 'ゅ') => "hyu", ('ひ', 'ょ') => "hyo",
        ('び', 'ゃ') => "bya", ('び', 'ゅ') => "byu", ('び', 'ょ') => "byo",
        ('ぴ', 'ゃ') => "pya", ('ぴ', 'ゅ') => "pyu", ('ぴ', 'ょ') => "pyo",
        ('み', 'ゃ') => "mya", ('み', 'ゅ') => "myu", ('み', 'ょ') => "myo",
        ('り', 'ゃ') => "rya", ('り', 'ゅ') => "ryu", ('り', 'ょ') => "ryo",
        _ => return None,
    })
}

fn kana_mono(ch: char) -> Option<&'static str> {
    Some(match ch {
        'あ' | 'ぁ' => "a",  'い' | 'ぃ' => "i",  'う' | 'ぅ' => "u",  'え' | 'ぇ' => "e",  'お' | 'ぉ' => "o",
        'か' => "ka", 'き' => "ki", 'く' => "ku", 'け' => "ke", 'こ' => "ko",
        'が' => "ga", 'ぎ' => "gi", 'ぐ' => "gu", 'げ' => "ge", 'ご' => "go",
        'さ' => "sa", 'し' => "shi",'す' => "su", 'せ' => "se", 'そ' => "so",
        'ざ' => "za", 'じ' => "ji", 'ず' => "zu", 'ぜ' => "ze", 'ぞ' => "zo",
        'た' => "ta", 'ち' => "chi",'つ' => "tsu",'て' => "te", 'と' => "to",
        'だ' => "da", 'ぢ' => "ji", 'づ' => "zu", 'で' => "de", 'ど' => "do",
        'な' => "na", 'に' => "ni", 'ぬ' => "nu", 'ね' => "ne", 'の' => "no",
        'は' => "ha", 'ひ' => "hi", 'ふ' => "fu", 'へ' => "he", 'ほ' => "ho",
        'ば' => "ba", 'び' => "bi", 'ぶ' => "bu", 'べ' => "be", 'ぼ' => "bo",
        'ぱ' => "pa", 'ぴ' => "pi", 'ぷ' => "pu", 'ぺ' => "pe", 'ぽ' => "po",
        'ま' => "ma", 'み' => "mi", 'む' => "mu", 'め' => "me", 'も' => "mo",
        'や' | 'ゃ' => "ya", 'ゆ' | 'ゅ' => "yu", 'よ' | 'ょ' => "yo",
        'ら' => "ra", 'り' => "ri", 'る' => "ru", 'れ' => "re", 'ろ' => "ro",
        'わ' => "wa", 'を' => "o",  'ん' => "n",
        _ => return None,
    })
}

fn romanize_hangul(ch: char) -> String {
    const INITIALS: [&str; 19] = [
        "g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t",
        "p", "h",
    ];
    const MEDIALS: [&str; 21] = [
        "a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo",
        "we", "wi", "yu", "eu", "ui", "i",
    ];
    const FINALS: [&str; 28] = [
        "", "k", "k", "k", "n", "n", "n", "t", "l", "k", "m", "l", "l", "l", "p", "l", "m", "p",
        "p", "t", "t", "ng", "t", "t", "k", "t", "p", "t",
    ];
    let code = ch as u32 - 0xAC00;
    let ini = (code / 588) as usize;
    let med = ((code % 588) / 28) as usize;
    let fin = (code % 28) as usize;
    format!("{}{}{}", INITIALS[ini], MEDIALS[med], FINALS[fin])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn romanizes_hiragana_katakana_and_hangul() {
        assert_eq!(romanize_if_cjk("こんにちは").as_deref(), Some("konnichiha"));
        assert_eq!(romanize_if_cjk("ミュージック").as_deref(), Some("myuujikku"));
        assert_eq!(romanize_if_cjk("사랑").as_deref(), Some("sarang"));
        assert_eq!(romanize_if_cjk("Hello world"), None);
    }
}
