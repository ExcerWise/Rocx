use rocx_contracts::WordCountMethod;

use super::count_words_in_text;

#[test]
fn golden_matrix_across_all_methods() {
    // (input, uax29, microsoft_word, libreoffice_writer, whitespace, alphabetic_only)
    let cases: &[(&str, usize, usize, usize, usize, usize)] = &[
        ("Hello, world!", 2, 2, 2, 2, 2),
        ("don't stop", 2, 2, 2, 2, 2),
        ("state-of-the-art", 4, 1, 1, 1, 4),
        ("well-known co-op", 4, 2, 2, 2, 4),
        ("and/or", 2, 1, 2, 1, 2),
        ("draft\u{2014}revision", 2, 2, 2, 1, 2),
        ("pages 10\u{2013}12", 3, 3, 3, 2, 1),
        ("salt & pepper", 2, 3, 2, 3, 2),
        ("one - two", 2, 3, 2, 3, 2),
        ("\u{201C}Remember, we\u{2014}\u{201D}", 2, 2, 2, 2, 2),
        ("2026", 1, 1, 1, 1, 0),
        ("$1,500.00", 1, 1, 1, 1, 0),
        ("3D model", 2, 2, 2, 2, 2),
        ("user@example.com", 2, 1, 2, 1, 2),
        ("你好世界", 4, 4, 4, 1, 4),
        ("コンピュータ", 1, 6, 6, 1, 1),
        ("안녕하세요", 1, 1, 1, 1, 1),
        ("안녕 하세요", 2, 2, 2, 2, 2),
        ("Hello世界 123", 4, 4, 4, 2, 3),
        ("", 0, 0, 0, 0, 0),
        ("   \t\n  ", 0, 0, 0, 0, 0),
        ("...", 0, 1, 0, 1, 0),
    ];

    for &(input, uax, ms, lo, ws, alpha) in cases {
        assert_eq!(
            count_words_in_text(input, WordCountMethod::Uax29),
            uax,
            "Uax29 failed for {input:?}"
        );
        assert_eq!(
            count_words_in_text(input, WordCountMethod::MicrosoftWord),
            ms,
            "MicrosoftWord failed for {input:?}"
        );
        assert_eq!(
            count_words_in_text(input, WordCountMethod::LibreOfficeWriter),
            lo,
            "LibreOfficeWriter failed for {input:?}"
        );
        assert_eq!(
            count_words_in_text(input, WordCountMethod::Whitespace),
            ws,
            "Whitespace failed for {input:?}"
        );
        assert_eq!(
            count_words_in_text(input, WordCountMethod::AlphabeticOnly),
            alpha,
            "AlphabeticOnly failed for {input:?}"
        );
    }
}

#[test]
fn handles_unicode_edge_cases_hyphens_dashes_rtl_and_placeholders() {
    // Non-breaking hyphen and Unicode hyphen join in LibreOffice and Microsoft Word.
    assert_eq!(
        count_words_in_text(
            "co\u{2010}op non\u{2011}breaking",
            WordCountMethod::LibreOfficeWriter
        ),
        2
    );
    assert_eq!(
        count_words_in_text(
            "co\u{2010}op non\u{2011}breaking",
            WordCountMethod::MicrosoftWord
        ),
        2
    );

    // Double hyphen breaks compound in LibreOffice Writer.
    assert_eq!(
        count_words_in_text("alpha--beta", WordCountMethod::LibreOfficeWriter),
        2
    );

    // Leading/trailing hyphens do not break adjacent words.
    assert_eq!(
        count_words_in_text("-alpha beta-", WordCountMethod::LibreOfficeWriter),
        2
    );

    // Isolated em-dash with spaces is ignored by MS Word and LibreOffice.
    assert_eq!(
        count_words_in_text("alpha \u{2014} beta", WordCountMethod::MicrosoftWord),
        2
    );
    assert_eq!(
        count_words_in_text("alpha \u{2014} beta", WordCountMethod::LibreOfficeWriter),
        2
    );

    // Opening quote immediately before dash does not create a fake word in MS Word.
    assert_eq!(
        count_words_in_text(
            "\u{201C}\u{2014}hello\u{201D}",
            WordCountMethod::MicrosoftWord
        ),
        1
    );

    // Invisible format characters alone never count as a word in MS Word.
    assert_eq!(
        count_words_in_text("\u{200B}\u{FEFF}\u{00AD}", WordCountMethod::MicrosoftWord),
        0
    );

    // Object replacement placeholder separates words in all methods.
    for method in WordCountMethod::ALL {
        assert_eq!(
            count_words_in_text("left\u{FFFC}right", method),
            2,
            "object replacement failed for {method:?}"
        );
    }

    // RTL Arabic & Hebrew text with numbers and punctuation.
    let arabic = "مرحبا بالعالم 2026!";
    assert_eq!(count_words_in_text(arabic, WordCountMethod::Uax29), 3);
    assert_eq!(
        count_words_in_text(arabic, WordCountMethod::MicrosoftWord),
        3
    );
    assert_eq!(
        count_words_in_text(arabic, WordCountMethod::LibreOfficeWriter),
        3
    );
    assert_eq!(count_words_in_text(arabic, WordCountMethod::Whitespace), 3);
    assert_eq!(
        count_words_in_text(arabic, WordCountMethod::AlphabeticOnly),
        2
    );

    let hebrew = "שלום עולם";
    for method in WordCountMethod::ALL {
        assert_eq!(count_words_in_text(hebrew, method), 2);
    }

    // Japanese mixed Kanji + Hiragana + Katakana.
    let jp = "日本語のテスト";
    assert_eq!(count_words_in_text(jp, WordCountMethod::Uax29), 5); // 3 Kanji + 1 Hiragana + 1 Katakana run
    assert_eq!(count_words_in_text(jp, WordCountMethod::MicrosoftWord), 7);
    assert_eq!(
        count_words_in_text(jp, WordCountMethod::LibreOfficeWriter),
        7
    );
    assert_eq!(count_words_in_text(jp, WordCountMethod::Whitespace), 1);

    // Han separated by hyphen still counts each Han character individually in LibreOffice.
    assert_eq!(
        count_words_in_text("日本-語", WordCountMethod::LibreOfficeWriter),
        3
    );

    // Bopomofo characters count individually in MS Word & LibreOffice.
    assert_eq!(
        count_words_in_text("ㄅㄆㄇ", WordCountMethod::MicrosoftWord),
        3
    );
    assert_eq!(
        count_words_in_text("ㄅㄆㄇ", WordCountMethod::LibreOfficeWriter),
        3
    );
}
