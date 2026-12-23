use crate::test_support::{assert_nothing_staged, run, setup, text};

fn pattern_all(find: &str, with: &str) -> String {
    format!(
        "replace(\n    files=[\"f.txt\"],\n    find=r\"\"\"{find}\"\"\",\n    new=r\"\"\"{with}\"\"\",\n)\nstage()\n"
    )
}

#[track_caller]
fn pattern_ok(content: &str, find: &str, with: &str) -> (String, String) {
    let (mut workspace, _) = setup(&[("f.txt", content)]);
    let response = run(&mut workspace, &pattern_all(find, with));
    assert_eq!(response.exit_code, 0, "{}", response.output);
    (response.output, text(&workspace, "f.txt"))
}

#[test]
fn pattern_keeps_a_dollar_name_as_text_when_the_pattern_has_no_group() {
    let (output, now) = pattern_ok("go $this now\n", r"\$this", "$that->go");
    assert_eq!(now, "go $that->go now\n");
    assert!(output.contains("note: tx kept `$that` as text"), "{output}");
}

#[test]
fn pattern_keeps_a_braced_name_as_text_when_the_pattern_has_no_group() {
    let (output, now) = pattern_ok("run $HOME\n", r"\$HOME", "${HOME}/bin");
    assert_eq!(now, "run ${HOME}/bin\n");
    assert!(
        output.contains("note: tx kept `${HOME}` as text"),
        "{output}"
    );
}

#[test]
fn pattern_keeps_braces_that_are_no_name_as_text() {
    for with in ["${(@k)map}", "${{ env.MAP }}"] {
        let (output, now) = pattern_ok("a map b\n", "map", with);
        assert!(now.contains(with), "{with}: {now}");
        assert!(output.contains("as text"), "{with}: {output}");
    }
}

#[test]
fn pattern_reads_a_group_number_and_letters_as_the_group_and_text() {
    let (output, now) = pattern_ok("  key: 1\n", r"^(\s*)key", "$1name");
    assert_eq!(now, "  name: 1\n");
    assert!(
        output.contains("note: tx read `$1name` as `${1}name`"),
        "{output}"
    );
}

#[test]
fn pattern_refuses_a_reference_that_could_name_a_group() {
    let cases = [
        ("(foo)", "$name"),
        ("(?P<word>foo)", "$wrod"),
        ("foo", "$5"),
        ("(foo)", "$12x"),
        ("(foo)", "$10"),
        ("foo", "${1}"),
        ("foo", "$1x"),
    ];
    for (find, with) in cases {
        let (mut workspace, _) = setup(&[("f.txt", "foo\n")]);
        let response = run(&mut workspace, &pattern_all(find, with));
        assert_eq!(response.exit_code, 3, "{find} {with}: {}", response.output);
        assert!(
            response.output.starts_with(
                "error: the replacement uses a group that the pattern does not define"
            ),
            "{find} {with}: {}",
            response.output
        );
        assert_nothing_staged(&workspace);
        assert_eq!(text(&workspace, "f.txt"), "foo\n", "{find} {with}");
    }
}
