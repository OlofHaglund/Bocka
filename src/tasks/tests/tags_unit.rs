//! Pure tests of the tag syntax (TA001, `design/tags.md`): `tasks::tags`. No
//! database. The expected values are the examples and rules of the specification.

use crate::tasks::{
    tags::{
        ActiveToken, TagError, TitleInputError, active_token, complete_token, is_tag_char,
        is_tag_prefix, name_key, parse_title, rename_in_text, validate_tag_name,
    },
    validation::TitleError,
};

/// Splits a title and returns (title, tags) or the error.
fn split(raw: &str) -> Result<(String, Vec<String>), TitleInputError> {
    parse_title(raw).map(|p| (p.title, p.tags))
}

/// Owned strings from literals, for comparisons.
fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// TA001: the examples of the specification.
#[test]
fn tokens_become_tags_and_leave_the_title() {
    assert_eq!(
        split("Buy milk #Shop #home").unwrap(),
        ("Buy milk".into(), strings(&["Shop", "home"]))
    );
    assert_eq!(split("#a b").unwrap(), ("b".into(), strings(&["a"])));
    assert_eq!(split("x #a y").unwrap(), ("x y".into(), strings(&["a"])));
    assert_eq!(
        split("  padded #t  ").unwrap(),
        ("padded".into(), strings(&["t"]))
    );
}

/// TA001: a title of only tags is empty afterwards (`title_empty`).
#[test]
fn a_title_of_only_tags_is_title_empty() {
    for raw in [
        "#a",
        "#a #b",
        "  #a  ",
        "#a1 #a2 #a3 #a4 #a5 #a6 #a7 #a8 #a9 #a10",
    ] {
        assert_eq!(
            split(raw).unwrap_err(),
            TitleInputError::Title(TitleError::Empty),
            "{raw:?}"
        );
    }
}

/// TA001: the same tag twice (ignoring case) counts once and keeps the first
/// spelling; inner double spaces of the remaining text are kept.
#[test]
fn duplicates_collapse_and_inner_whitespace_is_kept() {
    assert_eq!(
        split("x #Work #work #WORK").unwrap(),
        ("x".into(), strings(&["Work"]))
    );
    assert_eq!(
        split("x #work #Work").unwrap(),
        ("x".into(), strings(&["work"]))
    );
    assert_eq!(
        split("a  b #t  c").unwrap(),
        ("a  b  c".into(), strings(&["t"]))
    );
    assert_eq!(
        split("a  b").unwrap(),
        ("a  b".into(), Vec::<String>::new())
    );
}

/// TA001: everything that is not exactly a tag token stays text in the title.
#[test]
fn near_misses_stay_text() {
    for raw in [
        "#",
        "# x",
        "##x",
        "C#",
        "a#b",
        "#!",
        "#work,",
        "#a.b",
        "#work!",
        "#\u{1F642}",
        "x # y",
        "price #1,50",
        // TA003: `#a/b` is a sub tag now; a doubled `/` stays text.
        "#a//b",
        "#a@b",
    ] {
        let (title, tags) = split(raw).unwrap();
        assert_eq!(title, raw, "{raw:?}");
        assert!(tags.is_empty(), "{raw:?}");
        // The same text after normal words stays text too.
        let (title, tags) = split(&format!("do {raw} now")).unwrap();
        assert_eq!(title, format!("do {raw} now"), "{raw:?}");
        assert!(tags.is_empty(), "{raw:?}");
    }
    // A lone `#` at the end stays text.
    assert_eq!(split("buy #").unwrap().0, "buy #");
}

/// TA001-A9: 30 characters are a tag, 31 are `tag_long`; letters of any script,
/// digits, `_` and `-` are allowed.
#[test]
fn tag_length_and_alphabet() {
    let thirty = "a".repeat(30);
    assert_eq!(
        split(&format!("x #{thirty}")).unwrap(),
        ("x".into(), vec![thirty.clone()])
    );
    let thirty_one = "a".repeat(31);
    assert_eq!(
        split(&format!("x #{thirty_one}")).unwrap_err(),
        TitleInputError::Tag(TagError::Long)
    );
    // Characters, not bytes.
    let wide = "\u{4ED5}".repeat(30);
    assert_eq!(split(&format!("x #{wide}")).unwrap().1, vec![wide]);
    for name in [
        "a_b",
        "a-b",
        "123",
        "-",
        "_",
        "t\u{00F6}\u{00F6}",
        "\u{4ED5}\u{4E8B}",
        "\u{0436}\u{043E}",
    ] {
        assert_eq!(
            split(&format!("x #{name}")).unwrap(),
            ("x".into(), vec![name.to_owned()]),
            "{name}"
        );
    }
}

