//! A cheque amount in words (spec 196), in Turkish, English and German.
//!
//! The amount is the major units already stored on the cheque. The currency's
//! decimal places are its minor units. A language other than `tr` or `de` is
//! English.

use rust_decimal::Decimal;

/// The amount as a sentence a leaf can print.
pub fn amount_in_words(amount: Decimal, currency: &str, language: &str) -> String {
    let places = xlarge_module_currency::published::iso_places(currency);
    amount_in_words_at_places(amount, currency, language, places)
}

pub fn amount_in_words_at_places(
    amount: Decimal,
    currency: &str,
    language: &str,
    places: u32,
) -> String {
    let language = match language {
        "tr" | "de" => language,
        _ => "en",
    };
    let rounded = xlarge_platform::money::Rounding::HalfUp.apply(amount.abs(), places);
    let major = xlarge_platform::money::Rounding::Down.apply(rounded, 0);
    let factor = (0..places).fold(Decimal::ONE, |factor, _| factor * Decimal::TEN);
    let minor = (rounded - major) * factor;
    let major = as_whole(major);
    let minor = as_whole(minor);
    let (major_unit, minor_unit) = units(currency, language, major, minor, places);
    let major_words = say(major, language);
    if places == 0 {
        return format!("{major_words} {major_unit}");
    }
    let minor_words = say(minor, language);
    match language {
        "tr" => format!("{major_words} {major_unit} {minor_words} {minor_unit}"),
        "de" => format!("{major_words} {major_unit} und {minor_words} {minor_unit}"),
        _ => format!("{major_words} {major_unit} and {minor_words} {minor_unit}"),
    }
}

fn as_whole(amount: Decimal) -> u128 {
    xlarge_platform::money::Rounding::Down
        .apply(amount, 0)
        .to_string()
        .parse()
        .unwrap_or(0)
}

fn units(
    currency: &str,
    language: &str,
    major: u128,
    minor: u128,
    places: u32,
) -> (String, String) {
    let code = currency.trim().to_ascii_uppercase();
    let major_unit = match (code.as_str(), language) {
        ("TRY", "de") => "Lira".into(),
        ("TRY", _) => "lira".into(),
        ("EUR", "de") => "Euro".into(),
        ("EUR", _) => "euro".into(),
        ("USD", "de") => "Dollar".into(),
        ("USD", "tr") => "dolar".into(),
        ("USD", _) => plural(major, "dollar", "dollars"),
        _ => code.clone(),
    };
    let minor_unit = match (places, code.as_str(), language) {
        (2, "TRY", "de") => "Kuruş".into(),
        (2, "TRY", _) => "kuruş".into(),
        (2, "EUR" | "USD", "de") => "Cent".into(),
        (2, "EUR" | "USD", "tr") => "sent".into(),
        (2, "EUR" | "USD", _) => plural(minor, "cent", "cents"),
        (3, _, "de") => "Tausendstel".into(),
        (3, _, "tr") => "binde bir".into(),
        (3, _, _) => plural(minor, "thousandth", "thousandths"),
        (_, _, "de") => "Hundertstel".into(),
        (_, _, "tr") => "yüzde bir".into(),
        _ => plural(minor, "hundredth", "hundredths"),
    };
    (major_unit, minor_unit)
}

fn plural(n: u128, one: &str, many: &str) -> String {
    if n == 1 { one } else { many }.into()
}

fn say(n: u128, language: &str) -> String {
    if n == 0 {
        return match language {
            "tr" => "sıfır".into(),
            "de" => "null".into(),
            _ => "zero".into(),
        };
    }
    if language == "de" && n == 1 {
        return "ein".into();
    }
    match language {
        "tr" => say_grouped(n, say_tr_chunk),
        "de" => say_de(n),
        _ => say_grouped(n, say_en_chunk),
    }
}

fn say_grouped(n: u128, chunk: fn(u32, usize) -> String) -> String {
    let mut parts = Vec::new();
    let mut rest = n;
    let mut scale = 0;
    while rest > 0 && scale < 6 {
        let group = (rest % 1000) as u32;
        if group > 0 {
            parts.push(chunk(group, scale));
        }
        rest /= 1000;
        scale += 1;
    }
    if rest > 0 {
        parts.push(rest.to_string());
    }
    parts.reverse();
    parts.join(" ")
}

