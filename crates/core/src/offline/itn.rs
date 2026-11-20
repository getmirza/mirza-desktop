//! The offline models write numbers as words ("صد و بیست و سه"). This turns runs of
//! number words into Persian digits. A lone small number ("سه کتاب") stays a word, since
//! that is how people usually write it; anything of ten or more, or built from several
//! words, becomes digits. The same rules as the Android keyboard (`PersianItn.kt`).

fn small(word: &str) -> Option<u64> {
    Some(match word {
        "صفر" => 0,
        "یک" => 1,
        "دو" => 2,
        "سه" => 3,
        "چهار" => 4,
        "پنج" => 5,
        "شش" | "شیش" => 6,
        "هفت" => 7,
        "هشت" => 8,
        "نه" => 9,
        "ده" => 10,
        "یازده" => 11,
        "دوازده" => 12,
        "سیزده" => 13,
        "چهارده" => 14,
        "پانزده" | "پونزده" => 15,
        "شانزده" | "شونزده" => 16,
        "هفده" => 17,
        "هجده" => 18,
        "نوزده" => 19,
        "بیست" => 20,
        "سی" => 30,
        "چهل" => 40,
        "پنجاه" => 50,
        "شصت" => 60,
        "هفتاد" => 70,
        "هشتاد" => 80,
        "نود" => 90,
        "صد" => 100,
        "دویست" => 200,
        "سیصد" | "سی‌صد" => 300,
        "چهارصد" => 400,
        "پانصد" => 500,
        "ششصد" | "شیشصد" => 600,
        "هفتصد" => 700,
        "هشتصد" => 800,
        "نهصد" => 900,
        _ => return None,
    })
}

fn scale(word: &str) -> Option<u64> {
    Some(match word {
        "هزار" => 1_000,
        "میلیون" => 1_000_000,
        "میلیارد" => 1_000_000_000,
        _ => return None,
    })
}

fn is_number_word(word: &str) -> bool {
    small(word).is_some() || scale(word).is_some()
}

/// Replaces the number words of `text` with Persian digits.
pub fn convert(text: &str) -> String {
    if text.trim().is_empty() {
        return text.to_string();
    }
    let parts: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(parts.len());
    let mut i = 0;
    while i < parts.len() {
        if !is_number_word(parts[i]) {
            out.push(parts[i].to_string());
            i += 1;
            continue;
        }
        // A run: number words, joined by "و" only when another number word follows.
        let mut words = Vec::new();
        let mut j = i;
        while j < parts.len() {
            if is_number_word(parts[j]) {
                words.push(parts[j]);
                j += 1;
            } else if parts[j] == "و" && j + 1 < parts.len() && is_number_word(parts[j + 1]) {
                j += 1;
            } else {
                break;
            }
        }
        out.push(render(&words));
        i = j;
    }
    out.join(" ")
}

fn render(words: &[&str]) -> String {
    let mut total = 0u64;
    let mut current = 0u64;
    for word in words {
        match scale(word) {
            Some(scale) => {
                total = total.saturating_add(current.max(1).saturating_mul(scale));
                current = 0;
            }
            None => current = current.saturating_add(small(word).unwrap_or(0)),
        }
    }
    let value = total.saturating_add(current);
    // "سه", "پنج": a single small number reads better as a word.
    if words.len() == 1 && value < 10 && scale(words[0]).is_none() {
        return words[0].to_string();
    }
    persian_digits(&value.to_string())
}

/// Latin digits as Persian digits; everything else unchanged.
pub fn persian_digits(text: &str) -> String {
    text.chars()
        .map(|c| match c.to_digit(10) {
            Some(digit) if c.is_ascii_digit() => char::from_u32('۰' as u32 + digit).unwrap_or(c),
            _ => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The cases of the Android keyboard's PersianItnTest.
    #[test]
    fn runs_of_number_words_become_digits() {
        assert_eq!(convert("صد و بیست و سه"), "۱۲۳");
        assert_eq!(convert("قیمت دو هزار و پانصد تومان"), "قیمت ۲۵۰۰ تومان");
        assert_eq!(convert("سه میلیون"), "۳۰۰۰۰۰۰");
        assert_eq!(convert("هزار تومان"), "۱۰۰۰ تومان");
        assert_eq!(convert("بیست نفر"), "۲۰ نفر");
    }

    #[test]
    fn a_lone_small_number_stays_a_word() {
        assert_eq!(convert("من سه کتاب دارم"), "من سه کتاب دارم");
    }

    #[test]
    fn and_between_ordinary_words_is_untouched() {
        assert_eq!(convert("علی و رضا"), "علی و رضا");
        assert_eq!(convert(""), "");
    }

    #[test]
    fn spoken_forms_and_the_half_space_spelling_count() {
        assert_eq!(convert("پونزده"), "۱۵");
        assert_eq!(convert("سی‌صد و شیش"), "۳۰۶");
        assert_eq!(convert("دو میلیارد و سیصد میلیون"), "۲۳۰۰۰۰۰۰۰۰");
    }

    #[test]
    fn and_before_an_ordinary_word_ends_the_number() {
        assert_eq!(convert("بیست و علی"), "۲۰ و علی");
        assert_eq!(convert("و بیست"), "و ۲۰");
    }

    #[test]
    fn spaces_and_english_text_are_kept() {
        assert_eq!(convert("hello world"), "hello world");
        assert_eq!(convert("  "), "  ");
        assert_eq!(convert("سلام  دنیا"), "سلام  دنیا");
    }

    #[test]
    fn a_very_long_run_does_not_overflow() {
        let run = ["میلیارد"; 12].join(" ");
        assert!(!convert(&run).is_empty());
    }
}