/// TA001: 10 distinct tags are accepted, 11 are `tag_count`; a repeated tag does
/// not count twice.
#[test]
fn ten_distinct_tags_are_the_most() {
    let tokens = |n: usize| {
        (1..=n)
            .map(|i| format!("#t{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (title, tags) = split(&format!("x {}", tokens(10))).unwrap();
    assert_eq!((title.as_str(), tags.len()), ("x", 10));
    assert_eq!(
        split(&format!("x {}", tokens(11))).unwrap_err(),
        TitleInputError::Tag(TagError::Count)
    );
    // Eleven tokens but only ten distinct ones.
    let (_, tags) = split(&format!("x {} #T1", tokens(10))).unwrap();
    assert_eq!(tags.len(), 10);
}

/// TA001-A9: a control or format character anywhere is `title_chars`, checked on
/// the raw title before parsing (so it also wins over a token that contains it);
/// 200 characters with tokens are accepted, 201 are `title_long`.
#[test]
fn raw_title_rules_come_first() {
    for raw in [
        "x\u{200B}y #a",
        "x #a\u{200B}b",
        "x #a\u{202E}b",
        "#\0",
        "x #a\0",
        "x\ny #a",
        "x\u{2066}y",
    ] {
        assert_eq!(
            split(raw).unwrap_err(),
            TitleInputError::Title(TitleError::BadChars),
            "{raw:?}"
        );
    }
    let body = "x".repeat(195);
    let (title, tags) = split(&format!("{body} #tag")).unwrap();
    assert_eq!(title, body);
    assert_eq!(tags, strings(&["tag"]));
    // 201 characters as typed, although the title after removing the token is short.
    let typed = format!("{} #{}", "x".repeat(10), "t".repeat(189));
    assert_eq!(typed.chars().count(), 201);
    assert_eq!(
        split(&typed).unwrap_err(),
        TitleInputError::Title(TitleError::TooLong)
    );
    // A title of 200 characters is the longest, with or without tokens.
    assert!(split(&"y".repeat(200)).is_ok());
    assert_eq!(
        split(&"y".repeat(201)).unwrap_err(),
        TitleInputError::Title(TitleError::TooLong)
    );
    assert_eq!(
        split("   ").unwrap_err(),
        TitleInputError::Title(TitleError::Empty)
    );
}

/// TA001-A9: look-alikes and Unicode case are separate tags (GAP-57), the key is
/// `to_lowercase`, and the name limit counts the name, not the key.
#[test]
fn keys_are_lowercase_and_not_normalised() {
    assert_eq!(name_key("Work"), "work");
    assert_eq!(name_key("WORK"), "work");
    assert_eq!(name_key("\u{00DF}"), "\u{00DF}".to_lowercase());
    // Lowercasing can lengthen: U+0130 becomes two characters, so 30 of them are
    // a valid name whose key has 60 characters.
    let istanbul = "\u{0130}".repeat(30);
    assert_eq!(name_key(&istanbul).chars().count(), 60);
    assert_eq!(split(&format!("x #{istanbul}")).unwrap().1, vec![istanbul]);
    assert_ne!(name_key("\u{0130}stanbul"), name_key("istanbul"));
    // Cyrillic o is another letter; fullwidth letters are letters too.
    assert_ne!(name_key("w\u{043E}rk"), name_key("work"));
    assert_eq!(
        split("x #\u{FF37}\u{FF2F}\u{FF32}\u{FF2B}")
            .unwrap()
            .1
            .len(),
        1
    );
}

/// TA001: `is_tag_char` is letters, digits, `_` and `-`.
#[test]
fn tag_characters() {
    for c in ['a', 'Z', '7', '_', '-', '\u{00F6}', '\u{4ED5}', '\u{0436}'] {
        assert!(is_tag_char(c), "{c:?}");
    }
    for c in [
        ' ',
        '#',
        '.',
        ',',
        '!',
        '\u{1F642}',
        '\0',
        '\n',
        '\u{200B}',
        '/',
        '@',
        '\'',
    ] {
        assert!(!is_tag_char(c), "{c:?}");
    }
}

/// TA001: a name given to `add_task_tag` is 1 to 30 allowed characters.
#[test]
fn tag_name_validation() {
    assert_eq!(validate_tag_name("Work").unwrap(), "Work");
    assert_eq!(validate_tag_name("a_b-c9").unwrap(), "a_b-c9");
    assert_eq!(validate_tag_name(&"a".repeat(30)).unwrap(), "a".repeat(30));
    assert_eq!(
        validate_tag_name(&"a".repeat(31)).unwrap_err(),
        TagError::Long
    );
    for bad in [
        "",
        "a b",
        "#a",
        "a.b",
        "a,b",
        "<script>",
        "\" onmouseover=x x=\"",
        "javascript:alert(1)",
        "';alert(1);'",
        "a\0",
        "a\nb",
        "a\u{200B}b",
        "a\u{202E}b",
        "\u{1F642}",
    ] {
        assert_eq!(
            validate_tag_name(bad).unwrap_err(),
            TagError::Name,
            "{bad:?}"
        );
    }
}

/// task-model.md "Joining characters": a tag never holds a joiner, also not where a
/// title may, so two tags can't look alike that way. Such a `#word` stays in the title.
#[test]
fn tags_never_hold_a_joiner() {
    for j in ['\u{200C}', '\u{200D}'] {
        let name = format!("\u{0645}\u{06CC}{j}\u{062E}\u{0648}");
        for bad in [&name, &format!("a{j}b"), &format!("work/{name}")] {
            assert_eq!(validate_tag_name(bad), Err(TagError::Name), "{bad:?}");
            assert!(!is_tag_prefix(bad), "{bad:?}");
        }
        let typed = format!("x #{name}");
        assert_eq!(split(&typed).unwrap(), (typed, Vec::new()));
    }
}

/// TA001: the token under the caret (UTF-16 offsets): `#` at the start or after
/// whitespace, 0 to 30 allowed characters, and whitespace or the end after the
/// caret.
#[test]
fn active_token_finds_the_prefix_under_the_caret() {
    let tok = |start, end, prefix: &str| {
        Some(ActiveToken {
            start,
            end,
            prefix: prefix.to_owned(),
        })
    };
    assert_eq!(active_token("#wo", 3), tok(0, 3, "wo"));
    assert_eq!(active_token("#", 1), tok(0, 1, ""));
    assert_eq!(active_token("buy #wo", 7), tok(4, 7, "wo"));
    assert_eq!(active_token("buy #", 5), tok(4, 5, ""));
    assert_eq!(active_token("#wo rest", 3), tok(0, 3, "wo"));
    assert_eq!(active_token("a #x\tb", 4), tok(2, 4, "x"));
    // Not a token, or the caret is elsewhere.
    for (text, caret) in [
        ("#wor", 3),
        ("#wo", 0),
        ("#wo", 2),
        ("#wo", 10),
        ("wo", 2),
        ("a#b", 3),
        ("C#", 2),
        ("##x", 3),
        ("#a.b", 4),
        ("#a!", 3),
        ("#\u{1F642}", 3),
        ("#wo ", 4),
        ("", 0),
        ("buy milk", 8),
    ] {
        assert_eq!(active_token(text, caret), None, "{text:?} at {caret}");
    }
    // 30 allowed characters are a prefix, 31 are not.
    let thirty = format!("#{}", "a".repeat(30));
    assert!(active_token(&thirty, 31).is_some());
    let thirty_one = format!("#{}", "a".repeat(31));
    assert_eq!(active_token(&thirty_one, 32), None);
    // The caret is counted in UTF-16 code units: the emoji is two of them.
    assert_eq!(active_token("\u{1F642} #wo", 6), tok(3, 6, "wo"));
    assert_eq!(active_token("\u{1F642} #wo", 5), None);
}

/// TA001: accepting an entry replaces the token by `#` + display name + a space
/// (no second space when whitespace follows) and returns the caret after it.
#[test]
fn complete_token_inserts_the_display_name_and_a_space() {
    let text = "buy #wo";
    let token = active_token(text, 7).unwrap();
    assert_eq!(
        complete_token(text, &token, "Work"),
        ("buy #Work ".into(), 10)
    );
    let text = "#wo rest";
    let token = active_token(text, 3).unwrap();
    assert_eq!(
        complete_token(text, &token, "Work"),
        ("#Work rest".into(), 6)
    );
    let text = "\u{1F642} #wo";
    let token = active_token(text, 6).unwrap();
    assert_eq!(
        complete_token(text, &token, "Work"),
        ("\u{1F642} #Work ".into(), 9)
    );
    // Completing then splitting gives the title and the tag again.
    let text = "buy milk #sh";
    let token = active_token(text, 12).unwrap();
    let (done, _) = complete_token(text, &token, "Shop");
    assert_eq!(
        split(&done).unwrap(),
        ("buy milk".into(), strings(&["Shop"]))
    );
}

/// A small deterministic generator (xorshift) so the fuzz test needs no crate.
struct Xorshift(u64);

impl Xorshift {
    /// The next pseudo-random number.
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// TA001-A9: random strings made of the hostile building blocks never panic;
/// the result is a valid title with valid tags or one of the documented errors.
#[test]
fn fuzz_titles_never_panic_and_give_only_documented_results() {
    let pieces = [
        "#",
        "##",
        " ",
        "  ",
        "\t",
        "\n",
        "\0",
        "a",
        "Work",
        "work",
        "WORK",
        "x1",
        "_",
        "-",
        ".",
        ",",
        "!",
        "C#",
        "\u{200B}",
        "\u{202E}",
        "\u{FF37}",
        "\u{043E}",
        "\u{00DF}",
        "\u{0130}",
        "\u{1F642}",
        "\u{4ED5}",
        "\u{00F6}",
        "\u{3000}",
        "<script>",
        "\"",
        "'",
        "%",
        "\\",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "#aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "#t1 #t2 #t3 #t4 #t5 #t6",
        "#t7 #t8 #t9 #t10 #t11",
    ];
    let mut rng = Xorshift(0x9E37_79B9_7F4A_7C15);
    for _ in 0..20_000 {
        let n = (rng.next() % 40) as usize;
        let raw: String = (0..n)
            .map(|_| pieces[(rng.next() % pieces.len() as u64) as usize])
            .collect();
        match parse_title(&raw) {
            Ok(parsed) => {
                let chars = parsed.title.chars().count();
                assert!((1..=200).contains(&chars), "{raw:?}");
                assert!(
                    !parsed.title.chars().any(|c| c.is_control()),
                    "{raw:?} -> {:?}",
                    parsed.title
                );
                assert_eq!(parsed.title, parsed.title.trim());
                assert!(parsed.tags.len() <= 10, "{raw:?}");
                for tag in &parsed.tags {
                    assert!((1..=30).contains(&tag.chars().count()), "{raw:?}");
                    assert!(tag.chars().all(is_tag_char), "{raw:?}");
                }
            }
            Err(TitleInputError::Title(_))
            | Err(TitleInputError::Tag(TagError::Long | TagError::Count)) => {}
            Err(other) => panic!("undocumented error {other:?} for {raw:?}"),
        }
        // The caret helpers never panic either, at every offset.
        let units = raw.encode_utf16().count();
        for caret in [0, 1, units / 2, units, units + 1] {
            if let Some(token) = active_token(&raw, caret) {
                let _ = complete_token(&raw, &token, "Name");
            }
        }
        let _ = validate_tag_name(&raw);
    }
}

/// TA004: the words of the tag and its sub tags change, in any case; similar words,
/// other tags, plain text and the white space stay exactly as they are.
#[test]
fn renaming_in_a_text_changes_only_the_words_of_the_tag() {
    for (text, key, new, want) in [
        ("Plan #work", "work", "job", Some("Plan #job")),
        (
            "#WORK  a\t#Work/Mail/x ",
            "work",
            "Job",
            Some("#Job  a\t#Job/Mail/x "),
        ),
        ("a #work b #work", "work", "job", Some("a #job b #job")),
        (
            "a #work/mail #work",
            "work/mail",
            "work/post",
            Some("a #work/post #work"),
        ),
        (
            "a #work/mail/x",
            "work/mail",
            "work/post",
            Some("a #work/post/x"),
        ),
        ("a #work", "work", "WORK", Some("a #WORK")),
        ("a #ÅÄ", "åä", "ö", Some("a #ö")),
        // Not the tag.
        ("a #workshop #my-work #home/work", "work", "job", None),
        (
            "a#work ##work #work, #work/ #work//x # work",
            "work",
            "job",
            None,
        ),
        ("a #work #mail", "work/mail", "work/post", None),
        ("", "work", "job", None),
    ] {
        assert_eq!(rename_in_text(text, key, new).as_deref(), want, "{text:?}");
    }
}

/// TA004: the codes of renaming and deleting have a text of their own.
#[test]
fn every_code_of_renaming_and_deleting_has_a_text() {
    use crate::tasks::messages::task_error_message;
    let unknown = task_error_message("no-such-code");
    for (error, code) in [
        (TagError::Taken, "tag_taken"),
        (TagError::Template, "tag_template"),
        (TagError::Confirm, "tag_confirm"),
    ] {
        assert_eq!(error.code(), code);
        assert_ne!(task_error_message(code), unknown, "{code}");
    }
}