fn say_en_chunk(n: u32, scale: usize) -> String {
    let body = en_under_1000(n);
    match scale {
        0 => body,
        1 => format!("{body} thousand"),
        2 => format!("{body} million"),
        3 => format!("{body} billion"),
        4 => format!("{body} trillion"),
        _ => body,
    }
}

fn en_under_1000(n: u32) -> String {
    const ONES: [&str; 20] = [
        "",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 10] = [
        "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let mut out = String::new();
    if n >= 100 {
        out.push_str(ONES[(n / 100) as usize]);
        out.push_str(" hundred");
        if !n.is_multiple_of(100) {
            out.push(' ');
        }
    }
    let rest = n % 100;
    if rest < 20 {
        out.push_str(ONES[rest as usize]);
    } else {
        out.push_str(TENS[(rest / 10) as usize]);
        if !rest.is_multiple_of(10) {
            out.push('-');
            out.push_str(ONES[(rest % 10) as usize]);
        }
    }
    out
}

fn say_tr_chunk(n: u32, scale: usize) -> String {
    // A thousand on its own is "bin", not "bir bin". A million says "bir".
    if scale == 1 && n == 1 {
        return "bin".into();
    }
    let body = tr_under_1000(n);
    match scale {
        0 => body,
        1 => format!("{body} bin"),
        2 => format!("{body} milyon"),
        3 => format!("{body} milyar"),
        4 => format!("{body} trilyon"),
        _ => body,
    }
}

fn tr_under_1000(n: u32) -> String {
    const ONES: [&str; 10] = [
        "", "bir", "iki", "üç", "dört", "beş", "altı", "yedi", "sekiz", "dokuz",
    ];
    const TENS: [&str; 10] = [
        "", "on", "yirmi", "otuz", "kırk", "elli", "altmış", "yetmiş", "seksen", "doksan",
    ];
    let mut parts = Vec::new();
    match n / 100 {
        0 => {}
        1 => parts.push("yüz".to_string()),
        hundreds => parts.push(format!("{} yüz", ONES[hundreds as usize])),
    }
    if (n % 100) / 10 > 0 {
        parts.push(TENS[((n % 100) / 10) as usize].to_string());
    }
    if !n.is_multiple_of(10) {
        parts.push(ONES[(n % 10) as usize].to_string());
    }
    parts.join(" ")
}

fn say_de(n: u128) -> String {
    let mut groups = Vec::new();
    let mut rest = n;
    while rest > 0 && groups.len() < 6 {
        groups.push((rest % 1000) as u32);
        rest /= 1000;
    }
    let mut parts = Vec::new();
    for (scale, group) in groups.iter().enumerate().rev() {
        if *group == 0 {
            continue;
        }
        parts.push(match scale {
            0 => de_under_1000(*group),
            1 if *group == 1 => "eintausend".into(),
            1 => format!("{}tausend", de_under_1000(*group)),
            2 if *group == 1 => "eine Million".into(),
            2 => format!("{} Millionen", de_under_1000(*group)),
            3 if *group == 1 => "eine Milliarde".into(),
            3 => format!("{} Milliarden", de_under_1000(*group)),
            _ if *group == 1 => "eine Billion".into(),
            _ => format!("{} Billionen", de_under_1000(*group)),
        });
    }
    let mut out = String::new();
    for part in parts {
        if out.is_empty() {
            out = part;
        } else if out.ends_with("tausend") {
            out.push_str(&part);
        } else {
            out.push(' ');
            out.push_str(&part);
        }
    }
    out
}

fn de_under_1000(n: u32) -> String {
    let rest = de_under_100(n % 100);
    match n / 100 {
        0 => rest,
        1 => format!("einhundert{rest}"),
        hundreds => format!("{}hundert{rest}", de_stem(hundreds)),
    }
}

fn de_stem(n: u32) -> &'static str {
    [
        "", "ein", "zwei", "drei", "vier", "fünf", "sechs", "sieben", "acht", "neun",
    ][n as usize]
}

