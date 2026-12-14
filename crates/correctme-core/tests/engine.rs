use correctme_core::{Engine, IssueKind, Options};

fn engine() -> Engine {
    Engine::new(Options::default())
}

fn fixed(text: &str) -> String {
    engine().fix_all(text)
}

#[test]
fn spelling_and_grammar() {
    assert_eq!(
        fixed("i buyed some apples and it was realy fun."),
        "I bought some apples and it was really fun."
    );
}

#[test]
fn punctuation_spacing() {
    assert_eq!(fixed("Hello there , friend .It works."), "Hello there, friend. It works.");
    assert_eq!(fixed("Wait,what happened?"), "Wait, what happened?");
}

#[test]
fn comma_splice() {
    assert_eq!(
        fixed("I finished the report yesterday, I sent it to Sam this morning."),
        "I finished the report yesterday. I sent it to Sam this morning."
    );
}

#[test]
fn comma_splice_not_fired_on_valid_commas() {
    let mut e = engine();
    for ok in [
        "When I got home, I made dinner.",
        "That works, I think.",
        "After the long meeting at work, we went home.",
        "Yes, I can do that.",
    ] {
        let runons: Vec<_> =
            e.check(ok).into_iter().filter(|i| i.kind == IssueKind::RunOn).collect();
        assert!(runons.is_empty(), "false run-on in {ok:?}: {runons:?}");
    }
}

#[test]
fn fused_run_on_split() {
    let out = fixed(
        "I went to the store and I bought milk then I came home and I made dinner and then I \
         watched a movie and it was late so I went to bed and I slept well.",
    );
    assert_eq!(
        out,
        "I went to the store and I bought milk. Then I came home and I made dinner. Then I \
         watched a movie and it was late. So I went to bed and I slept well."
    );
}

#[test]
fn word_mixups() {
    assert_eq!(fixed("Their going home."), "They're going home.");
    assert_eq!(fixed("Your welcome."), "You're welcome.");
    assert_eq!(fixed("I could of gone."), "I could have gone.");
    assert_eq!(fixed("We went over their after lunch."), "We went over there after lunch.");
}

#[test]
fn leaves_urls_files_numbers_and_acronyms() {
    let text = "Visit https://example.com, email me@test.com, open readme.md. \
                It costs 3.14 at 10:30 for 1,000 people. Turn on LTO and GPU.";
    assert_eq!(fixed(text), text);
}

#[test]
fn clean_text_has_no_issues() {
    let mut e = engine();
    let text = "When the meeting ended, we walked to the station. It was raining, so we \
                shared an umbrella. Dr. Smith arrived at 9 a.m. and met the team.";
    let issues = e.check(text);
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn user_dictionary() {
    let mut e = engine();
    assert!(e.check("CorrectME uses Harper.").iter().any(|i| i.found == "CorrectME"));
    e.add_word("CorrectME");
    assert!(!e.check("CorrectME uses Harper.").iter().any(|i| i.found == "CorrectME"));
}

#[test]
fn long_paragraph_break() {
    let s = "This sentence has exactly ten words in it for testing purposes. ";
    let text = s.repeat(16);
    let issues = engine().check(text.trim_end());
    assert!(issues.iter().any(|i| i.rule == "CorrectME.LongParagraph"
        && i.suggestions == vec!["\n\n".to_string()]));
}

#[test]
fn utf16_offsets() {
    // The emoji is 2 UTF-16 units and 1 char; "realy" starts after it.
    let mut e = engine();
    let issues = e.check("😀 realy");
    let i = issues.iter().find(|i| i.found == "realy").unwrap();
    assert_eq!(i.range.chars, (2, 7));
    assert_eq!(i.range.utf16, (3, 8));
}