fn de_under_100(n: u32) -> String {
    const ONES: [&str; 10] = [
        "", "ein", "zwei", "drei", "vier", "fünf", "sechs", "sieben", "acht", "neun",
    ];
    if n == 0 {
        return String::new();
    }
    if n == 1 {
        return "eins".into();
    }
    if n < 10 {
        return ONES[n as usize].into();
    }
    if n == 11 {
        return "elf".into();
    }
    if n == 12 {
        return "zwölf".into();
    }
    if (13..20).contains(&n) {
        let stem = match n - 10 {
            6 => "sech",
            7 => "sieb",
            other => ONES[other as usize],
        };
        return format!("{stem}zehn");
    }
    let ten = match n / 10 {
        2 => "zwanzig",
        3 => "dreißig",
        4 => "vierzig",
        5 => "fünfzig",
        6 => "sechzig",
        7 => "siebzig",
        8 => "achtzig",
        9 => "neunzig",
        _ => "",
    };
    if n.is_multiple_of(10) {
        ten.into()
    } else {
        format!("{}und{ten}", ONES[(n % 10) as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    #[test]
    fn a_cheque_amount_uses_its_currencys_minor_units() {
        assert_eq!(
            amount_in_words_at_places(d("1.234"), "KWD", "en", 3),
            "one KWD and two hundred thirty-four thousandths"
        );
        assert_eq!(
            amount_in_words_at_places(d("1.234"), "KWD", "tr", 3),
            "bir KWD iki yüz otuz dört binde bir"
        );
        assert_eq!(
            amount_in_words_at_places(d("1.234"), "KWD", "de", 3),
            "ein KWD und zweihundertvierunddreißig Tausendstel"
        );
        assert_eq!(
            amount_in_words_at_places(d("12"), "JPY", "en", 0),
            "twelve JPY"
        );
        assert_eq!(
            amount_in_words_at_places(d("1.999"), "TRY", "en", 2),
            "two lira and zero kuruş"
        );
        assert!(!amount_in_words_at_places(Decimal::MAX, "TRY", "en", 2).starts_with("zero "));
    }

    #[test]
    fn a_cheque_amount_is_said_in_turkish_english_and_german() {
        assert_eq!(
            amount_in_words(d("5000"), "TRY", "en"),
            "five thousand lira and zero kuruş"
        );
        assert_eq!(
            amount_in_words(d("5000"), "TRY", "tr"),
            "beş bin lira sıfır kuruş"
        );
        assert_eq!(
            amount_in_words(d("5000"), "TRY", "de"),
            "fünftausend Lira und null Kuruş"
        );
        assert_eq!(
            amount_in_words(d("123.45"), "USD", "en"),
            "one hundred twenty-three dollars and forty-five cents"
        );
        assert_eq!(
            amount_in_words(d("123.45"), "TRY", "tr"),
            "yüz yirmi üç lira kırk beş kuruş"
        );
        assert_eq!(
            amount_in_words(d("123.45"), "EUR", "de"),
            "einhundertdreiundzwanzig Euro und fünfundvierzig Cent"
        );
        assert_eq!(
            amount_in_words(d("1"), "EUR", "de"),
            "ein Euro und null Cent"
        );
        assert_eq!(
            amount_in_words(d("1.01"), "USD", "en"),
            "one dollar and one cent"
        );
        assert_eq!(
            amount_in_words(d("1001"), "TRY", "tr"),
            "bin bir lira sıfır kuruş"
        );
        assert_eq!(
            amount_in_words(d("1001"), "EUR", "de"),
            "eintausendeins Euro und null Cent"
        );
        assert_eq!(
            amount_in_words(d("21"), "EUR", "de"),
            "einundzwanzig Euro und null Cent"
        );
    }

    #[test]
    fn the_currency_code_alone_sets_the_cheque_fraction() {
        for (code, expected) in [
            ("TRY", "one lira and twenty-three kuru\u{15f}"),
            ("JPY", "one JPY"),
            ("KWD", "one KWD and two hundred thirty-four thousandths"),
        ] {
            assert_eq!(amount_in_words(d("1.234"), code, "en"), expected);
        }
    }
}
